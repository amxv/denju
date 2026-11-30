use super::{ForkStatus, RuntimeError, local_error};
use denju_local::LocalDatabase;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(serde::Deserialize, Serialize)]
struct UpstreamChange {
    resource_id: String,
    locator: String,
    upstream_locator: String,
    base: String,
    head: String,
}

pub(crate) fn upstream_changes(
    catalog: &denju_wire::PrivateSkillCatalog,
) -> Result<String, RuntimeError> {
    let changes = catalog
        .skills
        .iter()
        .filter_map(|skill| {
            let fork = skill.fork.as_ref()?;
            let head = catalog.upstream_heads.get(&fork.upstream_resource_id)?;
            (head != &fork.sync_base_revision_id).then(|| UpstreamChange {
                resource_id: skill.resource_id.clone(),
                locator: skill.locator.clone(),
                upstream_locator: fork.upstream_locator.clone(),
                base: fork.sync_base_revision_id.clone(),
                head: head.clone(),
            })
        })
        .collect::<Vec<_>>();
    serde_json::to_string(&changes).map_err(local_error)
}

pub(super) async fn append_cached(
    db: &LocalDatabase,
    locators: &BTreeMap<String, String>,
    forks: &mut Vec<ForkStatus>,
) -> Result<Option<i64>, RuntimeError> {
    let cache = db.fork_status().await.map_err(local_error)?;
    let upstream_checked_at_unix_ms = cache.as_ref().map(|(_, time)| *time);
    if let Some((json, _)) = cache {
        for change in serde_json::from_str::<Vec<UpstreamChange>>(&json).map_err(local_error)? {
            if !locators.contains_key(&change.resource_id) {
                continue;
            }
            forks.push(ForkStatus {
                resource_id: change.resource_id,
                locator: change.locator.clone(),
                state: "upstream_ahead",
                message: format!(
                    "{} advanced from {} to {}",
                    change.upstream_locator,
                    short_id(&change.base),
                    short_id(&change.head)
                ),
                next_commands: vec![format!("denju fork sync {}", change.locator)],
            });
        }
    }
    Ok(upstream_checked_at_unix_ms)
}

fn short_id(value: &str) -> &str {
    value.get(..12).unwrap_or(value)
}
