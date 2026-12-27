---
title: Troubleshooting
description: Diagnose setup, registry, synchronization, validation, quota, conflict, projection, and upgrade problems with the smallest useful Denju commands.
order: 42
category: Reference
summary: "Start with status for resource blockers and doctor for installation problems; Denju preserves local work instead of repairing destructively."
---

Two commands answer different questions:

```bash
denju status
denju doctor
```

Use **status** when a skill, pack, or desired-state source is blocked. Use **doctor** when the Denju installation, background service, credential store, registry connection, or harness projections may be unhealthy.

## “Setup required”

Run:

```bash
denju setup
```

If you intend to use a self-hosted registry, include it on the initial setup command:

```bash
denju setup --registry https://denju.example.com
```

An existing installation is intentionally bound to one registry in v1.

## Registry unavailable

Check network reachability and the registry's readiness endpoint. Your owned valid local edits remain queued; Denju does not discard them because the server is offline.

The daemon checks local changes independently of registry requests. A filesystem event can trigger a capture after a short debounce. A ten-second scan covers missed events, and full content verification has its own five-minute deadline.

Transient registry failures retry with exponential backoff and jitter, starting near 30 seconds. Set `DENJU_DAEMON_MAX_BACKOFF_SECONDS` in the daemon process environment to change the one-hour maximum (accepted range 30 through 86,400 seconds). Credential, configuration, and content errors use the long retry interval, except that a locked or unresponsive keyring is retried like a registry failure. Changing the session or registry invalidates the cached client and triggers a fresh attempt. A successful check resets the failure count.

`~/.denju/run/daemon.metrics.json` records the last local capture time in `updated_at_unix_ms`, the last full verification, consecutive remote failures, a fixed error category and timestamp, the next retry time, and the latest successful remote check. Its `process` section samples resident memory, virtual memory, thread count, and available descriptor or handle counts about once a minute. Unavailable measurements are null. Use `denju login` for a rejected session and `denju doctor` to check the registry configuration.

When connectivity returns:

```bash
denju sync
```

## The system keyring is locked

Denju keeps its credentials in the system keyring. On a Linux machine that you only reach over SSH, nobody signs in at the screen, so the keyring can stay locked and synchronization stops. Move the credentials into files instead:

```bash
denju setup --file-credentials
```

The files are in `~/.denju/credentials` and only your user can read them. They are not encrypted, so anyone who can act as your user or read an unencrypted disk can use them. Later logins on this machine use files too.

If the keyring can be read, the current login moves over. If it cannot, Denju asks before it registers the machine again, and you then log in with your password:

```bash
denju login @you
```

The old session stays valid until you revoke it. Find it with `denju devices`.

A machine without a Denju account cannot be registered again while it has subscriptions, because they belong to the credential in the keyring. Unlock the keyring first, then run the command again.

## A skill is paused after editing

Run:

```bash
denju status
```

Common reasons:

- the working tree is temporarily invalid;
- `SKILL.md` name was edited directly and needs explicit `denju rename`;
- two devices created overlapping edits;
- a fork needs explicit upstream synchronization/resolution;
- two desired-state sources require incompatible revisions.

Denju preserves the local working content in these cases rather than overwriting it with remote state.

## A managed skill disappeared

Check its sources:

```bash
denju status
```

A direct subscription may have been removed, a pack may no longer require the resource, team membership/assignment may have changed, access may have been revoked, or the resource may have been unpublished/deleted/quarantined.

If no active source requires a skill, removal is expected behavior.

## A harness does not see a managed skill

Run:

```bash
denju doctor
```

Doctor checks the recorded Codex and Claude Code roots, broken Denju-managed links, stale/duplicate projections, interrupted migrations, and service state. It repairs Denju-owned projection state without treating unrelated user skills as disposable.

Codex always uses Denju's direct managed links under `~/.agents/skills`; changing `CODEX_HOME` does not move them. If `CLAUDE_CONFIG_DIR` changes, invoking Denju resolves and repairs the managed Claude projection at the new `$CLAUDE_CONFIG_DIR/skills` location.

## Storage quota exceeded

Inspect usage:

```bash
denju usage
```

Local editing can continue. Eligible unreleased private history can be pruned explicitly:

```bash
denju history prune @you/skill
```

Published and otherwise protected history is not silently deleted.

## A subscribed skill changed after I edited it

Editing an ordinary upstream subscription should create a fork rather than mutate the upstream resource.

Inspect:

```bash
denju status
```

If upstream has advanced, synchronize deliberately:

```bash
denju fork sync @you/skill
```

## Team policy is fighting my personal version

Team enforcement is stronger than personal desired state but does not erase the personal relationship.

`denju status` shows which source currently governs the skill. If two teams require incompatible revisions, neither wins silently; resolve the governing team assignment instead.

## Upgrade failed

Denju's upgrade path stages and verifies the new executable, updates/restarts the background service, and runs a health probe. A failed health check rolls the installation back to the previous binary/package version.

After any interrupted or unusual upgrade state:

```bash
denju doctor
```

## Need machine-readable diagnostics?

Add `--json`:

```bash
denju --json status
denju --json doctor
```

See [Automation and JSON output](/docs/reference/automation-json) for stable envelope and error-code behavior.
