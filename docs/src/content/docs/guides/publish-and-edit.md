---
title: Private skills and publishing
description: Import an existing skill, keep it private across your devices, inspect history, optionally publish releases, and move skills into teams.
order: 11
category: Use Denju
summary: "Imported skills start private and sync across your signed-in devices; public publishing is an optional next step."
---

You can use this entire workflow without ever publishing publicly. Denju does not require a new package format; `SKILL.md` remains the agent-facing entry point.

## Import a skill

You must be signed in because import creates a skill owned by you or your team:

```bash
denju import ~/.agents/skills/my-skill
```

The directory name and `name` in `SKILL.md` must match. Every skill includes its root `SKILL.md`. List additional files by exact relative path in frontmatter.

```yaml
---
name: training-deck
description: Build a narrated training deck.
metadata:
  denju-include: |-
    scripts/build.py
    templates/training.pptx
    media/intro.mp3
---
```

Run `denju import --dry-run ./training-deck` to see the selected files, total size, and omitted paths before contacting the registry. A missing declaration list selects only `SKILL.md`. Each declared path must identify a regular file. Directories, symlinks and wildcard patterns are rejected.

| Content | Supported formats |
| --- | --- |
| Text and code | UTF-8 without NUL bytes, including extensionless scripts |
| Images | PNG, JPEG, WebP |
| Documents and templates | PDF, DOCX, DOTX, XLSX, XLTX, PPTX, POTX |
| Audio | MP3, WAV, FLAC, AAC, M4A, Ogg audio, Opus |

The complete skill may contain up to 256 files totaling 5 MiB before compression. Declared Office documents must match their internal package type. Macro-enabled Office formats are unsupported.

After Denju creates and verifies the managed copy, it moves the complete original directory into a `.denju-import-backups` folder outside harness discovery roots. The import result prints the backup path. That copy preserves excluded local files.

The imported skill starts private under your Denju name, for example `@alice/my-skill`.

## Private sync works before you publish

Valid saves are recorded locally. A burst of unsent edits can produce one remote checkpoint. Once an upload starts, Denju preserves its parent and operation identity across retries. Intermediate local drafts are available only on the machine that captured them. Explicit sync or publish flushes pending edits. Published releases stay immutable.

When upgrading an existing multi-file workspace, review the files to distribute and set `metadata.denju-include`. An explicitly empty string confirms that the skill should distribute only `SKILL.md`.

If all you want is one private skill kept current between a laptop and workstation, you can stop here. `denju publish` is not required.

You can also share that private skill with another Denju user without publishing it:

```bash
denju share @alice/my-skill @bob
```

This grants Bob private read/subscription access and prints the subscription command he can run. Sharing does not install the skill automatically and does not make it discoverable to everyone. If Bob subscribes, his copy follows your valid saved changes rather than waiting for public releases.

## Edit the managed skill normally

The managed skill remains an ordinary writable directory. Edit it through its Denju-managed path or through the copy your agent harness sees.

Denju waits for a complete save, validates the whole skill, and records a new private version when the meaningful content changed. Valid changes synchronize to your other signed-in devices. Invalid working content stays on the editing machine and pauses only that skill until you fix it.

Check state with:

```bash
denju status
```

## Inspect history

```bash
denju history @alice/my-skill
denju diff @alice/my-skill
denju diff @alice/my-skill v1 v3
```

Restore does not rewrite history. It takes an older revision and makes a new private revision from it:

```bash
denju restore @alice/my-skill <revision>
```

Export creates an ordinary unmanaged copy:

```bash
denju export @alice/my-skill ./my-skill-copy
denju export @alice/my-skill@v3 ./my-skill-v3
```

## Publish a public release when you choose

```bash
denju publish @alice/my-skill
denju publish @alice/my-skill --message "Improve review workflow"
```

For a personally owned skill, publishing makes the current private head public as the next immutable release: `v1`, `v2`, `v3`, and so on. Consumers see releases, not every private save you made while working.

Published history is append-only. Correct a bad release by publishing a newer one rather than rewriting the old release.

## Team-owned skills can stay private to the team

Import directly into a team where you have publishing permission:

```bash
denju import ./my-skill --to @acme
```

Or move an existing personal skill into the team without losing its history or subscribers:

```bash
denju transfer @alice/my-skill @acme
```

Each authorized team publisher has a private working copy. Team members use released team versions; one maintainer's unfinished draft is not a shared live document.

Publish a team-only release:

```bash
denju publish @acme/my-skill
```

That command does **not** make the skill public. It creates the next release for the team. Authorized team members can subscribe to it, and an assigned team pack can keep that private team skill installed and current across the team's devices automatically.

This makes Denju useful as private team distribution even when the organization never wants its skills to appear in the public registry.

Make the team-owned skill globally public only when you want to:

```bash
denju publish @acme/my-skill --public
```

Once a team-owned skill is public, later releases remain public until `denju unpublish` returns it to team-only visibility.
