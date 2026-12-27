//! Moves an installation's credentials from the system keyring into owner-only files.

use std::str::FromStr;

use denju_local::{
    CredentialBackend, CredentialError, CredentialManager, InstallationRecord, LocalDatabase,
    LocalPaths,
};
use denju_wire::CliErrorCode;

use crate::{
    context::{credential_error, local_error, now_unix_ms},
    identity::confirm,
    setup::{RuntimeError, SetupOptions, register},
};

/// Copies what the keyring still gives out. If it gives out nothing, registers this machine
/// again, after which a claimed identity has to log in once more.
pub(crate) async fn adopt(
    paths: &LocalPaths,
    db: &LocalDatabase,
    installation: InstallationRecord,
    options: &SetupOptions,
) -> Result<InstallationRecord, RuntimeError> {
    let identity = db.identity().await.map_err(local_error)?;
    let move_installation = in_keyring(&installation.credential_backend)?;
    let move_session = match identity
        .as_ref()
        .and_then(|identity| identity.session_backend.as_deref())
    {
        Some(backend) => in_keyring(backend)?,
        None => false,
    };
    if !move_installation && !move_session {
        return Ok(installation);
    }

    // Read everything before changing anything. Stop at the first failure: a locked keyring
    // would only ask a second time.
    let readable = (|| {
        let credential = move_installation
            .then(|| CredentialManager::load(paths, CredentialBackend::OsNative))
            .transpose()?;
        let session = move_session
            .then(|| CredentialManager::load_session(paths, CredentialBackend::OsNative))
            .transpose()?;
        Ok((credential, session))
    })();

    match readable {
        Ok((credential, session)) => {
            if let Some(credential) = credential {
                let backend =
                    CredentialManager::store(paths, &credential, true).map_err(credential_error)?;
                db.save_installation(InstallationRecord {
                    credential_backend: backend.as_str().to_owned(),
                    ..installation
                })
                .await
                .map_err(local_error)?;
            }
            if let (Some(session), Some(mut identity)) = (session, identity) {
                let backend = CredentialManager::store_session(paths, &session, true)
                    .map_err(credential_error)?;
                identity.session_backend = Some(backend.as_str().to_owned());
                db.save_identity(identity, now_unix_ms())
                    .await
                    .map_err(local_error)?;
            }
            // The files are in use now. A copy left behind in the keyring is not worth failing for.
            if move_installation {
                let _ = CredentialManager::delete_installation(paths, CredentialBackend::OsNative);
            }
            if move_session {
                let _ = CredentialManager::delete_session(paths, CredentialBackend::OsNative);
            }
        }
        Err(error) => {
            let username = identity.map(|identity| identity.username);
            confirm_replacement(db, &error, username.as_deref(), options).await?;
            if move_installation {
                let previous_author = username
                    .is_some()
                    .then_some(installation.author_principal_id);
                register(
                    paths,
                    db,
                    installation.registry_origin,
                    true,
                    previous_author,
                )
                .await?;
            }
            if move_session {
                db.clear_identity_session(now_unix_ms())
                    .await
                    .map_err(local_error)?;
            }
        }
    }
    db.installation()
        .await
        .map_err(local_error)?
        .ok_or_else(|| RuntimeError::new(CliErrorCode::LocalState, "installation is missing"))
}

fn in_keyring(backend: &str) -> Result<bool, RuntimeError> {
    let backend = CredentialBackend::from_str(backend).map_err(credential_error)?;
    Ok(backend == CredentialBackend::OsNative)
}

async fn confirm_replacement(
    db: &LocalDatabase,
    error: &CredentialError,
    username: Option<&str>,
    options: &SetupOptions,
) -> Result<(), RuntimeError> {
    let Some(username) = username else {
        // Only the unreadable credential identifies an anonymous machine to the registry. A new
        // one starts without its subscriptions, and the next sync would remove those skills.
        if db.managed_skills().await.map_err(local_error)?.is_empty()
            && db.local_forks().await.map_err(local_error)?.is_empty()
        {
            return Ok(());
        }
        return Err(RuntimeError::new(
            CliErrorCode::CredentialUnavailable,
            format!(
                "cannot read the saved credential ({error}), and registering again would drop \
                 this anonymous machine's subscriptions; unlock the keyring, then run this again"
            ),
        )
        .recovery("denju setup --file-credentials"));
    };
    let consequence =
        format!("This machine must log in to {username} again, which needs the password.");
    if options.yes
        || (!options.json
            && confirm(&format!(
                "Cannot read the saved login: {error}.\n{consequence}\nContinue? [y/N] "
            ))?)
    {
        return Ok(());
    }
    Err(RuntimeError::new(
        CliErrorCode::ConfirmationRequired,
        format!("cannot read the saved login ({error}). {consequence}"),
    )
    .recovery("denju setup --file-credentials --yes"))
}
