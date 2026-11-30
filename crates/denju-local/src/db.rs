use std::{
    path::Path,
    sync::mpsc::{self, Sender},
    thread,
};

use denju_core::OperationId;
use rusqlite::{Connection, OptionalExtension, params};
use tokio::sync::oneshot;

mod remote_cache;
mod schema;
mod types;

use schema::*;
pub use types::*;

type Job = Box<dyn FnOnce(&mut Connection) + Send + 'static>;

#[derive(Clone)]
pub struct LocalDatabase {
    sender: Sender<Job>,
}

impl LocalDatabase {
    pub async fn remove_subscription_record(
        &self,
        resource_id: String,
    ) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "DELETE FROM subscriptions WHERE resource_id=?1",
                params![resource_id],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn open(path: impl AsRef<Path>) -> Result<Self, LocalDbError> {
        let path = path.as_ref().to_owned();
        let (sender, receiver) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = oneshot::channel();
        thread::Builder::new()
            .name("denju-sqlite".to_owned())
            .spawn(move || {
                let connection = open_connection(&path);
                match connection {
                    Ok(mut connection) => {
                        let _ = ready_tx.send(Ok(()));
                        while let Ok(job) = receiver.recv() {
                            job(&mut connection);
                        }
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
            })
            .map_err(LocalDbError::WorkerStart)?;
        ready_rx.await.map_err(|_| LocalDbError::WorkerStopped)??;
        Ok(Self { sender })
    }

    pub async fn installation(&self) -> Result<Option<InstallationRecord>, LocalDbError> {
        self.call(|connection| {
            Ok(connection
                .query_row(
                    "SELECT registry_origin, installation_id, author_principal_id, \
                     credential_backend, created_at_unix_ms FROM installation WHERE singleton = 1",
                    [],
                    |row| {
                        Ok(InstallationRecord {
                            registry_origin: row.get(0)?,
                            installation_id: row.get(1)?,
                            author_principal_id: row.get(2)?,
                            credential_backend: row.get(3)?,
                            created_at_unix_ms: row.get(4)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    pub async fn installation_and_identity(
        &self,
    ) -> Result<(Option<InstallationRecord>, Option<IdentityRecord>), LocalDbError> {
        self.call(|connection| {
            let installation = connection
                .query_row(
                    "SELECT registry_origin, installation_id, author_principal_id, \
                     credential_backend, created_at_unix_ms FROM installation WHERE singleton = 1",
                    [],
                    |row| {
                        Ok(InstallationRecord {
                            registry_origin: row.get(0)?,
                            installation_id: row.get(1)?,
                            author_principal_id: row.get(2)?,
                            credential_backend: row.get(3)?,
                            created_at_unix_ms: row.get(4)?,
                        })
                    },
                )
                .optional()?;
            let identity = connection
                .query_row(
                    "SELECT user_id, namespace_id, username, session_id, session_backend, author_principal_id \
                     FROM identity_state WHERE singleton=1",
                    [],
                    |row| {
                        Ok(IdentityRecord {
                            user_id: row.get(0)?,
                            namespace_id: row.get(1)?,
                            username: row.get(2)?,
                            session_id: row.get(3)?,
                            session_backend: row.get(4)?,
                            author_principal_id: row.get(5)?,
                        })
                    },
                )
                .optional()?;
            Ok((installation, identity))
        })
        .await
    }

    pub async fn clear_installation(&self) -> Result<(), LocalDbError> {
        self.call(|connection| {
            connection.execute("DELETE FROM installation WHERE singleton=1", [])?;
            Ok(())
        })
        .await
    }

    pub async fn identity(&self) -> Result<Option<IdentityRecord>, LocalDbError> {
        self.call(|connection| {
            Ok(connection
                .query_row(
                    "SELECT user_id, namespace_id, username, session_id, session_backend, author_principal_id \
                     FROM identity_state WHERE singleton=1",
                    [],
                    |row| {
                        Ok(IdentityRecord {
                            user_id: row.get(0)?,
                            namespace_id: row.get(1)?,
                            username: row.get(2)?,
                            session_id: row.get(3)?,
                            session_backend: row.get(4)?,
                            author_principal_id: row.get(5)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    pub async fn save_identity(
        &self,
        identity: IdentityRecord,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO identity_state \
                 (singleton,user_id,namespace_id,username,session_id,session_backend,author_principal_id,updated_at_unix_ms) \
                 VALUES (1,?1,?2,?3,?4,?5,?6,?7) \
                 ON CONFLICT(singleton) DO UPDATE SET \
                   user_id=excluded.user_id, namespace_id=excluded.namespace_id, username=excluded.username, \
                   session_id=excluded.session_id, session_backend=excluded.session_backend, author_principal_id=excluded.author_principal_id, \
                   updated_at_unix_ms=excluded.updated_at_unix_ms",
                params![
                    identity.user_id,
                    identity.namespace_id,
                    identity.username,
                    identity.session_id,
                    identity.session_backend,
                    identity.author_principal_id,
                    now_unix_ms,
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn clear_identity(&self) -> Result<(), LocalDbError> {
        self.call(|connection| {
            connection.execute("DELETE FROM identity_state WHERE singleton=1", [])?;
            Ok(())
        })
        .await
    }

    pub async fn clear_identity_session(&self, now_unix_ms: i64) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "UPDATE identity_state SET session_id=NULL,session_backend=NULL,updated_at_unix_ms=?1 WHERE singleton=1",
                params![now_unix_ms],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn save_installation(&self, record: InstallationRecord) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO installation \
                 (singleton, registry_origin, installation_id, author_principal_id, credential_backend, created_at_unix_ms) \
                 VALUES (1, ?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(singleton) DO UPDATE SET \
                 registry_origin=excluded.registry_origin, installation_id=excluded.installation_id, \
                 author_principal_id=excluded.author_principal_id, credential_backend=excluded.credential_backend",
                params![
                    record.registry_origin,
                    record.installation_id,
                    record.author_principal_id,
                    record.credential_backend,
                    record.created_at_unix_ms,
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn harness_config(&self) -> Result<Option<HarnessConfig>, LocalDbError> {
        self.call(|connection| {
            Ok(connection
                .query_row(
                    "SELECT codex_root, claude_root FROM harness_config WHERE singleton = 1",
                    [],
                    |row| {
                        Ok(HarnessConfig {
                            codex_root: row.get(0)?,
                            claude_root: row.get(1)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    pub async fn save_harness_config(&self, config: HarnessConfig) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO harness_config (singleton, codex_root, claude_root) VALUES (1, ?1, ?2) \
                 ON CONFLICT(singleton) DO UPDATE SET codex_root=excluded.codex_root, claude_root=excluded.claude_root",
                params![config.codex_root, config.claude_root],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn bootstrap_journal(&self) -> Result<Option<BootstrapJournal>, LocalDbError> {
        self.call(|connection| {
            let row = connection
                .query_row(
                    "SELECT operation_id, state, payload_json FROM operation_journal \
                     WHERE kind = 'setup_bootstrap' AND state != 'complete' \
                     ORDER BY created_at_unix_ms DESC LIMIT 1",
                    [],
                    |row| {
                        let operation_id: String = row.get(0)?;
                        let state: String = row.get(1)?;
                        let payload: String = row.get(2)?;
                        Ok((operation_id, state, payload))
                    },
                )
                .optional()?;
            row.map(|(operation_id, state, payload)| {
                Ok(BootstrapJournal {
                    operation_id: operation_id.parse().map_err(|error: denju_core::IdError| {
                        LocalDbError::Corrupt(error.to_string())
                    })?,
                    state: state.parse()?,
                    payload: serde_json::from_str(&payload)?,
                })
            })
            .transpose()
        })
        .await
    }

    pub async fn create_bootstrap_journal(
        &self,
        operation_id: OperationId,
        payload: BootstrapJournalPayload,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        let payload = serde_json::to_string(&payload)?;
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO operation_journal \
                 (operation_id, kind, state, payload_json, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES (?1, 'setup_bootstrap', 'planned', ?2, ?3, ?3)",
                params![operation_id.to_string(), payload, now_unix_ms],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn discard_planned_bootstrap(
        &self,
        operation_id: OperationId,
    ) -> Result<bool, LocalDbError> {
        self.call(move |connection| {
            let changed = connection.execute(
                "DELETE FROM operation_journal \
                 WHERE operation_id=?1 AND kind='setup_bootstrap' AND state='planned'",
                params![operation_id.to_string()],
            )?;
            Ok(changed == 1)
        })
        .await
    }

    pub async fn update_bootstrap(
        &self,
        operation_id: OperationId,
        expected: JournalState,
        next: JournalState,
        payload: BootstrapJournalPayload,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        if expected.next() != Some(next) {
            return Err(LocalDbError::InvalidJournalTransition { expected, next });
        }
        let payload = serde_json::to_string(&payload)?;
        self.call(move |connection| {
            let changed = connection.execute(
                "UPDATE operation_journal SET state=?1, payload_json=?2, updated_at_unix_ms=?3 \
                 WHERE operation_id=?4 AND state=?5",
                params![
                    next.as_str(),
                    payload,
                    now_unix_ms,
                    operation_id.to_string(),
                    expected.as_str(),
                ],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows.into());
            }
            Ok(())
        })
        .await
    }

    pub async fn account_delete_journal(
        &self,
    ) -> Result<Option<AccountDeleteJournal>, LocalDbError> {
        self.call(|connection| {
            let row = connection
                .query_row(
                    "SELECT operation_id,state,payload_json FROM operation_journal \
                     WHERE kind='account_delete_local' ORDER BY created_at_unix_ms DESC LIMIT 1",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            row.map(|(operation_id, state, payload)| {
                Ok(AccountDeleteJournal {
                    operation_id: operation_id.parse().map_err(|error: denju_core::IdError| {
                        LocalDbError::Corrupt(error.to_string())
                    })?,
                    state: state.parse()?,
                    payload: serde_json::from_str(&payload)?,
                })
            })
            .transpose()
        })
        .await
    }

    pub async fn create_account_delete_journal(
        &self,
        operation_id: OperationId,
        payload: AccountDeleteJournalPayload,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        let payload = serde_json::to_string(&payload)?;
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO operation_journal \
                 (operation_id,kind,state,payload_json,created_at_unix_ms,updated_at_unix_ms) \
                 VALUES (?1,'account_delete_local','planned',?2,?3,?3)",
                params![operation_id.to_string(), payload, now_unix_ms],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn advance_account_delete_journal(
        &self,
        operation_id: OperationId,
        expected: JournalState,
        next: JournalState,
        payload: AccountDeleteJournalPayload,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        if expected.next() != Some(next) {
            return Err(LocalDbError::InvalidJournalTransition { expected, next });
        }
        let payload = serde_json::to_string(&payload)?;
        self.call(move |connection| {
            let changed = connection.execute(
                "UPDATE operation_journal SET state=?1,payload_json=?2,updated_at_unix_ms=?3 \
                 WHERE operation_id=?4 AND kind='account_delete_local' AND state=?5",
                params![
                    next.as_str(),
                    payload,
                    now_unix_ms,
                    operation_id.to_string(),
                    expected.as_str(),
                ],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows.into());
            }
            Ok(())
        })
        .await
    }

    pub async fn finish_account_delete_journal(
        &self,
        operation_id: OperationId,
    ) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            let changed = connection.execute(
                "DELETE FROM operation_journal WHERE operation_id=?1 AND kind='account_delete_local' AND state='switched'",
                params![operation_id.to_string()],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows.into());
            }
            Ok(())
        })
        .await
    }

    pub async fn save_service(&self, service: ServiceRecord) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO service_state (singleton, kind, persistent, running, detail) \
                 VALUES (1, ?1, ?2, ?3, ?4) ON CONFLICT(singleton) DO UPDATE SET \
                 kind=excluded.kind, persistent=excluded.persistent, running=excluded.running, detail=excluded.detail",
                params![
                    service.kind,
                    if service.persistent { 1_i64 } else { 0_i64 },
                    if service.running { 1_i64 } else { 0_i64 },
                    service.detail,
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn service(&self) -> Result<Option<ServiceRecord>, LocalDbError> {
        self.call(|connection| {
            Ok(connection
                .query_row(
                    "SELECT kind, persistent, running, detail FROM service_state WHERE singleton=1",
                    [],
                    |row| {
                        Ok(ServiceRecord {
                            kind: row.get(0)?,
                            persistent: row.get::<_, i64>(1)? != 0,
                            running: row.get::<_, i64>(2)? != 0,
                            detail: row.get(3)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    pub async fn incomplete_operations(&self) -> Result<Vec<(String, JournalState)>, LocalDbError> {
        self.call(|connection| {
            let mut statement = connection.prepare(
                "SELECT operation_id, state FROM operation_journal WHERE state != 'complete' ORDER BY created_at_unix_ms",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut result = Vec::new();
            for row in rows {
                let (operation_id, state) = row?;
                result.push((operation_id, state.parse()?));
            }
            Ok(result)
        })
        .await
    }

    pub async fn import_journal_for_source(
        &self,
        source_path: String,
    ) -> Result<Option<ImportJournal>, LocalDbError> {
        self.call(move |connection| {
            let mut statement = connection.prepare(
                "SELECT operation_id, state, payload_json FROM operation_journal \
                 WHERE kind='import_skill' AND state != 'complete' ORDER BY created_at_unix_ms",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (operation_id, state, payload_json) = row?;
                let payload: ImportJournalPayload = serde_json::from_str(&payload_json)?;
                if payload.source_path == source_path {
                    return Ok(Some(ImportJournal {
                        operation_id: operation_id.parse().map_err(
                            |error: denju_core::IdError| LocalDbError::Corrupt(error.to_string()),
                        )?,
                        state: state.parse()?,
                        payload,
                    }));
                }
            }
            Ok(None)
        })
        .await
    }

    pub async fn create_import_journal(
        &self,
        operation_id: OperationId,
        payload: ImportJournalPayload,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        let payload = serde_json::to_string(&payload)?;
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO operation_journal \
                 (operation_id, kind, state, payload_json, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES (?1, 'import_skill', 'planned', ?2, ?3, ?3)",
                params![operation_id.to_string(), payload, now_unix_ms],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn update_import_journal(
        &self,
        operation_id: OperationId,
        expected: JournalState,
        next: JournalState,
        payload: ImportJournalPayload,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        if expected.next() != Some(next) {
            return Err(LocalDbError::InvalidJournalTransition { expected, next });
        }
        let payload = serde_json::to_string(&payload)?;
        self.call(move |connection| {
            let changed = connection.execute(
                "UPDATE operation_journal SET state=?1,payload_json=?2,updated_at_unix_ms=?3 \
                 WHERE operation_id=?4 AND kind='import_skill' AND state=?5",
                params![
                    next.as_str(),
                    payload,
                    now_unix_ms,
                    operation_id.to_string(),
                    expected.as_str(),
                ],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows.into());
            }
            Ok(())
        })
        .await
    }

    pub async fn remove_subscription(&self, resource_id: String) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "DELETE FROM subscriptions WHERE resource_id=?1",
                params![resource_id],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn clear_subscriptions(&self) -> Result<(), LocalDbError> {
        self.call(|connection| {
            connection.execute("DELETE FROM subscriptions", [])?;
            Ok(())
        })
        .await
    }

    pub async fn materialization_journals(
        &self,
    ) -> Result<Vec<MaterializationJournal>, LocalDbError> {
        self.call(|connection| {
            let mut statement = connection.prepare(
                "SELECT operation_id, state, payload_json FROM operation_journal \
                 WHERE kind='materialize_skill' AND state != 'complete' ORDER BY created_at_unix_ms",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            let mut journals = Vec::new();
            for row in rows {
                let (operation_id, state, payload) = row?;
                journals.push(MaterializationJournal {
                    operation_id: operation_id.parse().map_err(|error: denju_core::IdError| {
                        LocalDbError::Corrupt(error.to_string())
                    })?,
                    state: state.parse()?,
                    payload: serde_json::from_str(&payload)?,
                });
            }
            Ok(journals)
        })
        .await
    }

    pub async fn create_materialization_journal(
        &self,
        operation_id: OperationId,
        payload: MaterializationJournalPayload,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        let payload = serde_json::to_string(&payload)?;
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO operation_journal \
                 (operation_id, kind, state, payload_json, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES (?1, 'materialize_skill', 'planned', ?2, ?3, ?3)",
                params![operation_id.to_string(), payload, now_unix_ms],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn update_materialization_journal(
        &self,
        operation_id: OperationId,
        expected: JournalState,
        next: JournalState,
        now_unix_ms: i64,
    ) -> Result<(), LocalDbError> {
        if expected.next() != Some(next) {
            return Err(LocalDbError::InvalidJournalTransition { expected, next });
        }
        self.call(move |connection| {
            let changed = connection.execute(
                "UPDATE operation_journal SET state=?1, updated_at_unix_ms=?2 \
                 WHERE operation_id=?3 AND kind='materialize_skill' AND state=?4",
                params![
                    next.as_str(),
                    now_unix_ms,
                    operation_id.to_string(),
                    expected.as_str()
                ],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows.into());
            }
            Ok(())
        })
        .await
    }

    pub async fn discard_materialization_journal(
        &self,
        operation_id: OperationId,
    ) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "DELETE FROM operation_journal WHERE operation_id=?1 AND kind='materialize_skill' AND state IN ('planned','staged')",
                params![operation_id.to_string()],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn quick_check(&self) -> Result<(), LocalDbError> {
        self.call(|connection| {
            let result: String =
                connection.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
            if result == "ok" {
                Ok(())
            } else {
                Err(rusqlite::Error::InvalidQuery.into())
            }
        })
        .await
    }

    pub async fn claim_lease(
        &self,
        resource_key: String,
        holder: String,
        now_unix_ms: i64,
        ttl_ms: i64,
    ) -> Result<bool, LocalDbError> {
        if ttl_ms <= 0 {
            return Err(LocalDbError::InvalidLeaseTtl(ttl_ms));
        }
        self.call(move |connection| {
            let tx = connection.transaction()?;
            tx.execute(
                "DELETE FROM work_leases WHERE resource_key=?1 AND expires_at_unix_ms <= ?2",
                params![resource_key, now_unix_ms],
            )?;
            let changed = tx.execute(
                "INSERT INTO work_leases (resource_key, holder, expires_at_unix_ms) \
                 VALUES (?1, ?2, ?3) ON CONFLICT(resource_key) DO NOTHING",
                params![resource_key, holder, now_unix_ms.saturating_add(ttl_ms)],
            )?;
            tx.commit()?;
            Ok(changed == 1)
        })
        .await
    }

    pub async fn release_lease(
        &self,
        resource_key: String,
        holder: String,
    ) -> Result<(), LocalDbError> {
        self.call(move |connection| {
            connection.execute(
                "DELETE FROM work_leases WHERE resource_key=?1 AND holder=?2",
                params![resource_key, holder],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn call<R, F>(&self, operation: F) -> Result<R, LocalDbError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<R, LocalDbError> + Send + 'static,
    {
        let (result_tx, result_rx) = oneshot::channel();
        self.sender
            .send(Box::new(move |connection| {
                let _ = result_tx.send(operation(connection));
            }))
            .map_err(|_| LocalDbError::WorkerStopped)?;
        result_rx.await.map_err(|_| LocalDbError::WorkerStopped)?
    }
}

fn open_connection(path: &Path) -> Result<Connection, LocalDbError> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
    const CURRENT_SCHEMA_VERSION: i64 = 15;
    let mut version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > CURRENT_SCHEMA_VERSION {
        return Err(LocalDbError::UnsupportedSchema(version));
    }
    // WAL is a persistent database setting. Establish it once for a new Denju database rather
    // than querying/resetting it on every short-lived CLI invocation. Every historical Denju
    // local schema was created through this same open path, so an existing supported database is
    // already WAL-backed; doctor/schema tests remain responsible for detecting corruption.
    if version == 0 {
        connection.execute_batch("PRAGMA journal_mode=WAL;")?;
    }

    while version < CURRENT_SCHEMA_VERSION {
        let migration = match version {
            0 => MIGRATION_V1,
            1 => MIGRATION_V2,
            2 => MIGRATION_V3,
            3 => MIGRATION_V4,
            4 => MIGRATION_V5,
            5 => MIGRATION_V6,
            6 => MIGRATION_V7,
            7 => MIGRATION_V8,
            8 => MIGRATION_V9,
            9 => MIGRATION_V10,
            10 => MIGRATION_V11,
            11 => MIGRATION_V12,
            12 => MIGRATION_V13,
            13 => MIGRATION_V14,
            14 => MIGRATION_V15,
            _ => return Err(LocalDbError::UnsupportedSchema(version)),
        };
        connection.execute_batch(migration)?;
        version = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    }
    Ok(connection)
}

#[cfg(test)]
mod tests;
