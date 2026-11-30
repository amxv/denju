use rusqlite::{OptionalExtension, params};

use super::{LocalDatabase, LocalDbError};

impl LocalDatabase {
    pub async fn require_package_review(&self, ids: Vec<String>) -> Result<(), LocalDbError> {
        self.call(move |db| {
            let tx = db.transaction()?;
            for id in ids {
                tx.execute("INSERT OR IGNORE INTO package_review VALUES (?1)", [id])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn requires_package_review(&self, id: String) -> Result<bool, LocalDbError> {
        self.call(move |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM package_review WHERE resource_id=?1)",
                [id],
                |r| r.get(0),
            )?)
        })
        .await
    }

    pub(crate) async fn finish_package_review(&self, id: String) -> Result<(), LocalDbError> {
        self.call(move |db| {
            db.execute("DELETE FROM package_review WHERE resource_id=?1", [id])?;
            Ok(())
        })
        .await
    }
    pub async fn save_fork_status(
        &self,
        user_id: String,
        installation_id: String,
        heads_json: String,
        observed_at: i64,
    ) -> Result<(), LocalDbError> {
        self.call(move |db| {
            db.execute(
                "INSERT INTO fork_status_cache (installation_id,user_id,heads_json,observed_at)
                 VALUES (?1,?2,?3,?4) ON CONFLICT (installation_id,user_id) DO UPDATE SET
                 heads_json=excluded.heads_json,observed_at=excluded.observed_at
                 WHERE excluded.observed_at >= fork_status_cache.observed_at",
                params![installation_id, user_id, heads_json, observed_at],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn fork_status(&self) -> Result<Option<(String, i64)>, LocalDbError> {
        self.call(|db| {
            Ok(db
                .query_row(
                    "SELECT c.heads_json,c.observed_at FROM fork_status_cache c
             JOIN installation i ON i.installation_id=c.installation_id
             JOIN identity_state u ON u.user_id=c.user_id WHERE u.session_backend IS NOT NULL",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?)
        })
        .await
    }

    pub async fn cached_capabilities(
        &self,
        origin: String,
        since: i64,
    ) -> Result<Option<String>, LocalDbError> {
        self.call(move |db| {
            Ok(db
                .query_row(
                    "SELECT payload FROM registry_capabilities WHERE origin=?1 AND fetched_at>=?2",
                    params![origin, since],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await
    }

    pub async fn save_capabilities(
        &self,
        origin: String,
        fetched_at: i64,
        payload: String,
    ) -> Result<(), LocalDbError> {
        self.call(move |db| {
            db.execute(
                "INSERT INTO registry_capabilities (origin,fetched_at,payload) VALUES (?1,?2,?3)
                 ON CONFLICT (origin) DO UPDATE SET fetched_at=excluded.fetched_at,payload=excluded.payload",
                params![origin, fetched_at, payload],
            )?;
            Ok(())
        }).await
    }
}
