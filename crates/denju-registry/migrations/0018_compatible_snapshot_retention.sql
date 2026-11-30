-- Keep historical v1 archives readable throughout the registry upgrade.
CREATE TABLE snapshot_storage (
    object_key text PRIMARY KEY CHECK (object_key ~ '^snapshots/v2/[0-9a-f]{64}\.tar\.zst$'),
    present boolean NOT NULL DEFAULT false,
    grace_seconds bigint NOT NULL CHECK (grace_seconds >= 300),
    review_after timestamptz
);
CREATE INDEX snapshot_storage_review ON snapshot_storage(review_after) WHERE review_after IS NOT NULL;
CREATE INDEX snapshot_revision_key_idx ON resource_revision_snapshots(snapshot_key);
CREATE INDEX snapshot_release_key_idx ON skill_releases(snapshot_key);
CREATE INDEX snapshot_workspace_key_idx ON skill_private_workspaces(snapshot_key);
GRANT SELECT, INSERT, UPDATE, DELETE ON snapshot_storage TO denju_worker;

CREATE TABLE staging_leases (
    object_key text PRIMARY KEY CHECK (object_key LIKE 'staging/%'),
    expires_at timestamptz NOT NULL
);
CREATE INDEX staging_leases_expiry ON staging_leases(expires_at);
GRANT SELECT, INSERT, UPDATE, DELETE ON staging_leases TO denju_worker;

CREATE FUNCTION denju_snapshot_reference() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP <> 'DELETE' THEN
        IF NEW.snapshot_key LIKE 'snapshots/v2/%' THEN
            PERFORM 1 FROM public.snapshot_storage WHERE object_key=NEW.snapshot_key AND present FOR SHARE;
            IF NOT FOUND THEN RAISE EXCEPTION 'snapshot upload must be retried' USING ERRCODE='23503'; END IF;
        END IF;
    END IF;
    IF TG_OP <> 'INSERT' THEN
        IF TG_OP='DELETE' OR OLD.snapshot_key IS DISTINCT FROM NEW.snapshot_key THEN
            UPDATE public.snapshot_storage SET review_after=now()+make_interval(secs=>grace_seconds::double precision)
            WHERE object_key=OLD.snapshot_key;
        END IF;
    END IF;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION denju_snapshot_reference() FROM PUBLIC;
CREATE TRIGGER snapshot_revision_reference BEFORE INSERT OR UPDATE OF snapshot_key OR DELETE ON resource_revision_snapshots
    FOR EACH ROW EXECUTE FUNCTION denju_snapshot_reference();
CREATE TRIGGER snapshot_release_reference BEFORE INSERT OR UPDATE OF snapshot_key OR DELETE ON skill_releases
    FOR EACH ROW EXECUTE FUNCTION denju_snapshot_reference();
CREATE TRIGGER snapshot_workspace_reference BEFORE INSERT OR UPDATE OF snapshot_key OR DELETE ON skill_private_workspaces
    FOR EACH ROW EXECUTE FUNCTION denju_snapshot_reference();
