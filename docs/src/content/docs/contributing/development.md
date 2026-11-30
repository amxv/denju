---
title: Development workflow
description: Build, test, run the local registry, and exercise Denju safely without touching real user Codex, Claude Code, Agent Skills, or Denju state.
order: 50
category: Contributing
summary: "cargo xtask is the repository authority; marked test homes are mandatory for process-level Denju fixtures."
---

Rust is the product implementation. The root JavaScript workspace exists only for the docs site and the thin npm native-binary installer.

## Canonical repository checks

```bash
cargo xtask check
```

This is the broad handoff/CI gate. It covers repository contracts, formatting, strict Clippy, workspace tests, npm checks, Astro diagnostics, and the production docs build.

Useful focused commands include:

```bash
cargo test -p denju-core
cargo clippy -p denju-local --all-targets -- -D warnings
cargo xtask contracts
cargo xtask fuzz
```

`Justfile` is only a discoverable alias layer. It should not become a second implementation of build, migration, release, or environment logic.

## Automated hosted-registry deployment

Tagged releases publish the multi-architecture self-host image, CLI binaries, and npm installer. The hosted registry has an independent deployment workflow.

From a clean checkout, run `python3 scripts/deploy_registry.py`, or pass a specific commit already on main. This command requires Python 3.11+, Boatparty, and a GitHub CLI account with repository and workflow access. Boat builds the Linux image and runs the PostgreSQL and Garage smoke test. GitHub Actions verifies the transferred archive checksum and image revision, publishes to GHCR with its repository package permission, dispatches deployment by digest, and removes the temporary draft asset.

The workflow pulls the exact image by digest, runs its migration command, stages a Vercel production deployment, checks its readiness, and promotes it. It verifies that the public hostname points to the promoted deployment. Keep migrations compatible with the currently serving binary throughout the transition.

For the upgrade from v0.3.8, for a rolling cutover, deploy the preparatory runtime with `python3 scripts/deploy_registry.py 227bd1f` against schema 17. That runtime accepts later migrations whose descriptions begin with `compatible `. It has been exercised against schema 18. Keep that image digest as the application rollback target when applying the snapshot-retention migration. The original v0.3.8 image requires exactly schema 17.

GitHub Actions needs the project-scoped registry `VERCEL_TOKEN`, `VERCEL_ORG_ID`, `VERCEL_PROJECT_ID`, and the migration-owner secret `DENJU_DATABASE_MIGRATION_URL`. Set the repository variable `VERCEL_REGISTRY_ORIGIN` to the public HTTPS origin. Only the migration process receives the owner connection. The docs deployment uses separate project credentials.

## Run the development registry

```bash
cargo xtask dev
```

This owns the pinned local PostgreSQL + Garage lifecycle, applies migrations, and runs the registry on the development loopback origin.

## Never test against real harness roots

Process-level CLI, daemon, and acceptance fixtures must use a marked isolated Denju test home. A temporary `HOME` by itself is **not sufficient** because the developer shell may already contain an absolute custom `CLAUDE_CONFIG_DIR` value, and real shared Agent Skills roots must never be touched by tests.

Create a disposable marked directory:

```bash
TEST_HOME="$(mktemp -d)"
touch "$TEST_HOME/.denju-test-home-v1"
```

Then run Denju with the absolute test home:

```bash
DENJU_TEST_HOME="$TEST_HOME" \
  cargo run -p denju -- setup --registry http://127.0.0.1:7788
```

In test-home mode Denju ignores inherited harness-root overrides, keeps simulated Codex/Claude state below the marked home, uses file-backed test credentials, and does not start the real per-user background service.

Tests must never use, scan as simulated state, write, migrate, link into, or clean a developer's real:

```text
~/.agents/
~/.codex/
~/.claude/
custom CODEX_HOME
custom CLAUDE_CONFIG_DIR
```

## Performance and stateless lifecycle harness

```bash
cargo xtask load
```

The load harness is an explicit integration/performance command rather than part of ordinary CI. It exercises local CLI latency, registry latency, fanout, long-disconnected reconcile, generation visibility across instances, process death, scale-to-zero, object-store recovery, and query plans.

## Documentation

```bash
cargo xtask docs        # Astro diagnostics + docs-specific tests; no production build
bun run docs:check      # same docs validation path
bun run docs:build      # production site build
bun run docs:dev        # local docs server
```

`cargo xtask docs` intentionally runs Astro diagnostics and docs-specific tests without building the production site. The comprehensive repository gate also runs the production build. The docs site remains under `docs/` and preserves both normal HTML pages and raw `.md` routes for agents and tools.
