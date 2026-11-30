use denju_core::BlobId;
use denju_wire::ApiError;

use crate::{Registry, RegistryError, ingest::object_store_api_error, internal_api_error};

impl Registry {
    pub(crate) async fn renew_staging_leases(&self, keys: Vec<String>) -> Result<(), ApiError> {
        if keys.is_empty() {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO staging_leases (object_key,expires_at)
            SELECT k,now()+interval '7 days' FROM unnest($1::text[]) k ORDER BY k
            ON CONFLICT (object_key) DO UPDATE SET expires_at=excluded.expires_at",
        )
        .bind(keys)
        .execute(&self.worker_pool)
        .await
        .map_err(internal_api_error)?;
        Ok(())
    }

    pub async fn drain_staging_gc(&self, limit: u32) -> Result<(), ApiError> {
        for _ in 0..limit.min(64) {
            let mut tx = self.begin_worker_tx().await?;
            let key: Option<String> = sqlx::query_scalar(
                "SELECT object_key FROM staging_leases WHERE expires_at<=now()
                ORDER BY expires_at,object_key LIMIT 1 FOR UPDATE SKIP LOCKED",
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal_api_error)?;
            let Some(key) = key else {
                tx.commit().await.map_err(internal_api_error)?;
                break;
            };
            self.objects
                .delete(&key)
                .await
                .map_err(object_store_api_error)?;
            sqlx::query("DELETE FROM staging_leases WHERE object_key=$1")
                .bind(&key)
                .execute(&mut *tx)
                .await
                .map_err(internal_api_error)?;
            tx.commit().await.map_err(internal_api_error)?;
        }
        Ok(())
    }
    pub(crate) async fn store_snapshot(&self, bytes: &[u8]) -> Result<String, RegistryError> {
        let key = format!("snapshots/v2/{}.tar.zst", BlobId::hash(bytes));
        let grace = i64::try_from(self.gc_grace.as_secs().max(300)).unwrap_or(i64::MAX);
        // Record the candidate before uploading. A crash after the PUT can then be reclaimed.
        sqlx::query(
            "INSERT INTO snapshot_storage (object_key,grace_seconds,review_after)
                     VALUES ($1,$2,now()+make_interval(secs=>$2::bigint::double precision))
                     ON CONFLICT (object_key) DO NOTHING",
        )
        .bind(&key)
        .bind(grace)
        .execute(&self.worker_pool)
        .await?;
        let mut tx = self.worker_pool.begin().await?;
        let present: bool = sqlx::query_scalar(
            "SELECT present FROM snapshot_storage WHERE object_key=$1 FOR UPDATE",
        )
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?;
        if !present {
            self.objects.put(&key, bytes).await?;
        }
        sqlx::query("UPDATE snapshot_storage SET present=true,review_after=now()+make_interval(secs=>grace_seconds::double precision) WHERE object_key=$1")
            .bind(&key).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(key)
    }

    pub async fn drain_snapshot_gc(&self, limit: u32) -> Result<(), ApiError> {
        for _ in 0..limit.min(64) {
            let mut tx = self.begin_worker_tx().await?;
            let candidate: Option<(String, bool)> = sqlx::query_as(
                "SELECT object_key,present FROM snapshot_storage WHERE review_after<=now()
                ORDER BY review_after,object_key LIMIT 1 FOR UPDATE SKIP LOCKED",
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal_api_error)?;
            let Some((key, present)) = candidate else {
                tx.commit().await.map_err(internal_api_error)?;
                break;
            };
            // This second statement sees references committed before our row lock. The
            // insert/update triggers block new references until the decision commits.
            let reachable: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM resource_revision_snapshots WHERE snapshot_key=$1)
                OR EXISTS (SELECT 1 FROM skill_releases WHERE snapshot_key=$1)
                OR EXISTS (SELECT 1 FROM skill_private_workspaces WHERE snapshot_key=$1)",
            )
            .bind(&key)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal_api_error)?;
            if reachable {
                sqlx::query("UPDATE snapshot_storage SET review_after=NULL WHERE object_key=$1")
                    .bind(&key)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal_api_error)?;
            } else if present {
                // Commit the tombstone before an external DELETE. If deletion succeeds but
                // its response is lost, the next publisher must PUT before it can reuse it.
                sqlx::query("UPDATE snapshot_storage SET present=false WHERE object_key=$1")
                    .bind(&key)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal_api_error)?;
            } else {
                self.objects
                    .delete(&key)
                    .await
                    .map_err(object_store_api_error)?;
                sqlx::query("DELETE FROM snapshot_storage WHERE object_key=$1")
                    .bind(&key)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal_api_error)?;
            }
            tx.commit().await.map_err(internal_api_error)?;
        }
        Ok(())
    }
}
