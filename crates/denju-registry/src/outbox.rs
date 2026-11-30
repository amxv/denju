use denju_wire::{ApiError, ApiErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{Registry, internal_api_error};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ResourceEvent {
    resource_id: String,
    generation: u64,
}

#[derive(Debug, Serialize)]
struct SkillReleaseEvent<'a> {
    resource_id: String,
    generation: u64,
    release_version: u64,
    revision_id: &'a str,
}

impl Registry {
    pub async fn drain_outbox(&self, limit: u32) -> Result<usize, ApiError> {
        crate::observability::record_outbox_drain();
        let limit = i64::from(limit.clamp(1, 256));
        let mut tx = self.begin_worker_tx().await?;
        let count = sqlx::query("WITH batch AS (
            SELECT event_id FROM outbox_events WHERE dispatched_at IS NULL ORDER BY event_id LIMIT $1 FOR UPDATE SKIP LOCKED
        ) UPDATE outbox_events o SET dispatched_at=now() FROM batch WHERE o.event_id=batch.event_id")
            .bind(limit).execute(&mut *tx).await.map_err(internal_api_error)?.rows_affected() as usize;
        tx.commit().await.map_err(internal_api_error)?;
        crate::observability::record_outbox_dispatched(count);
        Ok(count)
    }
}

pub(crate) async fn record_resource_change(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    resource_id: Uuid,
    generation: u64,
) -> Result<(), ApiError> {
    record_named_resource_event(tx, resource_id, generation, "resource_changed").await
}

pub(crate) async fn record_named_resource_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    resource_id: Uuid,
    generation: u64,
    authority_event_kind: &str,
) -> Result<(), ApiError> {
    let payload = serde_json::to_value(ResourceEvent {
        resource_id: resource_id.to_string(),
        generation,
    })
    .map_err(|error| ApiError::new(ApiErrorCode::Internal, error.to_string()))?;
    record_authority_event(tx, resource_id, generation, authority_event_kind, payload).await
}

pub(crate) async fn record_skill_release(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    resource_id: Uuid,
    generation: u64,
    release_version: u64,
    revision_id: &str,
) -> Result<(), ApiError> {
    let payload = serde_json::to_value(SkillReleaseEvent {
        resource_id: resource_id.to_string(),
        generation,
        release_version,
        revision_id,
    })
    .map_err(|error| ApiError::new(ApiErrorCode::Internal, error.to_string()))?;
    record_authority_event(
        tx,
        resource_id,
        generation,
        "skill_release_published",
        payload,
    )
    .await
}

async fn record_authority_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    resource_id: Uuid,
    generation: u64,
    authority_event_kind: &str,
    payload: Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO authority_events (event_kind,resource_id,resource_generation,payload_json) \
         VALUES ($1,$2,$3,$4)",
    )
    .bind(authority_event_kind)
    .bind(resource_id)
    .bind(
        i64::try_from(generation).map_err(|_| {
            ApiError::new(ApiErrorCode::Internal, "generation exceeds database range")
        })?,
    )
    .bind(payload.clone())
    .execute(&mut **tx)
    .await
    .map_err(internal_api_error)?;
    Ok(())
}
