---
title: Self-host operations
description: Run migrations and upgrades safely, check health and object storage, recover durable work, and use the server-side operator quarantine surface.
order: 22
category: Self-host
summary: "Operate Denju as a stateless application process around durable PostgreSQL and S3 authority."
---

Denju is designed so the application process can be restarted, replaced, or scaled without becoming the durable source of truth. PostgreSQL, object storage, and current refs remain authoritative.

## Apply migrations explicitly

Before starting an upgraded runtime against an older schema:

```bash
DENJU_DATABASE_MIGRATION_URL='postgresql://...' denju-server migrate
```

The normal server validates the schema but does not silently acquire migration-owner authority at startup.

The reference Compose stack handles this with a one-shot `migrate` service before `server` becomes ready.

## Start the server

With the runtime environment configured:

```bash
denju-server serve
```

Running `denju-server` with no subcommand also starts the server.

## Health and metrics

Use three HTTP surfaces:

```text
/health/live     process is alive
/health/ready    registry dependencies and schema are ready
/health/metrics  bounded operational counters and gauges
```

Metrics cover request latency, server errors, database/object-store failures, transfer bytes, reconciliation work, and outbox lag. Request bodies, bearer tokens, presigned URLs, passwords, recovery secrets, and private skill content are not metric payloads.

## Verify object storage

After changing provider configuration or credentials:

```bash
denju-server check-object-store
```

The probe exercises the same generic storage adapter used by the product. The reference release smoke also verifies that a real client can use the configured client-facing signed download origin.

## Recover durable work

Schedule the protected recovery endpoint to drain pending pack releases and reclaim unused storage in bounded batches. The official deployment invokes it daily. Temporary uploads become eligible after seven days without a renewed upload or commit lease. New snapshot objects are eligible only after their grace period and a fresh check of workspace, release, and retained revision references. Historical snapshot keys keep their original retention behavior.

For pack release fanout specifically, operators can also run:

```bash
denju-server drain-packs --limit 256
```

## Bootstrap an operator

Operator authority is deliberately separate from normal client identity.

With the migration-owner database URL available only for this command:

```bash
DENJU_DATABASE_MIGRATION_URL='postgresql://...' \
  denju-server admin bootstrap --name primary
```

The operator token is shown once. Store it securely.

For normal operator actions, configure that bearer as `DENJU_OPERATOR_TOKEN` together with the restricted runtime database/object-store settings.

Review reports:

```bash
denju-server admin reports
```

Quarantine a whole resource:

```bash
denju-server admin quarantine @owner/skill --reason malicious
```

Quarantine one exact release:

```bash
denju-server admin quarantine @owner/skill --version 7 --reason malicious
```

Lift quarantine:

```bash
denju-server admin unquarantine @owner/skill
denju-server admin unquarantine @owner/skill --version 7
```

Revoke an operator credential with migration authority:

```bash
DENJU_DATABASE_MIGRATION_URL='postgresql://...' \
  denju-server admin revoke <operator-id>
```

## Use existing PostgreSQL and object storage

Self-hosting always runs the published Denju server image. If you already have PostgreSQL and S3-compatible storage, use that same image without the bundled Compose dependencies:

```text
ghcr.io/amxv/denju-server:vX.Y.Z
```

For production, prefer an exact release tag rather than `latest`. No source checkout is required. Pull the image, apply migrations with migration-owner authority, then start the ordinary runtime against your existing services without that privileged database credential:

```bash
IMAGE=ghcr.io/amxv/denju-server:vX.Y.Z
docker pull "$IMAGE"

docker run --rm \
  -e DENJU_DATABASE_MIGRATION_URL='postgresql://...' \
  "$IMAGE" migrate

docker run -d --name denju-server --restart unless-stopped \
  --env-file denju-server.env \
  -e PORT=80 \
  -p 127.0.0.1:7788:80 \
  "$IMAGE" serve
```

`denju-server.env` contains the restricted runtime settings described in [Configuration](/docs/self-host/configuration): public origin, app/worker/direct PostgreSQL URLs, S3 settings, recovery token, and any deployment limits. Do not put `DENJU_DATABASE_MIGRATION_URL` in the long-lived runtime environment.

On Kubernetes, Nomad, ECS, Fly.io, Vercel, or another container platform, use the same image and environment contract. The platform does not change Denju's registry semantics.

## Deploy on a container platform

### Host the registry on Boat

Use a dedicated production sandbox with a stable public port. Keep PostgreSQL and object storage outside the sandbox’s development lifecycle. On the sandbox, run the published image with the same restricted runtime settings as any other self-hosted installation. The migration owner belongs only in the one-shot migration process.

```sh
docker run -d --restart unless-stopped --name denju-registry \
  --env-file /etc/denju/runtime.env -e PORT=7788 -p 7788:7788 \
  ghcr.io/amxv/denju-server:vX.Y.Z serve
```

From the operator machine, expose the service with `boat host <sandbox-id> 7788 --public`. For an always-on service, create the dedicated sandbox with `--no-auto-stop`. Verify readiness after a resume. To use a custom hostname, configure a reverse proxy in front of the Boat HTTPS URL and set `DENJU_PUBLIC_URL` to the hostname clients use. [Boat hosting](https://docs.boat.dev/hosting.md)

### Operate the container

Denju does not require a provider-specific runtime implementation. The official service runs the published container on Vercel; the same image can run anywhere that can provide an HTTP container plus PostgreSQL and S3-compatible storage.

For a new deployment:

1. provision PostgreSQL and object storage;
2. create restricted runtime roles/credentials;
3. apply migrations with the migration-owner URL;
4. run `denju-server check-object-store` against the production storage config;
5. deploy the container with the runtime environment;
6. verify readiness and a real client setup/subscription flow;
7. configure a recovery invocation appropriate for the platform's process lifecycle.

Scale-to-zero and process recycling are expected conditions, not exceptional recovery modes.
