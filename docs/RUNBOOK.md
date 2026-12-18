# AIntegra Studio: local deployment runbook

This runbook takes you from a clean checkout to a running AIntegra Studio on one machine: the server with its web UI,
PostgreSQL for storage, and optionally the Apache Camel runtime that runs deployed workflows. Every step ends with a check, so you
know it worked before you go on.

Work through the steps in order the first time. Later you will mostly need [Daily operation](#10-daily-operation),
[Backup and restore](#11-backup-and-restore) and [Troubleshooting](#13-troubleshooting).

Once the server runs, the [user manual](USER_MANUAL.md) explains how to design, test, deploy and monitor workflows in the web UI.

## Contents

1. [What you will run](#1-what-you-will-run)
2. [Prerequisites](#2-prerequisites)
3. [Choose a path](#3-choose-a-path)
4. [Path A: containers (compose)](#4-path-a-containers-compose)
5. [Path B: from source](#5-path-b-from-source)
6. [Smoke test](#6-smoke-test)
7. [Secure the instance](#7-secure-the-instance)
8. [Run deployed workflows in the Camel runtime (optional)](#8-run-deployed-workflows-in-the-camel-runtime-optional)
9. [Run the server as a service (optional)](#9-run-the-server-as-a-service-optional)
10. [Daily operation](#10-daily-operation)
11. [Backup and restore](#11-backup-and-restore)
12. [Upgrade](#12-upgrade)
13. [Troubleshooting](#13-troubleshooting)
14. [Shut down and clean up](#14-shut-down-and-clean-up)
15. [Reference: configuration](#15-reference-configuration)

---

## 1. What you will run

```
 browser ──HTTP──▶ aintegra-api :8080 ──SQL──▶ PostgreSQL :5432
                   (REST API, web UI,          (workflows, versions, variables,
                    webhooks, engine)           connections, executions, checkpoints)
                        ▲
                        │ agent bridge (HTTP, or gRPC :9090)
                        │
 callers ──HTTP──▶ Camel runtime :8081  (optional: runs a deployed workflow as Camel routes)
```

| Component | What it does | Default port |
|---|---|---|
| `aintegra-api` | One binary: REST API, web UI (static files from `web/dist`), webhook ingress (`/hooks/…`), workflow engine, scheduler | 8080 |
| PostgreSQL 17 | Durable storage. Without it everything lives in memory and is lost on restart | 5432 |
| Camel runtime | Optional JVM process that runs one deployment bundle; every task calls back to the server through the agent bridge | 8081 |
| gRPC bridge | Optional alternative to the HTTP bridge | 9090 (off unless set) |

Secrets (secure variables, connection secrets, execution checkpoints) are encrypted with AES-256-GCM using a **master key**. Losing the
key makes those values unreadable, so step 5.3 and section 11 treat it as part of the backup.

## 2. Prerequisites

Install what your path needs. Versions are the ones the project is built and tested with.

| Tool | Version | Needed for | Check |
|---|---|---|---|
| podman 4+ or Docker 24+ (with compose) | any recent | PostgreSQL; Path A | `podman --version` or `docker compose version` |
| git | any | getting the code | `git --version` |
| curl, openssl | any | checks, key generation | `curl --version`, `openssl version` |
| Rust toolchain (`rustup`) | current stable (tested with 1.96) | Path B: building the server | `cargo --version` |
| C compiler, `pkg-config`, `cmake` | system packages | Path B: native dependencies (`build-essential pkg-config cmake` on Debian/Ubuntu) | `cc --version` |
| Node.js | 20 or newer (22 LTS recommended) | Path B: building the web UI | `node --version` |
| Java JDK | 21 | Camel runtime (section 8) | `java -version` |
| Maven | 3.9+ | Camel runtime (section 8) | `mvn -v` |
| python3 | 3.8+ | `scripts/fetch-bundle.sh` (section 8) | `python3 --version` |

Make sure these ports are free: **8080** (server), **5432** (PostgreSQL), and **8081** if you use the Camel runtime.

```bash
ss -ltn | grep -E ':(8080|8081|5432)\b' || echo "ports are free"
```

> **podman users:** wherever this runbook says `docker`, use `podman`; `podman compose` works with the same file.
> **Air-gapped machines:** build once on a connected machine (`cargo fetch`, `npm ci`, `mvn dependency:go-offline`), then copy the
> repository together with `~/.cargo/registry`, `web/node_modules` and `~/.m2`. The web UI bundles its editor locally and needs no CDN.

Get the code:

```bash
git clone https://github.com/Guaracy-Mendes/AIntegra-Studio.git aintegra
cd aintegra
```

All later commands run from this directory unless a step says otherwise.

## 3. Choose a path

| | Path A: containers | Path B: from source |
|---|---|---|
| Best for | trying it out, demos, a stable local instance | development, debugging, custom builds |
| You need | podman or Docker | Rust, Node, a C toolchain, podman or Docker for PostgreSQL |
| First start | about 10–15 minutes (image build) | about 5–10 minutes (first compile) |
| Updates | rebuild the image | `git pull` and rebuild |

Both paths store data in PostgreSQL and serve the UI at <http://127.0.0.1:8080/>. You can also try the server with no database at all:
skip PostgreSQL and leave `DATABASE_URL` unset in Path B. Data then lasts until the process stops.

## 4. Path A: containers (compose)

**4.1 Create a master key and keep it.** It encrypts every secret; without it they cannot be decrypted.

```bash
umask 077
openssl rand -base64 32 > aintegra-master.key
```

Store a copy of `aintegra-master.key` somewhere safe (a password manager or vault), separate from the database backups.

**4.2 Put the settings in `.env`.** Compose reads this file (next to `docker-compose.yml`) on every command, so later `up`, `restart` or
`logs` calls get the same key. The API token is optional but recommended: without it anyone who can reach port 8080 can use the API.

```bash
printf 'AINTEGRA_MASTER_KEY=%s\nAINTEGRA_API_TOKEN=%s\n' "$(cat aintegra-master.key)" "$(openssl rand -hex 24)" > .env
chmod 600 .env
TOKEN=$(grep ^AINTEGRA_API_TOKEN= .env | cut -d= -f2)    # used by the checks below
```

`.env`, `aintegra-master.key`, `aintegra.env`, `backups/` and `bundles/` are in `.gitignore`. If you leave `AINTEGRA_MASTER_KEY` out,
the app generates a key into the `appkey` volume on first start (the log warns `generated a new master key`); then that volume is what
you must back up.

**4.3 Build and start PostgreSQL and the app:**

```bash
docker compose --profile app up -d --build
```

The first build compiles the server and the web UI inside the image; expect 10–15 minutes. Compose starts PostgreSQL (`pgvector/pgvector:pg17`,
data in the `pgdata` volume), waits for it to be healthy, then starts the app on port 8080.

**4.4 Check it:**

```bash
docker compose ps                         # postgres "healthy", app "Up"/"healthy"
curl -fsS http://127.0.0.1:8080/healthz   # {"status":"ok","version":"0.1.0"}
docker compose logs app | grep -i -E 'migration|error'      # "applied migration …" on the first start
```

Open <http://127.0.0.1:8080/>. If you set a token, the UI asks for it once and keeps it in the browser.

Continue with [6. Smoke test](#6-smoke-test).

> The compose file publishes PostgreSQL on host port 5432 with the password `aintegra`. That is fine on a workstation; change
> `POSTGRES_PASSWORD` and `DATABASE_URL` in `docker-compose.yml`, or remove the `ports:` line of the `postgres` service, on anything shared.

## 5. Path B: from source

### 5.1 Start PostgreSQL

With compose (same file as Path A, only the database):

```bash
docker compose up -d postgres
docker compose ps postgres                # wait for "healthy"
```

Or with a single container:

```bash
podman run -d --name aintegra-pg -p 127.0.0.1:5432:5432 \
  -e POSTGRES_USER=aintegra -e POSTGRES_PASSWORD=aintegra -e POSTGRES_DB=aintegra \
  -v aintegra-pgdata:/var/lib/postgresql/data pgvector/pgvector:pg17
podman exec aintegra-pg pg_isready -U aintegra     # "accepting connections"
```

Using an existing PostgreSQL 14+ instead? Create a database and a role that owns it; the server creates its tables on start:

```sql
CREATE ROLE aintegra LOGIN PASSWORD 'change-me';
CREATE DATABASE aintegra OWNER aintegra;
```

### 5.2 Build the web UI

```bash
cd web
npm ci
npm run build          # writes web/dist
cd ..
ls web/dist/index.html # check
```

### 5.3 Build the server

```bash
cargo build --release -p aintegra-api
ls -lh target/release/aintegra-api   # check: the binary exists
```

The first build downloads crates and compiles everything (5–10 minutes). Later builds take seconds to a minute.

### 5.4 Write the configuration

Create a master key, and an environment file the server will read. Both are in `.gitignore`; keep them out of version control.

```bash
umask 077
openssl rand -base64 32 > aintegra-master.key
cat > aintegra.env <<EOF
# --- required ---
AINTEGRA_ADDR=127.0.0.1:8080
DATABASE_URL=postgres://aintegra:aintegra@127.0.0.1:5432/aintegra
AINTEGRA_MASTER_KEY=$(cat aintegra-master.key)
AINTEGRA_WEB_DIR=$PWD/web/dist
# --- recommended ---
AINTEGRA_API_TOKEN=$(openssl rand -hex 24)
RUST_LOG=info
# --- optional (see section 15) ---
# AINTEGRA_RETENTION_DAYS=30
# AINTEGRA_RESUME=true
# AINTEGRA_TOKENS=alice:admin:tok1,bob:editor:tok2,carol:viewer:tok3
# AINTEGRA_GRPC_ADDR=127.0.0.1:9090
EOF
grep -c = aintegra.env   # check: the file has its settings
```

Notes:

- `AINTEGRA_ADDR=127.0.0.1:8080` accepts connections from this machine only. Use `0.0.0.0:8080` to accept them from the network, and
  only together with an API token (section 7).
- Instead of `AINTEGRA_MASTER_KEY` you can point `AINTEGRA_KEY_FILE` at a file. With neither set, the server generates
  `.aintegra-master.key` in its working directory on first start; back that file up, or secrets are lost with it.
- `AINTEGRA_WEB_DIR` defaults to `web/dist` relative to the working directory, so it can be left out when you start from the repository root.

### 5.5 Start the server

```bash
set -a; . ./aintegra.env; set +a
./target/release/aintegra-api
```

Leave it running in this terminal (Ctrl-C stops it cleanly; see section 10), or run it as a service (section 9).

### 5.6 Check it

In another terminal:

```bash
curl -fsS http://127.0.0.1:8080/healthz                     # {"status":"ok","version":"0.1.0"}
TOKEN=$(grep ^AINTEGRA_API_TOKEN= aintegra.env | cut -d= -f2)
curl -s -o /dev/null -w '%{http_code}\n' -H "authorization: Bearer $TOKEN" http://127.0.0.1:8080/v1/agents   # 200
podman exec aintegra-pg psql -U aintegra -c '\dt' | head -20   # tables created by the migrations (compose: docker compose exec postgres psql -U aintegra -c '\dt')
```

Open <http://127.0.0.1:8080/> and paste the token when the UI asks for it.

## 6. Smoke test

These steps prove that storage, encryption, the engine and the UI work together. In the commands, `TOKEN` is your API token (leave the
header out if you did not set one).

```bash
B=http://127.0.0.1:8080
H=(-H 'content-type: application/json' -H "authorization: Bearer $TOKEN")
```

**6.1 Create a secure variable and a workflow, and run it:**

```bash
curl -fsS "${H[@]}" -XPOST $B/v1/variables -d '{"name":"greeting_key","secure":true,"value":"s3cret-value"}' >/dev/null
WF=$(curl -fsS "${H[@]}" -XPOST $B/v1/workflows -d '{"name":"Smoke test","mode":"sync","nodes":[
  {"id":"t","type":"trigger.manual"},
  {"id":"m","type":"data.map","config":{"mapping":{"hello":"${body.name}","key":"${secret.greeting_key}"}}}],
  "edges":[["t","m"]]}' | python3 -c 'import sys,json;print(json.load(sys.stdin)["summary"]["id"])')
curl -fsS "${H[@]}" -XPOST $B/v1/workflows/$WF/run -d '{"body":{"name":"Ana"}}'; echo
```

Expected: `"status":"succeeded"` and `"output":{"hello":"Ana","key":"••••••"}`. The secret was resolved for the task and masked in the output.

(No `python3`? Copy the `id` from the `summary` part of the answer by hand.)

**6.2 Check that data survives a restart.** Stop the server (Ctrl-C, or `docker compose restart app` on Path A), start it again, then:

```bash
curl -fsS "${H[@]}" $B/v1/workflows | grep -o '"name":"Smoke test"'
curl -fsS "${H[@]}" "$B/v1/executions?limit=1" | grep -o '"status":"succeeded"'
```

**6.3 Check the UI.** In the browser:

1. **Workflows** lists "Smoke test". Open it: the designer shows two tasks.
2. Double-click the Map task. In **Configuration**, type `${` and a list of references appears (body fields, properties, variables, task outputs).
3. Click **Map data…**: the left column shows the fields of the last run's input, and the preview under each target shows its value.
4. **Executions** shows the run; select it to see each task's input, output and log.
5. **Connections** → **New connection**, kind PostgreSQL, name `local-db`, url
   `postgres://aintegra:aintegra@127.0.0.1:5432/aintegra` (Path A: `@postgres:5432`, the address the app container sees), **Create
   connection**, then **Test**. Expected: "PostgreSQL answered".

**6.4 Clean up the test data** (optional): delete the workflow from the Workflows page and the variable from the Variables page.

## 7. Secure the instance

Do this before anyone but you can reach port 8080.

| What | How |
|---|---|
| Require a token on the API | `AINTEGRA_API_TOKEN=<long random>`: an admin token for `/v1/*`. `/healthz`, `/metrics`, the UI's static files and webhooks (`/hooks/…`) stay open; webhooks authenticate with their own `secret` or `auth: "jwt"` |
| Give people their own role | `AINTEGRA_TOKENS="alice:admin:<tok>,bob:editor:<tok>,carol:viewer:<tok>"`. Viewer reads; editor changes and runs; admin also deploys, reveals secrets and reads the audit log. The audit log records the token's name |
| Use your identity provider | `AINTEGRA_JWT_JWKS_URL` (Keycloak, Entra ID, Auth0…) or `AINTEGRA_JWT_SECRET` (HS256), with optional `AINTEGRA_JWT_ISSUER` / `AINTEGRA_JWT_AUDIENCE`. The role comes from the `aintegra_role`, `role` or `roles` claim |
| Listen on the network | `AINTEGRA_ADDR=0.0.0.0:8080`, preferably behind a reverse proxy that terminates TLS (the server speaks plain HTTP) |
| Protect the key and env files | `chmod 600 aintegra-master.key aintegra.env`; never commit them |
| Limit load | `AINTEGRA_MAX_RUNNING=<n>`: webhook calls get `429` while `n` executions are running |

Check that the token is enforced:

```bash
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8080/v1/workflows                                   # 401
curl -s -o /dev/null -w '%{http_code}\n' -H "authorization: Bearer $TOKEN" http://127.0.0.1:8080/v1/workflows # 200
```

## 8. Run deployed workflows in the Camel runtime (optional)

The server can run workflows itself, webhooks included. Use the Camel runtime when you want a deployment to run as Apache Camel
routes in its own JVM process. Each task still executes through the server (the agent bridge), so secrets never leave the server.

**8.1 Build the runtime:**

```bash
mvn -f camel-runtime/pom.xml -q package -DskipTests
ls -lh camel-runtime/target/aintegra-camel-runtime-0.1.0.jar     # check
```

(Drop `-DskipTests` to run its tests too. The SQL Server and Oracle tests run only when `AINTEGRA_TEST_MSSQL` / `AINTEGRA_TEST_ORACLE` point at real servers.)

**8.2 Create, publish and deploy a webhook workflow.** In the UI: build a workflow that starts with a **Webhook** trigger (path `/hello`,
method POST), then **Publish** it, then on **Deployments** deploy version 1 to an environment. Or with the API:

```bash
WF=$(curl -fsS "${H[@]}" -XPOST $B/v1/workflows -d '{"name":"Hello","nodes":[
  {"id":"t","type":"trigger.webhook","config":{"path":"/hello","method":"POST"}},
  {"id":"m","type":"data.map","config":{"mapping":{"msg":"hi ${body.name}"}}},
  {"id":"r","type":"flow.respond","config":{"status":200,"body":"${body}"}}],
  "edges":[["t","m"],["m","r"]]}' | python3 -c 'import sys,json;print(json.load(sys.stdin)["summary"]["id"])')
curl -fsS "${H[@]}" -XPOST $B/v1/workflows/$WF/publish -d '{}'; echo                     # {"version":1,...}
DEP=$(curl -fsS "${H[@]}" -XPOST $B/v1/workflows/$WF/deploy -d '{"version":1,"env":"dev"}' \
  | python3 -c 'import sys,json;d=json.load(sys.stdin);print(d.get("id") or d["deployment"]["id"])')
echo "$DEP"
```

The deployment is live on the server right away: `curl -XPOST $B/hooks/hello -H 'content-type: application/json' -d '{"name":"Ana"}'`.

**8.3 Fetch the bundle** (YAML routes and `manifest.json`):

```bash
AINTEGRA_URL=$B AINTEGRA_API_TOKEN=$TOKEN scripts/fetch-bundle.sh "$DEP" ./bundles/hello
```

**8.4 Start the runtime:**

```bash
AINTEGRA_URL=http://127.0.0.1:8080 AINTEGRA_API_TOKEN=$TOKEN PORT=8081 \
  java -jar camel-runtime/target/aintegra-camel-runtime-0.1.0.jar ./bundles/hello
```

**8.5 Check it** (in another terminal):

```bash
curl -fsS -XPOST http://127.0.0.1:8081/hello -H 'content-type: application/json' -d '{"name":"Ana"}'; echo   # {"msg":"hi Ana"}
```

Decisions, loops (for-each, split/aggregate, while/until), try/catch, parallel branches and sub-workflow calls all run in Camel.
The runtime's log shows each route starting; failures in a task come back with the same error codes as in the Studio.

**Optional: gRPC bridge with TLS.** On the server set `AINTEGRA_GRPC_ADDR=127.0.0.1:9090` and, for TLS, `AINTEGRA_GRPC_TLS_CERT` /
`AINTEGRA_GRPC_TLS_KEY` (PEM). Start the runtime with `AINTEGRA_GRPC_URL=127.0.0.1:9090` and `AINTEGRA_GRPC_TLS_CA=<CA PEM>`. Without TLS
the bridge is plaintext and the runtime logs a warning; keep it on 127.0.0.1 in that case.

**Optional: other databases.** The runtime bundles the Oracle and SQL Server JDBC drivers. Put further driver jars in a directory and set
`AINTEGRA_JDBC_DRIVERS=<dir>` (pool size: `AINTEGRA_JDBC_POOL_SIZE`, default 5).

## 9. Run the server as a service (optional)

A systemd user service keeps the server running across logouts and restarts it if it stops. Adjust the paths to your checkout.

```bash
mkdir -p ~/.config/systemd/user
cat > ~/.config/systemd/user/aintegra.service <<EOF
[Unit]
Description=AIntegra Studio
After=network-online.target

[Service]
WorkingDirectory=$PWD
EnvironmentFile=$PWD/aintegra.env
ExecStart=$PWD/target/release/aintegra-api
Restart=on-failure
RestartSec=3
# Ctrl-C equivalent: the server drains its database writer before it exits
KillSignal=SIGTERM
TimeoutStopSec=30

[Install]
WantedBy=default.target
EOF
systemctl --user daemon-reload
systemctl --user enable --now aintegra
systemctl --user status aintegra --no-pager | head -5     # "active (running)"
journalctl --user -u aintegra -f                          # follow the log
```

To keep it running when you are logged out: `loginctl enable-linger $USER`.

## 10. Daily operation

| Task | Command |
|---|---|
| Health | `curl -fsS http://127.0.0.1:8080/healthz` |
| Metrics (Prometheus) | `curl -s http://127.0.0.1:8080/metrics` |
| Logs | Path A: `docker compose logs -f app`; service: `journalctl --user -u aintegra -f`; more detail: `RUST_LOG=debug` |
| Stop cleanly | Ctrl-C, `systemctl --user stop aintegra` or `docker compose stop app`. The server finishes writing to the database first |
| Restart | `systemctl --user restart aintegra` or `docker compose restart app` |
| Follow an execution | UI **Executions**, or `curl -N -H "authorization: Bearer $TOKEN" $B/v1/executions/<id>/stream` (SSE; WebSocket at `/v1/executions/<id>/ws`) |
| Run a failed execution again from the failed task | UI: open the execution, **Run again from the failed task**; API: `POST /v1/executions/<id>/resume` |
| Export workflows, variables and connections as files | `AINTEGRA_API_TOKEN=$TOKEN scripts/gitops.sh export <dir>` (needs `jq`; secret values are never exported); `import <dir>` applies them |

**Executions interrupted by a crash or restart** continue on their own: when the server starts with PostgreSQL it resumes every execution
that was still running from its last checkpoint (the log shows the resumed ids). Set `AINTEGRA_RESUME=false` to mark them failed with
`INTERRUPTED` instead.

**Retention:** finished executions older than `AINTEGRA_RETENTION_DAYS` (default 30; `0` keeps everything) are purged every hour.

## 11. Backup and restore

A complete backup is **the database plus the master key**. Back them up separately: the key decrypts the secrets in the dump.

**Back up** (the server can keep running):

```bash
mkdir -p backups
# compose:
docker compose exec -T postgres pg_dump -U aintegra -Fc aintegra > backups/aintegra-$(date +%F).dump
# single container:
podman exec aintegra-pg pg_dump -U aintegra -Fc aintegra > backups/aintegra-$(date +%F).dump
ls -lh backups/        # check: the file is not empty
```

Keep `aintegra-master.key` (or the value of `AINTEGRA_MASTER_KEY`, or the generated key file: `.aintegra-master.key` in the server's
working directory, or on Path A without a key in `.env`, `docker compose cp app:/var/lib/aintegra/master.key ./aintegra-master.key`) in a
separate safe place.

**Restore** (stop the server first):

```bash
systemctl --user stop aintegra        # or: docker compose stop app
podman exec -i aintegra-pg dropdb -U aintegra --if-exists aintegra_restore
podman exec -i aintegra-pg createdb -U aintegra aintegra_restore
podman exec -i aintegra-pg pg_restore -U aintegra -d aintegra_restore < backups/aintegra-YYYY-MM-DD.dump
```

Point `DATABASE_URL` at `aintegra_restore` (or rename the databases), make sure the **same master key** is configured, and start the
server. Check: workflows are listed and **Variables → Reveal** on a secure value shows the original value.

## 12. Upgrade

1. Back up (section 11).
2. Get the new code: `git pull`.
3. Rebuild. Path A: `docker compose --profile app up -d --build`. Path B: `(cd web && npm ci && npm run build)` and
   `cargo build --release -p aintegra-api`, then restart the server. Rebuild the Camel runtime too if you use it.
4. Database migrations apply on start; the log shows `applied migration …` for each new one. Check `/healthz` and open a workflow.
5. Running Camel runtimes keep working against the new server; redeploy and refetch bundles to pick up changes to routes.

## 13. Troubleshooting

| Symptom | Likely cause | Fix |
|---|---|---|
| `Address already in use` on start | Something else listens on 8080 | `ss -ltnp \| grep :8080`; stop it or set `AINTEGRA_ADDR=127.0.0.1:8090` |
| Server exits with a database connection error | PostgreSQL not running, wrong host/port/password | `pg_isready` in the container; check `DATABASE_URL`; on Path A the host is `postgres`, from the host it is `127.0.0.1` |
| `permission denied` creating tables | The role does not own the database | `ALTER DATABASE aintegra OWNER TO aintegra;` or use the owner role |
| Log says `cannot decrypt a secure variable (wrong master key?)` (or a connection's secrets, or a checkpoint); secure values come back empty | The master key changed. Typically the server started without `AINTEGRA_MASTER_KEY` in another working directory and generated a new `.aintegra-master.key` (the log warns `generated a new master key`) | Configure the original key (`AINTEGRA_MASTER_KEY` or `AINTEGRA_KEY_FILE`). Without it, enter those secrets again |
| UI shows "Not Found" or a blank page | `web/dist` not built, or `AINTEGRA_WEB_DIR` points elsewhere | `cd web && npm run build`; set `AINTEGRA_WEB_DIR` to the absolute path of `web/dist` |
| UI keeps asking for a token, or API calls return `401` | Wrong or missing token | Clear the stored token (browser devtools → Local Storage → `aintegra_token`) and paste the right one |
| `403` on deploy or reveal | The token's role is not admin | Use an admin token (`AINTEGRA_API_TOKEN` or an `admin` entry in `AINTEGRA_TOKENS`) |
| Run fails with `VALIDATION_FAILED` | The design has errors | **Validate** in the designer lists them; tasks with problems have a red badge |
| `connection 'x' does not exist` | A task names a connection that was deleted or not created in this environment | Create it on the **Connections** page (GitOps imports bring connections without their secrets: enter those again) |
| Connection **Test** fails | Host or port wrong, or not reachable from the server | On Path A the app runs in a container: use service names or the host's address, not `127.0.0.1` |
| Save says someone else saved the workflow | Another tab or user saved in between | Choose OK to overwrite with your version, or Cancel to load theirs |
| Webhook returns `404` | No active deployment for that path | Deploy a published version (**Deployments**); the trigger path must match |
| Webhook returns `429` | `AINTEGRA_MAX_RUNNING` reached | Wait and retry (the response has `Retry-After`), or raise the limit |
| Camel runtime: `Connection refused` to the bridge | Wrong `AINTEGRA_URL`, or the server is not running | `curl $AINTEGRA_URL/healthz` from the runtime machine |
| Camel runtime: `401` from the bridge | Missing or wrong `AINTEGRA_API_TOKEN` on the runtime | Use a token with editor or admin role |
| First `cargo build` fails on a native crate | Missing C toolchain, `pkg-config` or `cmake` | Install them (section 2) and build again |
| Out of disk during builds | `target/` grows to several GB | `cargo clean` (the next build is slower) |

Collect diagnostics for a bug report: `RUST_LOG=debug` log lines around the failure, `/healthz` output, the execution id, and
**Executions → (execution) → Log**. Never include the master key, tokens or revealed secret values.

## 14. Shut down and clean up

```bash
# stop
systemctl --user stop aintegra             # if installed as a service
docker compose --profile app down          # Path A: containers stop, data volume kept
docker compose stop postgres               # Path B with compose
podman stop aintegra-pg                    # Path B single container

# remove everything, including ALL DATA (back up first)
docker compose --profile app down -v       # also deletes the pgdata and appkey volumes
podman rm aintegra-pg && podman volume rm aintegra-pgdata
systemctl --user disable aintegra && rm ~/.config/systemd/user/aintegra.service
```

## 15. Reference: configuration

### Server (`aintegra-api`)

| Variable | Default | Meaning |
|---|---|---|
| `AINTEGRA_ADDR` | `127.0.0.1:8080` | Listen address |
| `DATABASE_URL` | unset (in memory) | PostgreSQL URL; migrations apply on start |
| `AINTEGRA_MASTER_KEY` | unset | Master key for encrypting secrets (any long random string) |
| `AINTEGRA_KEY_FILE` | `.aintegra-master.key` | Key file used when `AINTEGRA_MASTER_KEY` is unset; created with mode 0600 if missing |
| `AINTEGRA_WEB_DIR` | `web/dist` | Directory of the built web UI |
| `AINTEGRA_API_TOKEN` | unset (open) | Admin bearer token for `/v1/*` |
| `AINTEGRA_TOKENS` | unset | `name:role:token,…` with role admin, editor or viewer |
| `AINTEGRA_JWT_JWKS_URL`, `AINTEGRA_JWT_SECRET`, `AINTEGRA_JWT_ISSUER`, `AINTEGRA_JWT_AUDIENCE` | unset | JWT / OIDC bearer login |
| `AINTEGRA_RESUME` | `true` | Continue executions interrupted by a restart from their checkpoint; `false` marks them failed |
| `AINTEGRA_RETENTION_DAYS` | `30` | Purge finished executions older than this (`0` keeps them) |
| `AINTEGRA_MAX_RUNNING` | unset | Webhook calls get `429` while this many executions are running |
| `AINTEGRA_TENANT` | `default` | Tenant of this instance when several share one database |
| `AINTEGRA_TENANTS` | unset | Extra tenants served by this process (`acme,globex`), with `AINTEGRA_API_TOKEN_<TENANT>` / `AINTEGRA_TOKENS_<TENANT>` |
| `AINTEGRA_GRPC_ADDR` | unset (off) | gRPC agent bridge address |
| `AINTEGRA_GRPC_TLS_CERT`, `AINTEGRA_GRPC_TLS_KEY`, `AINTEGRA_GRPC_TLS_CLIENT_CA` | unset | TLS (and client certificates) for the gRPC bridge |
| `AINTEGRA_PLUGIN_DIR` | unset | Directory of JSON REST connector definitions loaded at start |
| `AINTEGRA_ALERT_WEBHOOK` | unset | URL that receives failed executions as JSON |
| `AINTEGRA_ALERT_SMTP`, `AINTEGRA_ALERT_EMAIL_TO`, `AINTEGRA_ALERT_EMAIL_FROM`, `AINTEGRA_ALERT_SMTP_USER`, `AINTEGRA_ALERT_SMTP_PASSWORD` | unset | Email alerts for failed executions |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | unset | OTLP/HTTP endpoint for execution traces |
| `RUST_LOG` | `info` | Log level (`debug`, `aintegra_api=debug,info`, …) |

### Camel runtime

| Variable | Default | Meaning |
|---|---|---|
| `PORT` | `8081` | Port for the routes' HTTP endpoints (webhook triggers) |
| `AINTEGRA_URL` | `http://127.0.0.1:8080` | Server address for the HTTP agent bridge |
| `AINTEGRA_API_TOKEN` | unset | Token sent to the bridge |
| `AINTEGRA_GRPC_URL` | unset | Use the gRPC bridge at `host:port` instead of HTTP |
| `AINTEGRA_GRPC_TLS`, `AINTEGRA_GRPC_TLS_CA`, `AINTEGRA_GRPC_TLS_CERT`, `AINTEGRA_GRPC_TLS_KEY` | unset | TLS for the gRPC bridge (`AINTEGRA_GRPC_TLS=true` uses the system trust store) |
| `AINTEGRA_JDBC_DRIVERS` | unset | Directory of extra JDBC driver jars |
| `AINTEGRA_JDBC_POOL_SIZE` | `5` | Connections per JDBC pool |

### Ports

| Port | Service | Expose beyond localhost? |
|---|---|---|
| 8080 | Server: API, UI, webhooks | Only with a token, ideally behind a TLS proxy |
| 8081 | Camel runtime routes | If callers are elsewhere |
| 9090 | gRPC bridge (optional) | Only with TLS |
| 5432 | PostgreSQL | No |

### Developer test services

`scripts/test-all.sh` runs the whole test suite; connector tests that need a real server (Kafka, RabbitMQ, MongoDB, MySQL, Redis,
LDAP, SFTP/FTP/FTPS, ActiveMQ, SMTP, SQL Server, Oracle) run when their `AINTEGRA_TEST_*` variable points at one and are skipped
otherwise. See the variables at the top of the script for the expected addresses. `scripts/camel-e2e.sh` compares engine and Camel
results end to end (it needs `target/debug/aintegra-api` and the runtime jar).
