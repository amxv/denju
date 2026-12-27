use std::time::Duration;

use denju_client::RegistryClient;
use denju_local::{InstallationRecord, LocalDatabase, LocalPaths, resolve_harness_roots};
use denju_wire::CliErrorCode;
use tokio::{
    sync::{oneshot, watch},
    time::{Instant, sleep_until, timeout},
};
use url::Url;

use super::{Intent, Subject, Timings, metrics::RemoteStats, millis};
use crate::{
    context::{bearer_for_identity, client_error, context_with_client, local_error, now_unix_ms},
    setup::RuntimeError,
};

/// Reads the saved login on a thread of its own, one read at a time. A keyring that stops
/// answering then neither holds up the daemon's exit nor collects blocked threads.
#[derive(Default)]
struct LoginReader {
    running: Option<(Subject, oneshot::Receiver<Result<String, RuntimeError>>)>,
}

impl LoginReader {
    async fn read(
        &mut self,
        paths: &LocalPaths,
        subject: &Subject,
        installation: &InstallationRecord,
        limit: Duration,
    ) -> Result<String, RuntimeError> {
        loop {
            let (asked_for, answer) = self.running.get_or_insert_with(|| {
                let (sender, receiver) = oneshot::channel();
                let paths = paths.clone();
                let installation = installation.clone();
                let identity = subject.identity.clone();
                std::thread::spawn(move || {
                    let _ = sender.send(bearer_for_identity(
                        &paths,
                        &installation,
                        identity.as_ref(),
                    ));
                });
                (subject.clone(), receiver)
            });
            let Ok(answer) = timeout(limit, answer).await else {
                let mut error = RuntimeError::new(
                    CliErrorCode::CredentialUnavailable,
                    "the system keyring is not answering",
                );
                error.keyring_waiting = true;
                return Err(error);
            };
            let is_current = asked_for == subject;
            self.running = None;
            // A late answer still counts, unless the login changed while it was outstanding.
            if is_current {
                return answer.map_err(local_error)?;
            }
        }
    }
}

struct Session {
    client: Option<RegistryClient>,
    generation: Option<String>,
    full_refresh: Instant,
}

impl Session {
    fn new() -> Self {
        Self {
            client: None,
            generation: None,
            full_refresh: Instant::now(),
        }
    }

    async fn connect(
        &mut self,
        logins: &mut LoginReader,
        paths: &LocalPaths,
        subject: &Subject,
        timings: Timings,
    ) -> Result<RegistryClient, RuntimeError> {
        let installation = subject.installation.as_ref().ok_or_else(|| {
            RuntimeError::new(CliErrorCode::SetupRequired, "installation is missing")
        })?;
        if self.client.is_none() {
            let origin = Url::parse(&installation.registry_origin).map_err(local_error)?;
            let token = logins
                .read(paths, subject, installation, timings.second * 60)
                .await?;
            self.client = Some(RegistryClient::authenticated(origin, token).map_err(client_error)?);
        }
        Ok(self.client.as_ref().expect("initialized above").clone())
    }

    async fn check(
        &mut self,
        paths: &LocalPaths,
        db: &LocalDatabase,
        client: RegistryClient,
        subject: &Subject,
        dirty: bool,
        timings: Timings,
    ) -> Result<(), RuntimeError> {
        let installation = subject
            .installation
            .as_ref()
            .expect("authenticated installation");
        let personal = subject
            .identity
            .as_ref()
            .is_some_and(|i| i.session_backend.is_some());
        let stamp = client
            .sync_generation(personal)
            .await
            .map_err(client_error)?;
        if dirty
            || self.full_refresh <= Instant::now()
            || self.generation.as_ref() != Some(&stamp)
            || db.has_queued_upload().await.map_err(local_error)?
        {
            let context = context_with_client(
                paths.clone(),
                db.clone(),
                resolve_harness_roots(paths, subject.harness.as_ref()).map_err(local_error)?,
                client,
                installation,
                true,
            )
            .await?;
            crate::public::sync_installed(context.clone(), Vec::new()).await?;
            if personal {
                crate::proposals::refresh_after_sync(&context).await?;
            }
            self.generation = Some(stamp);
            self.full_refresh = Instant::now() + timings.second * 86_400;
        }
        Ok(())
    }
}

pub(super) async fn run(
    paths: &LocalPaths,
    db: &LocalDatabase,
    timings: Timings,
    mut intents: watch::Receiver<Intent>,
    stats_out: watch::Sender<RemoteStats>,
) -> Result<(), RuntimeError> {
    let mut subject = intents.borrow().subject.clone();
    let mut session = Session::new();
    let mut logins = LoginReader::default();
    let mut stats = RemoteStats::default();
    let mut handled_edit = 0;
    let mut next = Instant::now();
    loop {
        let intent = intents.borrow_and_update().clone();
        if intent.subject != subject {
            subject = intent.subject;
            session = Session::new();
            stats.consecutive_remote_failures = 0;
            next = Instant::now();
        }
        let dirty = intent.edit != handled_edit;
        if Instant::now() < next && (!dirty || stats.consecutive_remote_failures > 0) {
            tokio::select! {
                _ = sleep_until(next) => {}
                changed = intents.changed() => { if changed.is_err() { return Ok(()); } }
            }
            continue;
        }
        let started = Instant::now();
        stats.remote_attempts_total += 1;
        stats.remote_in_flight = true;
        stats_out.send_replace(stats.clone());
        let connected = session.connect(&mut logins, paths, &subject, timings).await;
        if intents.borrow().subject != subject {
            continue;
        }
        let result = match connected {
            Ok(client) => {
                let mut changes = intents.clone();
                tokio::select! {
                    _ = changes.wait_for(|i| i.subject != subject) => continue,
                    result = session.check(paths, db, client, &subject, dirty, timings) => result,
                }
            }
            Err(error) => Err(error),
        };
        stats.remote_in_flight = false;
        stats.last_remote_sync_duration_ms = millis(started.elapsed());
        let delay = match result {
            Ok(()) => {
                handled_edit = intent.edit;
                stats.consecutive_remote_failures = 0;
                stats.retry_delay_ms = 0;
                stats.last_remote_success_unix_ms = Some(now_unix_ms());
                timings.second * 900
                    + Duration::from_millis(
                        rand::random::<u64>() % (millis(timings.second * 90) + 1),
                    )
            }
            Err(error) => {
                stats.remote_sync_errors_total += 1;
                stats.consecutive_remote_failures =
                    stats.consecutive_remote_failures.saturating_add(1);
                // Error text can contain a registry URL, local paths or a server-supplied
                // message. The metric only contains our fixed CLI error code.
                stats.last_remote_error_category = Some(error.code);
                stats.last_remote_error_unix_ms = Some(now_unix_ms());
                if error.code == CliErrorCode::CredentialUnavailable {
                    session = Session::new();
                }
                let delay = timings.retry(
                    stats.consecutive_remote_failures,
                    error.code != CliErrorCode::RegistryUnavailable && !error.keyring_waiting,
                );
                stats.retry_delay_ms = millis(delay);
                delay
            }
        };
        next = Instant::now() + delay;
        stats.next_remote_attempt_unix_ms =
            Some(now_unix_ms().saturating_add(i64::try_from(millis(delay)).unwrap_or(i64::MAX)));
        stats_out.send_replace(stats.clone());
    }
}
