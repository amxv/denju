use std::str::FromStr;

use denju_core::{AuthorPrincipalId, OperationId, Revision, RevisionId, TreeId};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{LocalDbError, LocalRevisionRecord};

/// The caller holds a write transaction. Once a sender claims the previous operation,
/// retries must retain its original immutable identity and compare-and-swap parent.
pub(crate) fn coalesce(
    tx: &Transaction<'_>,
    author: AuthorPrincipalId,
    next: &mut LocalRevisionRecord,
) -> Result<(), LocalDbError> {
    let previous = tx.query_row(
        "SELECT r.operation_id,r.parent_revision_id,r.expected_generation
         FROM local_revisions r JOIN workspace_state w ON w.resource_id=r.resource_id
         WHERE r.resource_id=?1 AND r.revision_id=?2 AND w.local_head_revision_id=r.revision_id
           AND r.expected_generation=?3 AND r.state='queued' AND r.local_draft=0 AND r.send_started=0
           AND r.merge_parent_revision_id IS NULL",
        params![next.resource_id,next.expected_head_revision_id,next.expected_generation.saturating_sub(1)],
        |r| Ok((r.get::<_, String>(0)?,r.get::<_, String>(1)?,r.get::<_, i64>(2)?))
    ).optional()?;
    let Some((operation, parent, generation)) = previous else {
        return Ok(());
    };
    let root =
        TreeId::from_str(&next.root_tree_id).map_err(|e| LocalDbError::Corrupt(e.to_string()))?;
    let base = RevisionId::from_str(&parent).map_err(|e| LocalDbError::Corrupt(e.to_string()))?;
    let id = OperationId::from_str(&next.operation_id)
        .map_err(|e| LocalDbError::Corrupt(e.to_string()))?;
    let checkpoint = Revision::new(root, vec![base], author, id)
        .map_err(|e| LocalDbError::Corrupt(e.to_string()))?;
    tx.execute(
        "UPDATE local_revisions SET local_draft=1 WHERE operation_id=?1",
        [operation],
    )?;
    next.expected_generation = generation;
    next.parent_revision_ids = vec![parent.clone()];
    next.expected_head_revision_id = parent;
    next.revision_id = checkpoint.id().to_string();
    Ok(())
}
