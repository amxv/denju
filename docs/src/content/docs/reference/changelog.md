---
title: Changelog
description: User-facing Denju release history.
order: 43
category: Reference
summary: New CLI capabilities, synchronization behavior, projection changes, upgrades, and compatibility fixes.
---

This changelog tracks code and product changes in Denju. It intentionally skips docs-site-only updates.

## 0.4.2 (2026-12-27)

- Added `denju upgrade --auto on`, which lets the background service upgrade Denju once a day on macOS and Linux. It is off by default. Use `--auto off` to stop and `--auto status` to see the last check.
- Added `denju setup --file-credentials`, which keeps credentials in files only you can read. Use it on servers and other Linux machines where nobody signs in at a screen to unlock the keyring. It also moves a machine that is already set up.
- On Linux, the background service no longer asks to unlock a locked keyring. Each unanswered request left a file open in `gnome-keyring-daemon`, which could grow to several gigabytes. The service now reports the problem, retries with a growing pause, and recovers by itself when the keyring is unlocked or restarted.

## 0.4.1 (2026-11-30)

- The daemon keeps capturing local edits during registry outages, schedules full content verification by elapsed time, and reports retry and process health without recording credential or server error text.

- Skills distribute `SKILL.md` and individually declared files, including source, images, Office templates, PDFs, and audio. Use `denju import --dry-run` to review a package before import.
- Idle clients use periodic generation checks. Local edits and explicit sync can trigger updates immediately.
- Status reads locally cached fork information. Unsent drafts can share a remote checkpoint, while published releases retain their revision identity.
- The registry uses bounded storage cleanup and lighter database and object-transfer paths. Existing multi-file workspaces require file review before publishing.

## 0.3.8 — 2026-08-27

- Fixed renaming team-owned skills in cases where Denju could resolve the owner incorrectly.
- Improved built-in CLI help across Denju's command tree, including useful descriptions and examples for commands such as `rename`.

## 0.3.7 — 2026-08-27

- Stabilized skill projections when `~/.agents/skills` and another configured harness root resolve to the same directory, avoiding duplicate reconciliation work and projection oscillation.
- Made Denju recognize its own canonical projections through symlink resolution while still treating unrelated occupied names as unmanaged collisions.
- Kept collision aliases stable while a conflict exists and returned a skill to its canonical name cleanly once that conflict disappears.

## 0.3.6 — 2026-08-27

- Added `denju list` to show every skill tracked on the machine, including visibility, release version when available, active source, and pack relationships. JSON output also includes canonical and harness projection paths.
- Added clear progress output to `denju upgrade` for update checks, downloads, verification, installation, background-service restart, and rollback without leaking package-manager noise into the normal CLI experience.
- Hardened macOS background-service restarts during in-place upgrades so the existing LaunchAgent can reliably start the newly installed executable.

## 0.3.5 — 2026-08-27

- Moved the shared Agent Skills projection to flat entries directly under `~/.agents/skills`, matching the common cross-harness discovery layout instead of keeping Denju skills in a nested namespace.
- Preserved custom Claude skill roots while migrating older managed Codex projections to the shared Agent Skills root.
- Added stable, readable collision aliases for unmanaged names and preserved those assignments across reconciliation instead of renumbering projections unnecessarily.

## 0.3.4 — 2026-08-25

- Added first-class self-upgrade support for Denju installations managed by Vite+, alongside npm and standalone installations.
- Hardened upgrades with exact release-manifest size and checksum verification, post-install health checks, and automatic rollback to the previous working version when verification fails.
- Taught the npm launcher to detect its installation context so `denju upgrade` uses the package manager that actually installed Denju.

## 0.3.3 — 2026-08-25

- Fixed background synchronization for custom Claude Code installations by persisting the resolved Claude skills root and reusing it when the daemon does not inherit `CLAUDE_CONFIG_DIR`.

## 0.3.2 — 2026-08-25

No user-facing changes.

## 0.3.1 — 2026-08-25

- Fixed npm-managed upgrades on Windows so Denju updates the correct installed executable.

## 0.3.0 — 2026-08-25

- Shipped the first official Rust Denju release with identity and account credentials, public discovery and subscriptions, local skill import, private workspace synchronization, immutable publishing, history, diffing, and the full owned-resource lifecycle.
- Added private skill sharing, automatic forks, upstream proposals, conflict-aware synchronization, reproducible packs, teams, team-assigned packs, transfers, and social discovery.
- Added deterministic local generations and skill projections across supported harnesses, plus registry quarantine and validation boundaries for untrusted content.
- Added the hosted registry/server deployment path, standalone installers, npm distribution, release binaries, checksums, and container images.
