pub(super) const MIGRATION_V1: &str = r#"
CREATE TABLE IF NOT EXISTS installation (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    registry_origin TEXT NOT NULL,
    installation_id TEXT NOT NULL,
    author_principal_id TEXT NOT NULL,
    credential_backend TEXT NOT NULL,
    created_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS harness_config (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    codex_root TEXT NOT NULL,
    claude_root TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS operation_journal (
    operation_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('planned', 'staged', 'verified', 'switched', 'complete')),
    payload_json TEXT NOT NULL,
    created_at_unix_ms INTEGER NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS service_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    kind TEXT NOT NULL,
    persistent INTEGER NOT NULL CHECK (persistent IN (0, 1)),
    running INTEGER NOT NULL CHECK (running IN (0, 1)),
    detail TEXT
);

CREATE TABLE IF NOT EXISTS work_leases (
    resource_key TEXT PRIMARY KEY,
    holder TEXT NOT NULL,
    expires_at_unix_ms INTEGER NOT NULL
);

PRAGMA user_version = 1;
"#;

pub(super) const MIGRATION_V2: &str = r#"
CREATE TABLE IF NOT EXISTS subscriptions (
    resource_id TEXT PRIMARY KEY,
    locator TEXT NOT NULL UNIQUE,
    owner TEXT NOT NULL,
    skill_name TEXT NOT NULL,
    resource_generation INTEGER NOT NULL,
    release_version INTEGER NOT NULL,
    desired_revision_id TEXT NOT NULL,
    harness_name TEXT,
    materialized_revision_id TEXT,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS subscriptions_skill_name_idx
    ON subscriptions (skill_name, resource_id);

PRAGMA user_version = 2;
"#;

pub(super) const MIGRATION_V3: &str = r#"
CREATE TABLE IF NOT EXISTS identity_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    user_id TEXT NOT NULL,
    namespace_id TEXT NOT NULL,
    username TEXT NOT NULL,
    session_id TEXT,
    session_backend TEXT,
    updated_at_unix_ms INTEGER NOT NULL
);

PRAGMA user_version = 3;
"#;

pub(super) const MIGRATION_V4: &str = r#"
CREATE TABLE IF NOT EXISTS owned_skills (
    resource_id TEXT PRIMARY KEY,
    locator TEXT NOT NULL UNIQUE,
    owner TEXT NOT NULL,
    skill_name TEXT NOT NULL,
    resource_generation INTEGER NOT NULL,
    desired_revision_id TEXT NOT NULL,
    harness_name TEXT,
    materialized_revision_id TEXT,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS owned_skills_skill_name_idx
    ON owned_skills (skill_name, resource_id);

PRAGMA user_version = 4;
"#;

pub(super) const MIGRATION_V5: &str = r#"
BEGIN IMMEDIATE;
ALTER TABLE identity_state ADD COLUMN author_principal_id TEXT;

CREATE TABLE IF NOT EXISTS workspace_state (
    resource_id TEXT PRIMARY KEY REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    base_generation INTEGER NOT NULL CHECK (base_generation > 0),
    base_revision_id TEXT NOT NULL,
    local_head_revision_id TEXT NOT NULL,
    valid_root_tree_id TEXT NOT NULL,
    working_generation_path TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('clean', 'queued', 'paused_validation', 'pending_rename', 'conflict', 'quota')),
    error_message TEXT,
    pending_rename TEXT,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_file_index (
    resource_id TEXT NOT NULL REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('file', 'directory', 'symlink')),
    size_bytes INTEGER,
    mtime_ns INTEGER,
    executable INTEGER CHECK (executable IS NULL OR executable IN (0, 1)),
    blob_id TEXT,
    symlink_target TEXT,
    PRIMARY KEY (resource_id, path),
    CHECK (
        (kind = 'file' AND size_bytes IS NOT NULL AND mtime_ns IS NOT NULL AND executable IS NOT NULL AND blob_id IS NOT NULL AND symlink_target IS NULL)
        OR (kind = 'directory' AND size_bytes IS NULL AND mtime_ns IS NULL AND executable IS NULL AND blob_id IS NULL AND symlink_target IS NULL)
        OR (kind = 'symlink' AND size_bytes IS NULL AND mtime_ns IS NULL AND executable IS NULL AND blob_id IS NULL AND symlink_target IS NOT NULL)
    )
);

CREATE TABLE IF NOT EXISTS local_revisions (
    operation_id TEXT PRIMARY KEY,
    resource_id TEXT NOT NULL REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    revision_id TEXT NOT NULL UNIQUE,
    parent_revision_id TEXT NOT NULL,
    expected_generation INTEGER NOT NULL CHECK (expected_generation > 0),
    root_tree_id TEXT NOT NULL,
    manifest_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued', 'synced')),
    created_at_unix_ms INTEGER NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS local_revisions_queue_idx
    ON local_revisions (resource_id, state, expected_generation, created_at_unix_ms);

CREATE TABLE IF NOT EXISTS derived_projection_state (
    resource_id TEXT PRIMARY KEY REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    harness_name TEXT NOT NULL,
    baseline_root_tree_id TEXT NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);
PRAGMA user_version = 5;
COMMIT;
"#;

pub(super) const MIGRATION_V6: &str = r#"
ALTER TABLE subscriptions ADD COLUMN retain_on_delete INTEGER NOT NULL DEFAULT 0 CHECK (retain_on_delete IN (0, 1));
ALTER TABLE subscriptions ADD COLUMN retained_after_delete INTEGER NOT NULL DEFAULT 0 CHECK (retained_after_delete IN (0, 1));
PRAGMA user_version = 6;
"#;

pub(super) const MIGRATION_V7: &str = r#"
BEGIN IMMEDIATE;

-- Preserve the existing Phase-8 local revision insert shape. parent_revision_id remains the CAS
-- expected head and first ancestry parent; merge revisions add only the optional second parent.
ALTER TABLE local_revisions ADD COLUMN merge_parent_revision_id TEXT;

CREATE TABLE workspace_content_conflicts (
    conflict_id TEXT PRIMARY KEY,
    resource_id TEXT NOT NULL UNIQUE REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    base_revision_id TEXT NOT NULL,
    head_a_revision_id TEXT NOT NULL,
    head_b_revision_id TEXT NOT NULL,
    active_revision_id TEXT NOT NULL,
    remote_generation INTEGER NOT NULL CHECK (remote_generation > 0),
    working_root_tree_id TEXT NOT NULL,
    resolution_required INTEGER NOT NULL DEFAULT 0 CHECK (resolution_required IN (0, 1)),
    conflict_paths_json TEXT NOT NULL CHECK (json_valid(conflict_paths_json)),
    created_at_unix_ms INTEGER NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL,
    CHECK (head_a_revision_id <> head_b_revision_id)
);

PRAGMA user_version = 7;
COMMIT;
"#;

pub(super) const MIGRATION_V8: &str = r#"
BEGIN IMMEDIATE;

ALTER TABLE subscriptions ADD COLUMN live_private INTEGER NOT NULL DEFAULT 0 CHECK (live_private IN (0, 1));
ALTER TABLE subscriptions ADD COLUMN desired_root_tree_id TEXT NOT NULL DEFAULT '';

CREATE TABLE local_forks (
    resource_id TEXT PRIMARY KEY REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    upstream_resource_id TEXT NOT NULL,
    upstream_locator TEXT NOT NULL,
    created_from_revision_id TEXT NOT NULL,
    sync_base_revision_id TEXT NOT NULL,
    desired_name TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('local', 'name_conflict')),
    created_at_unix_ms INTEGER NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX local_forks_upstream_idx
    ON local_forks (upstream_resource_id);

CREATE TABLE subscription_edit_locks (
    resource_id TEXT PRIMARY KEY REFERENCES subscriptions(resource_id) ON DELETE CASCADE,
    message TEXT NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);

PRAGMA user_version = 8;
COMMIT;
"#;

pub(super) const MIGRATION_V9: &str = r#"
BEGIN IMMEDIATE;

CREATE TABLE fork_sync_conflicts (
    resource_id TEXT PRIMARY KEY REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    sync_base_revision_id TEXT NOT NULL,
    fork_revision_id TEXT NOT NULL,
    upstream_revision_id TEXT NOT NULL,
    conflict_paths_json TEXT NOT NULL CHECK (json_valid(conflict_paths_json)),
    created_at_unix_ms INTEGER NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);

PRAGMA user_version = 9;
COMMIT;
"#;

pub(super) const MIGRATION_V10: &str = r#"
BEGIN IMMEDIATE;

CREATE TABLE pack_subscriptions (
    pack_resource_id TEXT PRIMARY KEY,
    locator TEXT NOT NULL,
    resource_generation INTEGER NOT NULL CHECK (resource_generation >= 0),
    pack_version INTEGER NOT NULL CHECK (pack_version > 0),
    degraded INTEGER NOT NULL DEFAULT 0 CHECK (degraded IN (0,1)),
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE pack_skill_sources (
    pack_resource_id TEXT NOT NULL REFERENCES pack_subscriptions(pack_resource_id) ON DELETE CASCADE,
    resource_id TEXT NOT NULL,
    locator TEXT NOT NULL,
    owner TEXT NOT NULL,
    skill_name TEXT NOT NULL,
    resource_generation INTEGER NOT NULL CHECK (resource_generation >= 0),
    desired_revision_id TEXT NOT NULL,
    unavailable_reason TEXT,
    updated_at_unix_ms INTEGER NOT NULL,
    PRIMARY KEY (pack_resource_id, resource_id)
);

CREATE INDEX pack_skill_sources_resource_idx ON pack_skill_sources(resource_id, pack_resource_id);

CREATE TABLE pack_materialized_skills (
    resource_id TEXT PRIMARY KEY,
    locator TEXT NOT NULL,
    owner TEXT NOT NULL,
    skill_name TEXT NOT NULL,
    resource_generation INTEGER NOT NULL CHECK (resource_generation >= 0),
    desired_revision_id TEXT NOT NULL,
    harness_name TEXT,
    materialized_revision_id TEXT NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE pack_source_conflicts (
    resource_id TEXT PRIMARY KEY,
    source_pack_ids_json TEXT NOT NULL CHECK (json_valid(source_pack_ids_json)),
    revision_ids_json TEXT NOT NULL CHECK (json_valid(revision_ids_json)),
    message TEXT NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL
);

CREATE TABLE pack_apply_journal (
    operation_id TEXT PRIMARY KEY,
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json)),
    state TEXT NOT NULL CHECK (state IN ('verified','complete')),
    updated_at_unix_ms INTEGER NOT NULL
);

PRAGMA user_version = 10;
COMMIT;
"#;

pub(super) const MIGRATION_V11: &str = r#"
BEGIN IMMEDIATE;

ALTER TABLE owned_skills ADD COLUMN workspace_generation INTEGER NOT NULL DEFAULT 1 CHECK (workspace_generation > 0);
UPDATE owned_skills SET workspace_generation=resource_generation;

PRAGMA user_version = 11;
COMMIT;
"#;

pub(super) const MIGRATION_V12: &str = r#"
BEGIN IMMEDIATE;

-- Relationship state and active local projection ownership are separate concerns. A stronger
-- desired source (notably an enforced team assignment) suppresses a weaker source without
-- deleting the weaker relationship, so removing policy can reactivate it deterministically.
CREATE TABLE desired_source_suppressions (
    source_kind TEXT NOT NULL CHECK (source_kind IN ('subscription','owned')),
    resource_id TEXT NOT NULL,
    enforcing_source_id TEXT NOT NULL,
    updated_at_unix_ms INTEGER NOT NULL,
    PRIMARY KEY (source_kind, resource_id)
);

ALTER TABLE pack_source_conflicts RENAME COLUMN source_pack_ids_json TO source_ids_json;
ALTER TABLE pack_source_conflicts ADD COLUMN source_labels_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(source_labels_json));
ALTER TABLE pack_materialized_skills ADD COLUMN desired_root_tree_id TEXT NOT NULL DEFAULT '';

-- Phase-12 pack tables keyed subscriptions by pack resource, which could not represent the
-- same pack being required directly and by one or more teams. Catalog rows are disposable
-- remote cache; materialized state/journals remain intact while this cache is rebuilt.
DROP TABLE pack_skill_sources;
DROP TABLE pack_subscriptions;

CREATE TABLE pack_subscriptions (
    source_id TEXT PRIMARY KEY,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('direct','team_assignment')),
    source_label TEXT NOT NULL,
    source_team_id TEXT,
    enforced INTEGER NOT NULL CHECK (enforced IN (0,1)),
    pack_resource_id TEXT NOT NULL,
    locator TEXT NOT NULL,
    resource_generation INTEGER NOT NULL CHECK (resource_generation >= 0),
    pack_version INTEGER NOT NULL CHECK (pack_version > 0),
    degraded INTEGER NOT NULL DEFAULT 0 CHECK (degraded IN (0,1)),
    updated_at_unix_ms INTEGER NOT NULL,
    CHECK ((source_kind='team_assignment') = (source_team_id IS NOT NULL)),
    CHECK ((source_kind='team_assignment') = (enforced=1))
);

CREATE INDEX pack_subscriptions_pack_idx
    ON pack_subscriptions(pack_resource_id, source_id);

CREATE TABLE pack_skill_sources (
    source_id TEXT NOT NULL REFERENCES pack_subscriptions(source_id) ON DELETE CASCADE,
    pack_resource_id TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    locator TEXT NOT NULL,
    owner TEXT NOT NULL,
    skill_name TEXT NOT NULL,
    resource_generation INTEGER NOT NULL CHECK (resource_generation >= 0),
    desired_revision_id TEXT NOT NULL,
    unavailable_reason TEXT,
    updated_at_unix_ms INTEGER NOT NULL,
    PRIMARY KEY (source_id, resource_id)
);

CREATE INDEX pack_skill_sources_resource_idx
    ON pack_skill_sources(resource_id, source_id);

PRAGMA user_version = 12;
COMMIT;
"#;

pub(super) const MIGRATION_V13: &str = r#"
BEGIN IMMEDIATE;

-- Automatic forks created from edited direct subscriptions consume that subscription when they
-- are promoted. Enforced-team edits are different: policy remains active and any weaker personal
-- relationship must survive, so their fork promotion must never request subscription replacement.
ALTER TABLE local_forks ADD COLUMN replace_subscription INTEGER NOT NULL DEFAULT 1 CHECK (replace_subscription IN (0,1));

PRAGMA user_version = 13;
COMMIT;
"#;

pub(super) const MIGRATION_V14: &str = r#"
BEGIN IMMEDIATE;

-- Discovery metadata is extracted while Denju already validates a workspace. Search never needs
-- to scan SKILL.md bodies, and the table intentionally contains no body/script bytes.
CREATE TABLE skill_discovery_metadata (
    resource_id TEXT PRIMARY KEY REFERENCES owned_skills(resource_id) ON DELETE CASCADE,
    description TEXT NOT NULL,
    license TEXT,
    compatibility TEXT,
    updated_at_unix_ms INTEGER NOT NULL
);

-- Anonymous follows are local intent bound to the registry's stable user ID. Claim/login may
-- transfer them into the account without ever involving desired-state or projection tables.
CREATE TABLE anonymous_follows (
    user_id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    updated_at_unix_ms INTEGER NOT NULL
);

PRAGMA user_version = 14;
COMMIT;
"#;

pub(super) const MIGRATION_V15: &str = r#"
BEGIN IMMEDIATE;
CREATE TABLE fork_status_cache (
    installation_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    observed_at INTEGER NOT NULL,
    heads_json TEXT NOT NULL,
    PRIMARY KEY (installation_id, user_id)
);
CREATE TABLE registry_capabilities (
    origin TEXT PRIMARY KEY,
    fetched_at INTEGER NOT NULL,
    payload TEXT NOT NULL
);
CREATE TABLE package_review (resource_id TEXT PRIMARY KEY);
INSERT INTO package_review SELECT resource_id FROM owned_skills;
ALTER TABLE local_revisions ADD COLUMN send_started INTEGER NOT NULL DEFAULT 1;
ALTER TABLE local_revisions ADD COLUMN local_draft INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 15;
COMMIT;
"#;
