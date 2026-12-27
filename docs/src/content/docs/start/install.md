---
title: Install and set up
description: Install the native Denju client, initialize this machine, and verify that Codex and Claude Code can see managed skills.
order: 2
category: Start
summary: "Install the native CLI, run setup once, then search and subscribe anonymously."
---

Denju ships as a native CLI for Macs with Apple silicon, and for Linux and Windows on both amd64 and arm64. The npm package is a small installer/launcher for that native binary; it is not a JavaScript implementation of Denju.

## Install with npm

```bash
npm install -g --allow-scripts=denju-cli denju-cli
```

The package downloads the native release for your platform and verifies it against Denju's release manifest before making it available.

You can also use the standalone `denju.sh` or `denju.ps1` attached to each GitHub Release. All installation paths verify the same release artifacts and none falls back to compiling Denju from source.

## Set up this machine

```bash
denju setup
```

Setup is anonymous. It:

- creates Denju's local state under `~/.denju`;
- connects to the official registry at `https://registry.denju.ashray.xyz`;
- makes Denju-managed skills available to Codex and Claude Code;
- notices existing unmanaged skills without importing or modifying them;
- installs the per-user background service where the platform supports it;
- validates the result.

If Denju finds an existing skill you may want to manage, it prints an explicit `denju import <path>` suggestion. It does not silently take ownership of that directory.

## Use another registry

A Denju installation is bound to one registry. Choose a self-hosted registry during setup:

```bash
denju setup --registry https://denju.example.com
```

For a local development or same-host self-hosted registry, loopback HTTP is supported:

```bash
denju setup --registry http://127.0.0.1:7788
```

V1 does not switch or federate an existing installation between registries. Pick the registry you want this installation to belong to when you set it up.

## Set up a server without a desktop

On a Linux machine where nobody signs in at a screen, the system keyring can stay locked. Keep Denju's credentials in files that only your user can read:

```bash
denju setup --file-credentials
```

See [Troubleshooting](/docs/reference/troubleshooting) for moving a machine that is already set up.

## Check the installation

Run Denju with no command:

```bash
denju
```

Denju is state-aware and normally prints either a compact healthy state or one useful next action.

For explicit diagnostics:

```bash
denju status
denju doctor
```

`status` shows skills or packs that are waiting, blocked, or in conflict. `doctor` checks and repairs Denju itself: local state, the background service, Codex/Claude skill links, credentials, and registry connectivity.

## Keep Denju up to date

```bash
denju upgrade
```

To have the background service do this once a day, on macOS and Linux:

```bash
denju upgrade --auto on
```

Automatic upgrades are off until you turn them on. They use the same way of installing as your first install, only move to a later version, and go back to the previous version if the new one fails its health check. Nothing is upgraded while the background service is stopped.

Use `--auto status` to see the setting and the last check, and `--auto off` to stop. If you reinstall Denju another way, for example from npm instead of the install script, run `--auto on` again.

## Install your first skill

No account is required:

```bash
denju search "react performance"
denju show @owner/skill
denju subscribe @owner/skill
```

After subscription, the skill is managed under Denju's canonical tree and projected into the configured harness roots. You do not need to copy it into Codex or Claude Code yourself.

When the publisher creates a new release, the background service normally updates the subscribed skill automatically. You can ask Denju to check and apply all current changes at any time:

```bash
denju sync
```

Next: [Quickstart](/docs/start/quickstart) walks through the normal anonymous-to-publisher journey end to end.
