use std::collections::BTreeMap;

use denju_core::{
    BlobId, OwnedSkillEntry, SkillManifest, SkillManifestEntry, SkillManifestTree, TreeEntryKind,
};
use denju_wire::{ApiError, ApiErrorCode, RequestHash};
use uuid::Uuid;

use crate::{Registry, RegistryError, internal_api_error};

pub(crate) fn manifest_blobs(manifest: &SkillManifest) -> Result<BTreeMap<BlobId, u64>, ApiError> {
    let mut blobs = BTreeMap::new();
    for entry in manifest.entries() {
        if let SkillManifestEntry::File { blob, size, .. } = entry
            && let Some(existing) = blobs.insert(*blob, *size)
            && existing != *size
        {
            return Err(ApiError::new(
                ApiErrorCode::InvalidRequest,
                "the same blob ID is declared with inconsistent sizes",
            ));
        }
    }
    Ok(blobs)
}

pub(crate) fn owned_entries_from_manifest(
    manifest: &SkillManifest,
    bytes: &BTreeMap<BlobId, Vec<u8>>,
) -> Result<Vec<OwnedSkillEntry>, ApiError> {
    manifest
        .entries()
        .iter()
        .map(|entry| match entry {
            SkillManifestEntry::File {
                path,
                blob,
                executable,
                ..
            } => Ok(OwnedSkillEntry::File {
                path: path.clone(),
                bytes: bytes.get(blob).cloned().ok_or_else(|| {
                    ApiError::new(ApiErrorCode::Internal, "verified blob disappeared")
                })?,
                executable: *executable,
            }),
            SkillManifestEntry::Directory { path } => {
                Ok(OwnedSkillEntry::Directory { path: path.clone() })
            }
            SkillManifestEntry::Symlink { path, target } => Ok(OwnedSkillEntry::Symlink {
                path: path.clone(),
                target: target.clone(),
            }),
        })
        .collect()
}

pub(crate) async fn proven_blob_keys(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    namespace: Uuid,
    expected: &BTreeMap<BlobId, u64>,
    staged: &BTreeMap<BlobId, (u64, String)>,
) -> Result<BTreeMap<BlobId, String>, ApiError> {
    let required: Vec<Vec<u8>> = expected
        .keys()
        .filter(|id| !staged.contains_key(id))
        .map(|id| id.as_bytes().to_vec())
        .collect();
    let mut keys = BTreeMap::new();
    if required.is_empty() {
        return Ok(keys);
    }
    let rows = sqlx::query_as::<_, (Vec<u8>, i64, String)>(
        "SELECT cb.blob_id,cb.size_bytes,cb.object_key FROM namespace_blob_reachability nbr \
         JOIN canonical_blobs cb ON cb.blob_id=nbr.blob_id \
         WHERE nbr.namespace_id=$1 AND nbr.blob_id=ANY($2::bytea[])",
    )
    .bind(namespace)
    .bind(&required)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal_api_error)?;
    for (bytes, size, key) in rows {
        let id = BlobId::from_bytes(decode_32(&bytes, "canonical blob ID")?);
        if u64::try_from(size).ok().as_ref() != expected.get(&id) {
            return Err(ApiError::new(
                ApiErrorCode::Internal,
                "canonical object size is invalid",
            ));
        }
        keys.insert(id, key);
    }
    if keys.len() != required.len() {
        return Err(ApiError::new(
            ApiErrorCode::InvalidRequest,
            "required object proof is missing; rerun prepare",
        ));
    }
    Ok(keys)
}

pub(crate) fn verify_blob(blob: BlobId, expected_size: u64, bytes: &[u8]) -> Result<(), ApiError> {
    if u64::try_from(bytes.len()).ok() != Some(expected_size) || BlobId::hash(bytes) != blob {
        return Err(ApiError::new(
            ApiErrorCode::InvalidRequest,
            format!("staged object {blob} failed size or SHA-256 verification"),
        ));
    }
    Ok(())
}

pub(crate) async fn enforce_namespace_quota(
    registry: &Registry,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    namespace_id: Uuid,
    blobs: &BTreeMap<BlobId, u64>,
) -> Result<(), ApiError> {
    let current = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(sum(cb.size_bytes),0)::bigint FROM namespace_blob_reachability nbr \
         JOIN canonical_blobs cb ON cb.blob_id=nbr.blob_id WHERE nbr.namespace_id=$1",
    )
    .bind(namespace_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal_api_error)?;
    let ids = blobs
        .keys()
        .map(|id| id.as_bytes().to_vec())
        .collect::<Vec<_>>();
    let proven = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT blob_id FROM namespace_blob_reachability WHERE namespace_id=$1 AND blob_id=ANY($2::bytea[])"
    ).bind(namespace_id).bind(ids).fetch_all(&mut **tx).await.map_err(internal_api_error)?
        .into_iter().collect::<std::collections::BTreeSet<_>>();
    let additional = blobs
        .iter()
        .filter(|(id, _)| !proven.contains(id.as_bytes().as_slice()))
        .try_fold(0u64, |sum, (_, size)| sum.checked_add(*size))
        .ok_or_else(|| {
            ApiError::new(
                ApiErrorCode::QuotaExceeded,
                "namespace logical usage overflow",
            )
        })?;
    let current = u64::try_from(current)
        .map_err(|_| ApiError::new(ApiErrorCode::Internal, "namespace logical usage is invalid"))?;
    let projected = current.checked_add(additional).ok_or_else(|| {
        ApiError::new(
            ApiErrorCode::QuotaExceeded,
            "namespace logical usage overflow",
        )
    })?;
    if projected > registry.limits.namespace_storage_bytes {
        return Err(ApiError::new(
            ApiErrorCode::QuotaExceeded,
            format!(
                "namespace storage quota exceeded: {projected} > {} bytes",
                registry.limits.namespace_storage_bytes
            ),
        ));
    }
    Ok(())
}

pub(crate) async fn persist_canonical_blobs(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    blobs: &BTreeMap<BlobId, u64>,
) -> Result<(), ApiError> {
    let ids = blobs
        .keys()
        .map(|id| id.as_bytes().to_vec())
        .collect::<Vec<_>>();
    let sizes = blobs
        .values()
        .map(|size| i64::try_from(*size))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ApiError::new(ApiErrorCode::Internal, "blob size exceeds database range"))?;
    let keys = blobs
        .keys()
        .map(|id| canonical_blob_key(*id))
        .collect::<Vec<_>>();
    let consistent = sqlx::query_scalar::<_, bool>(
        "SELECT COALESCE(bool_and(denju_persist_canonical_blob(id,size,key)),true)
         FROM unnest($1::bytea[],$2::bigint[],$3::text[]) AS b(id,size,key)",
    )
    .bind(ids)
    .bind(sizes)
    .bind(keys)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal_api_error)?;
    if !consistent {
        return Err(ApiError::new(
            ApiErrorCode::Internal,
            "canonical blob metadata conflicts with its content identity",
        ));
    }
    Ok(())
}

pub(crate) async fn persist_trees(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    trees: &[SkillManifestTree],
) -> Result<(), ApiError> {
    let ids = trees
        .iter()
        .map(|tree| tree.id().as_bytes().to_vec())
        .collect::<Vec<_>>();
    sqlx::query(
        "INSERT INTO merkle_trees (tree_id) SELECT unnest($1::bytea[]) ON CONFLICT DO NOTHING",
    )
    .bind(&ids)
    .execute(&mut **tx)
    .await
    .map_err(internal_api_error)?;
    let mut rows = Vec::new();
    for tree in trees {
        for entry in tree.entries() {
            let (kind, blob, child, executable, target) = match entry.kind() {
                TreeEntryKind::File { blob, executable } => (
                    "file",
                    Some(blob.to_string()),
                    None,
                    Some(*executable),
                    None,
                ),
                TreeEntryKind::Directory { tree } => {
                    ("directory", None, Some(tree.to_string()), None, None)
                }
                TreeEntryKind::Symlink { target } => {
                    ("symlink", None, None, None, Some(target.as_str()))
                }
            };
            rows.push(
                serde_json::json!({"tree":tree.id().to_string(),"name":entry.name(),"kind":kind,
                "blob":blob,"child":child,"executable":executable,"target":target}),
            );
        }
    }
    let consistent = sqlx::query_scalar::<_, bool>(
        "SELECT COALESCE(bool_and(denju_persist_tree_entry(decode(tree,'hex'),name,kind,
         decode(blob,'hex'),decode(child,'hex'),executable,target)),true)
         FROM jsonb_to_recordset($1) AS e(tree text,name text,kind text,blob text,child text,executable boolean,target text)"
    ).bind(serde_json::Value::Array(rows)).fetch_one(&mut **tx).await.map_err(internal_api_error)?;
    if !consistent {
        return Err(ApiError::new(
            ApiErrorCode::Internal,
            "stored tree entry conflicts with its semantic identity",
        ));
    }
    Ok(())
}

pub(crate) async fn persist_revision(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    revision_id: &[u8; 32],
    root_tree_id: &[u8; 32],
    author_principal_id: Uuid,
    operation_id: Uuid,
) -> Result<(), ApiError> {
    let consistent = sqlx::query_scalar::<_, bool>("SELECT denju_persist_revision($1,$2,$3,$4)")
        .bind(revision_id.as_slice())
        .bind(root_tree_id.as_slice())
        .bind(author_principal_id)
        .bind(operation_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(internal_api_error)?;
    if !consistent {
        return Err(ApiError::new(
            ApiErrorCode::Internal,
            "stored revision conflicts with its semantic revision identity",
        ));
    }
    Ok(())
}

pub(crate) fn canonical_blob_key(blob: BlobId) -> String {
    let id = blob.to_string();
    format!("blobs/sha256/{}/{id}", &id[..2])
}

pub(crate) fn ensure_request_hash(stored: &[u8], supplied: RequestHash) -> Result<(), ApiError> {
    if stored != supplied.as_bytes() {
        return Err(ApiError::new(
            ApiErrorCode::OperationConflict,
            "operation_id was already used with different request content",
        ));
    }
    Ok(())
}

pub(crate) fn decode_32(value: &[u8], field: &str) -> Result<[u8; 32], ApiError> {
    value.try_into().map_err(|_| {
        ApiError::new(
            ApiErrorCode::Internal,
            format!("{field} is not a 32-byte value"),
        )
    })
}

pub(crate) fn object_store_api_error(error: RegistryError) -> ApiError {
    ApiError::new(ApiErrorCode::Unavailable, error.to_string())
}
