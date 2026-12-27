mod metrics;
mod remote;

use std::{future::pending, path::PathBuf, time::Duration};

use denju_local::{
    IdentityRecord, InstallationRecord, LocalDatabase, LocalPaths, ResolvedHarnessRoots,
    WorkspaceWatcher,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use crate::{
    context::{local_error, now_unix_ms},
    setup::RuntimeError,
};
use metrics::{Health, RemoteStats};

#[derive(Clone, PartialEq, Eq)]
struct Subject {
    installation: Option<InstallationRecord>,
    identity: Option<IdentityRecord>,
    harness: Option<denju_local::HarnessConfig>,
    credential_modified: Option<std::time::SystemTime>,
}

impl Subject {
    async fn read(paths: &LocalPaths, db: &LocalDatabase) -> Result<Self, RuntimeError> {
        let installation = db.installation().await.map_err(local_error)?;
        let identity = db.identity().await.map_err(local_error)?;
        let file = match &identity {
            Some(i) if i.session_backend.as_deref() == Some("file") => Some("session-token"),
            None if installation
                .as_ref()
                .is_some_and(|i| i.credential_backend == "file") =>
            {
                Some("install-token")
            }
            _ => None,
        };
        Ok(Self {
            installation,
            identity,
            harness: db.harness_config().await.map_err(local_error)?,
            credential_modified: file.and_then(|f| {
                std::fs::metadata(paths.credentials.join(f))
                    .ok()?
                    .modified()
                    .ok()
            }),
        })
    }
}

#[derive(Clone)]
struct Intent {
    subject: Subject,
    edit: u64,
}

#[derive(Clone, Copy)]
struct Timings {
    second: Duration,
    max_retry: Duration,
}

impl Timings {
    fn read() -> Result<Self, RuntimeError> {
        // The caller has already opened LocalPaths, which validates the absolute
        // disposable home and marker. Only that mode can accelerate test clocks.
        let second = if std::env::var_os(denju_local::TEST_HOME_ENV).is_some() {
            match std::env::var("DENJU_TEST_DAEMON_SECOND_MS") {
                Ok(v) => Duration::from_millis(
                    v.parse::<u64>()
                        .ok()
                        .filter(|n| (1..=1000).contains(n))
                        .ok_or_else(|| local_error("invalid isolated daemon clock"))?,
                ),
                Err(_) => Duration::from_secs(1),
            }
        } else {
            Duration::from_secs(1)
        };
        let max_seconds = match std::env::var("DENJU_DAEMON_MAX_BACKOFF_SECONDS") {
            Ok(v) => v
                .parse::<u32>()
                .ok()
                .filter(|n| (30..=86400).contains(n))
                .ok_or_else(|| {
                    local_error("DENJU_DAEMON_MAX_BACKOFF_SECONDS must be 30 through 86400")
                })?,
            Err(_) => 3600,
        };
        Ok(Self {
            second,
            max_retry: second * max_seconds,
        })
    }

    fn retry(self, failures: u64, operator: bool) -> Duration {
        let nominal = if operator {
            self.max_retry
        } else {
            (self.second * 30)
                .saturating_mul(1 << failures.saturating_sub(1).min(16))
                .min(self.max_retry)
        };
        let low = millis(nominal - nominal / 10);
        let high = millis((nominal + nominal / 10).min(self.max_retry));
        Duration::from_millis(low + rand::random::<u64>() % (high - low + 1))
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Why the daemon stopped without an error.
pub(crate) enum Stop {
    Shutdown,
    Upgraded(PathBuf),
}

pub(crate) async fn run(
    paths: &LocalPaths,
    db: &LocalDatabase,
    roots: &ResolvedHarnessRoots,
) -> Result<Stop, RuntimeError> {
    let timings = Timings::read()?;
    let initial = Intent {
        subject: Subject::read(paths, db).await?,
        edit: 0,
    };
    let (intent_tx, intent_rx) = watch::channel(initial);
    let (stats_tx, stats_rx) = watch::channel(RemoteStats::default());
    let (process_tx, process_rx) = watch::channel(metrics::ProcessStats::default());
    tokio::select! {
        _ = shutdown() => Ok(Stop::Shutdown),
        result = local_loop(paths, db, roots, timings, intent_tx, stats_rx, process_rx) => result.map(|()| Stop::Shutdown),
        result = remote::run(paths, db, timings, intent_rx, stats_tx) => result.map(|()| Stop::Shutdown),
        _ = metrics::sample_process(process_tx) => Ok(Stop::Shutdown),
        result = crate::auto_upgrade::run(paths, timings.second) => result.map(Stop::Upgraded),
    }
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn local_loop(
    paths: &LocalPaths,
    db: &LocalDatabase,
    roots: &ResolvedHarnessRoots,
    timings: Timings,
    intent: watch::Sender<Intent>,
    stats: watch::Receiver<RemoteStats>,
    process: watch::Receiver<metrics::ProcessStats>,
) -> Result<(), RuntimeError> {
    let mut watcher = WorkspaceWatcher::start(paths).ok();
    let mut roots = roots.clone();
    let mut health = Health::default();
    let mut next_capture = Instant::now();
    let mut next_hash = next_capture + timings.second * 300;
    let mut edit_due = None;
    let mut overflow = false;
    loop {
        let now = Instant::now();
        let periodic_full = now >= next_hash;
        let full = periodic_full || overflow;
        let edited = edit_due.is_some_and(|deadline| now >= deadline);
        if full || edited || now >= next_capture {
            let start = Instant::now();
            let subject = Subject::read(paths, db).await?;
            let changed_roots = subject.harness != intent.borrow().subject.harness;
            if changed_roots {
                roots = crate::setup::prepare_current_harness_roots(paths, db).await?;
            }
            if full || health.iterations == 0 {
                db.quick_check().await.map_err(local_error)?;
            }
            let mut dirty = false;
            if full || edited || health.iterations == 0 || watcher.is_none() {
                match crate::forks::protect_subscription_edits(paths, db, &roots).await {
                    Ok((n, errors)) => {
                        dirty |= n > 0;
                        health.capture_errors_total += errors.len() as u64;
                    }
                    Err(_) => health.capture_errors_total += 1,
                }
                match crate::forks::protect_enforced_pack_edits(paths, db, &roots).await {
                    Ok(n) => dirty |= n > 0,
                    Err(_) => health.capture_errors_total += 1,
                }
            }
            match crate::workspace::capture_local_edits(paths, db, full).await {
                Ok((capture, errors)) => {
                    dirty |= capture.queued > 0;
                    health.capture_errors_total += errors.len() as u64;
                }
                Err(_) => health.capture_errors_total += 1,
            }
            intent.send_if_modified(|state| {
                let changed = state.subject != subject;
                state.subject = subject;
                if dirty {
                    state.edit = state.edit.wrapping_add(1);
                }
                dirty || changed
            });
            let finished = Instant::now();
            if full {
                health.full_hash_scans_total += 1;
                health.last_full_hash_at_unix_ms = Some(now_unix_ms());
            }
            if periodic_full {
                health.periodic_full_hash_scans_total += 1;
                next_hash = finished + timings.second * 300;
            }
            if now >= next_capture {
                next_capture = finished + timings.second * 10;
            }
            overflow = false;
            edit_due = None;
            health.iterations += 1;
            health.updated_at_unix_ms = now_unix_ms();
            health.last_scan_full_hash = full;
            health.last_capture_duration_ms = millis(finished - start);
            health.watcher_mode = if watcher.is_some() {
                "native"
            } else {
                "polling"
            };
            health.write(paths, &stats.borrow(), &process.borrow())?;
        }
        let deadline = next_capture
            .min(next_hash)
            .min(edit_due.unwrap_or(next_hash));
        tokio::select! {
            _ = sleep_until(deadline) => {}
            hint = async { match watcher.as_mut() { Some(w) => w.changed().await, None => pending().await } } => {
                if let Some(hint) = hint {
                    overflow |= hint;
                    edit_due.get_or_insert_with(|| Instant::now() + timings.second * 3 / 10);
                } else { watcher = None; }
            }
        }
    }
}
