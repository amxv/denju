use std::str::FromStr;

use denju_client::{ClientError, RegistryClient};
use denju_local::{
    CredentialBackend, CredentialError, CredentialManager, IdentityRecord, InstallCredential,
    InstallationRecord, LocalDatabase, LocalDiscoveryRecord, LocalPaths, OwnedSkillRecord,
    ResolvedHarnessRoots, SessionCredential,
};
use denju_wire::{ApiErrorCode, CliErrorCode, RegistryLimits};
use url::Url;

use crate::setup::{RuntimeError, prepare_current_harness_roots};

#[derive(Clone)]
pub(crate) struct InstalledContext {
    pub(crate) paths: LocalPaths,
    pub(crate) db: LocalDatabase,
    pub(crate) roots: ResolvedHarnessRoots,
    pub(crate) client: RegistryClient,
    pub(crate) limits: RegistryLimits,
}

pub(crate) struct CatalogContext {
    pub(crate) paths: LocalPaths,
    pub(crate) db: LocalDatabase,
    pub(crate) client: RegistryClient,
    pub(crate) owned_skills: Vec<OwnedSkillRecord>,
    pub(crate) local_discovery: Vec<LocalDiscoveryRecord>,
}

pub(crate) async fn catalog_context() -> Result<CatalogContext, RuntimeError> {
    let paths = LocalPaths::discover().map_err(local_error)?;
    if !paths.state_db.is_file() {
        return Err(
            RuntimeError::new(CliErrorCode::SetupRequired, "Denju is not set up")
                .recovery("denju setup"),
        );
    }
    let db = LocalDatabase::open(&paths.state_db)
        .await
        .map_err(local_error)?;
    let local = db.catalog_state().await.map_err(local_error)?;
    let installation = local.installation.ok_or_else(|| {
        RuntimeError::new(CliErrorCode::SetupRequired, "Denju is not set up")
            .recovery("denju setup")
    })?;
    let origin = Url::parse(&installation.registry_origin)
        .map_err(|error| RuntimeError::new(CliErrorCode::LocalState, error.to_string()))?;
    let has_session = local
        .identity
        .as_ref()
        .is_some_and(|identity| identity.session_backend.is_some());
    let client = if has_session {
        let bearer = load_active_bearer(&paths, &db, &installation).await?;
        RegistryClient::authenticated(origin, bearer).map_err(client_error)?
    } else {
        RegistryClient::new(origin).map_err(client_error)?
    };
    Ok(CatalogContext {
        paths,
        db,
        client,
        owned_skills: local.owned_skills,
        local_discovery: local.discovery_records,
    })
}

pub(crate) async fn installed_context(
    authenticated: bool,
) -> Result<InstalledContext, RuntimeError> {
    let paths = LocalPaths::discover().map_err(local_error)?;
    if !paths.state_db.is_file() {
        return Err(
            RuntimeError::new(CliErrorCode::SetupRequired, "Denju is not set up")
                .recovery("denju setup"),
        );
    }
    let db = LocalDatabase::open(&paths.state_db)
        .await
        .map_err(local_error)?;
    let installation = db
        .installation()
        .await
        .map_err(local_error)?
        .ok_or_else(|| {
            RuntimeError::new(CliErrorCode::SetupRequired, "Denju is not set up")
                .recovery("denju setup")
        })?;
    let origin = Url::parse(&installation.registry_origin)
        .map_err(|error| RuntimeError::new(CliErrorCode::LocalState, error.to_string()))?;
    let client = if authenticated {
        let bearer = load_active_bearer(&paths, &db, &installation).await?;
        RegistryClient::authenticated(origin, bearer).map_err(client_error)?
    } else {
        RegistryClient::new(origin).map_err(client_error)?
    };
    let roots = prepare_current_harness_roots(&paths, &db).await?;
    context_with_client(paths, db, roots, client, &installation, authenticated).await
}

pub(crate) async fn context_with_client(
    paths: LocalPaths,
    db: LocalDatabase,
    roots: ResolvedHarnessRoots,
    client: RegistryClient,
    installation: &InstallationRecord,
    authenticated: bool,
) -> Result<InstalledContext, RuntimeError> {
    let now = now_unix_ms();
    let cached = db
        .cached_capabilities(installation.registry_origin.clone(), now - 86_400_000)
        .await
        .map_err(local_error)?;
    let capabilities = match cached
        .and_then(|s| serde_json::from_str::<denju_wire::RegistryCapabilities>(&s).ok())
        .filter(|value| crate::setup::validate_capabilities(value).is_ok())
    {
        Some(value) => value,
        None => {
            let value = client.capabilities().await.map_err(client_error)?;
            crate::setup::validate_capabilities(&value)?;
            db.save_capabilities(
                installation.registry_origin.clone(),
                now,
                serde_json::to_string(&value).map_err(local_error)?,
            )
            .await
            .map_err(local_error)?;
            value
        }
    };
    if authenticated
        && let Some(identity) = db.identity().await.map_err(local_error)?
        && identity.author_principal_id.is_none()
        && identity.session_backend.is_some()
    {
        let remote = client.identity().await.map_err(client_error)?;
        db.save_identity(
            IdentityRecord {
                user_id: remote.user_id,
                namespace_id: remote.namespace_id,
                username: remote.username,
                session_id: identity.session_id,
                session_backend: identity.session_backend,
                author_principal_id: Some(remote.author_principal_id),
            },
            now_unix_ms(),
        )
        .await
        .map_err(local_error)?;
    }
    Ok(InstalledContext {
        paths,
        db,
        roots,
        client,
        limits: capabilities.limits,
    })
}

pub(crate) async fn authenticated_registry_client(
    paths: &LocalPaths,
    db: &LocalDatabase,
) -> Result<RegistryClient, RuntimeError> {
    let installation = db
        .installation()
        .await
        .map_err(local_error)?
        .ok_or_else(|| {
            RuntimeError::new(CliErrorCode::SetupRequired, "Denju is not set up")
                .recovery("denju setup")
        })?;
    let origin = Url::parse(&installation.registry_origin)
        .map_err(|error| RuntimeError::new(CliErrorCode::LocalState, error.to_string()))?;
    let bearer = load_active_bearer(paths, db, &installation).await?;
    RegistryClient::authenticated(origin, bearer).map_err(client_error)
}

fn load_credential(
    paths: &LocalPaths,
    installation: &InstallationRecord,
) -> Result<InstallCredential, RuntimeError> {
    let backend =
        CredentialBackend::from_str(&installation.credential_backend).map_err(credential_error)?;
    CredentialManager::load(paths, backend).map_err(credential_error)
}

async fn load_active_bearer(
    paths: &LocalPaths,
    db: &LocalDatabase,
    installation: &InstallationRecord,
) -> Result<String, RuntimeError> {
    bearer_for_identity(
        paths,
        installation,
        db.identity().await.map_err(local_error)?.as_ref(),
    )
}

pub(crate) fn bearer_for_identity(
    paths: &LocalPaths,
    installation: &InstallationRecord,
    identity: Option<&IdentityRecord>,
) -> Result<String, RuntimeError> {
    if let Some(identity) = identity {
        let backend_name = identity.session_backend.as_deref().ok_or_else(|| {
            RuntimeError::new(
                CliErrorCode::CredentialUnavailable,
                format!("{} is not logged in on this device", identity.username),
            )
            .recovery(format!("denju login {}", identity.username))
        })?;
        let backend = CredentialBackend::from_str(backend_name).map_err(credential_error)?;
        let session: SessionCredential =
            CredentialManager::load_session(paths, backend).map_err(|error| {
                let mut error = credential_error(error);
                error
                    .recovery
                    .get_or_insert_with(|| format!("denju login {}", identity.username));
                error
            })?;
        Ok(session.bearer_token())
    } else {
        Ok(load_credential(paths, installation)?.bearer_token())
    }
}

pub(crate) fn client_error(error: ClientError) -> RuntimeError {
    match &error {
        ClientError::UnexpectedStatus(status) if matches!(status.as_u16(), 401 | 403) => {
            RuntimeError::new(
                CliErrorCode::CredentialUnavailable,
                "registry rejected the credential",
            )
        }
        ClientError::UnexpectedStatus(status) if status.as_u16() == 404 => {
            RuntimeError::new(CliErrorCode::NotFound, "registry endpoint was not found")
        }
        ClientError::UnexpectedStatus(status)
            if status.is_client_error() && !matches!(status.as_u16(), 408 | 429) =>
        {
            RuntimeError::new(
                CliErrorCode::InvalidArguments,
                format!("registry returned HTTP {status}"),
            )
        }
        ClientError::Registry(api) if api.code == ApiErrorCode::NotFound => {
            RuntimeError::new(CliErrorCode::NotFound, api.message.clone())
        }
        ClientError::ContentMismatch(_) => {
            RuntimeError::new(CliErrorCode::ContentVerification, error.to_string())
                .recovery("denju sync")
        }
        ClientError::Registry(api) if api.code == ApiErrorCode::QuotaExceeded => {
            RuntimeError::new(CliErrorCode::QuotaExceeded, api.message.clone())
        }
        ClientError::Registry(api)
            if matches!(
                api.code,
                ApiErrorCode::InvalidRequest
                    | ApiErrorCode::InvalidRequestHash
                    | ApiErrorCode::OperationConflict
                    | ApiErrorCode::GenerationConflict
            ) =>
        {
            RuntimeError::new(CliErrorCode::InvalidArguments, api.message.clone())
        }
        ClientError::Registry(api) if api.code == ApiErrorCode::Unauthorized => {
            RuntimeError::new(CliErrorCode::CredentialUnavailable, api.message.clone())
        }
        _ => RuntimeError::new(CliErrorCode::RegistryUnavailable, error.to_string())
            .recovery("denju doctor"),
    }
}

pub(crate) fn credential_error(error: CredentialError) -> RuntimeError {
    let mut result = RuntimeError::new(CliErrorCode::CredentialUnavailable, error.to_string());
    result.keyring_waiting = matches!(error, CredentialError::KeyringLocked);
    if error.is_keyring_failure() {
        result.recovery("denju setup --file-credentials")
    } else {
        result
    }
}

pub(crate) fn local_error(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new(CliErrorCode::LocalState, error.to_string()).recovery("denju doctor")
}

pub(crate) fn now_unix_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}
