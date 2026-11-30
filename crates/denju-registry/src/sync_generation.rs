use denju_wire::ApiError;

use crate::{Registry, identity_support::SubscriptionSubject, internal_api_error};

impl Registry {
    pub async fn public_sync_generation(&self) -> Result<String, ApiError> {
        sqlx::query_scalar(
            "SELECT encode(sha256(convert_to(COALESCE(jsonb_agg(jsonb_build_array(r.id,n.slug,r.slug,r.generation,r.latest_release_version)
             ORDER BY r.id)::text,'[]'),'UTF8')),'hex') FROM resources r JOIN namespaces n ON n.id=r.owner_namespace_id
             WHERE r.visibility='public' AND r.deleted_at IS NULL AND r.latest_release_version IS NOT NULL",
        ).fetch_one(&self.pool).await.map_err(internal_api_error)
    }

    pub async fn personal_sync_generation(&self, bearer: &str) -> Result<String, ApiError> {
        let subject = self.subscription_subject(bearer).await?;
        let SubscriptionSubject::User(user) = subject else {
            return Err(denju_wire::ApiError::new(
                denju_wire::ApiErrorCode::Unauthorized,
                "account session required",
            ));
        };
        let mut tx = self.begin_actor_tx(user).await?;
        let stamp = sqlx::query_scalar(include_str!("sync_generation.sql"))
            .bind(user)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal_api_error)?;
        tx.commit().await.map_err(internal_api_error)?;
        Ok(stamp)
    }
}
