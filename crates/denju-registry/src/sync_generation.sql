WITH direct AS (
    SELECT resource_id, pinned_release_version, retain_on_delete
    FROM account_subscriptions WHERE user_id = $1
), memberships AS (
    SELECT m.team_namespace_id, m.role, t.members_can_publish
    FROM team_memberships m JOIN teams t ON t.namespace_id = m.team_namespace_id
    WHERE m.user_id = $1
), assignments AS (
    SELECT a.team_namespace_id, a.pack_resource_id FROM team_pack_assignments a
    JOIN memberships m USING (team_namespace_id)
), owned AS (
    SELECT r.id FROM resources r WHERE r.owner_namespace_id IN (
        SELECT namespace_id FROM users WHERE id = $1
        UNION SELECT team_namespace_id FROM memberships
    )
), proposals AS (
    SELECT id, generation, state, source_resource_id, target_resource_id
    FROM skill_proposals WHERE proposer_user_id = $1 OR target_resource_id IN (SELECT id FROM owned)
), roots AS (
    SELECT resource_id AS id FROM direct
    UNION SELECT pack_resource_id FROM assignments
    UNION SELECT id FROM owned
    UNION SELECT source_resource_id FROM proposals
    UNION SELECT target_resource_id FROM proposals
), watched AS (
    SELECT id FROM roots
    UNION SELECT skill_resource_id FROM pack_members WHERE pack_resource_id IN (SELECT id FROM roots)
    UNION SELECT upstream_resource_id FROM skill_forks WHERE resource_id IN (SELECT id FROM owned)
), parts AS (
    SELECT jsonb_build_array('actor', $1::uuid) AS part
    UNION ALL SELECT jsonb_build_array('sub', d) FROM direct d
    UNION ALL SELECT jsonb_build_array('team', m) FROM memberships m
    UNION ALL SELECT jsonb_build_array('assignment', a) FROM assignments a
    UNION ALL SELECT jsonb_build_array('proposal', p) FROM proposals p
    UNION ALL SELECT jsonb_build_array('resource', r.id, n.slug, r.generation, r.latest_release_version, r.visibility, r.deleted_at)
        FROM resources r LEFT JOIN namespaces n ON n.id=r.owner_namespace_id WHERE r.id IN (SELECT id FROM watched)
    UNION ALL SELECT jsonb_build_array('workspace', w.resource_id, w.workspace_user_id, w.generation, encode(w.revision_id, 'hex'))
        FROM skill_private_workspaces w WHERE w.resource_id IN (SELECT id FROM watched)
    UNION ALL SELECT jsonb_build_array('share', ps.resource_id) FROM private_skill_shares ps WHERE ps.recipient_user_id=$1 AND ps.resource_id IN (SELECT id FROM watched)
    UNION ALL SELECT jsonb_build_array('pack', p.resource_id, p.current_version) FROM pack_state p WHERE p.resource_id IN (SELECT id FROM roots)
    UNION ALL SELECT jsonb_build_array('fork', f.resource_id, f.upstream_resource_id, encode(f.sync_base_revision_id,'hex'), f.promotion_pending)
        FROM skill_forks f WHERE f.resource_id IN (SELECT id FROM owned)
    UNION ALL SELECT jsonb_build_array('conflict', c.resource_id, c.conflict_id) FROM skill_workspace_conflicts c WHERE c.resolved_at IS NULL AND c.resource_id IN (SELECT id FROM owned)
)
SELECT encode(sha256(convert_to(jsonb_agg(part ORDER BY part)::text, 'UTF8')), 'hex') FROM parts
