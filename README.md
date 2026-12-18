<p align="center"><img src="assets/logo.png" alt="AIntegra Studio" width="480"></p>

# AIntegra Studio

Agentic integration platform (iPaaS). Every workflow task is an agent exchanging a canonical JSON envelope.

- `docs/RUNBOOK.md` — step-by-step local deployment (build, configure, run, verify, back up, troubleshoot)
- `docs/USER_MANUAL.md` — user manual for the web UI, with screenshots (designing, testing, deploying and monitoring workflows; agent reference)
- `docs/PRD.md`, `docs/IMPLEMENTATION_PLAN.md` — product and plan
- `mockup/index.html` — offline clickable UI mockup (open directly in a browser)
- `crates/` — Rust workspace
  - `aintegra-core` envelope, errors, events, masking, `${}` expressions
  - `aintegra-agent-sdk` agent trait + registry
  - `aintegra-script` QuickJS sandbox
  - `aintegra-agents` format / data / http / flow / ai agents (more connectors declared, not yet implemented)
  - `aintegra-engine` graph executor: decision, loop, try/catch/finally, parallel, retry, timeout, mocks, cancel, ordered events
  - `aintegra-catalog` OpenAPI import, version diff (breaking changes), mock data, `api.catalog` agent
  - `aintegra-camel` Camel YAML-DSL route bundle export (control flow → EIPs, agents → `aintegra:` component)
  - `aintegra-api` axum REST + SSE + webhook ingress
- `schemas/` generated JSON Schemas / agent catalog; `db/migrations/` PostgreSQL schema (applied on start when `DATABASE_URL` is set)

## Run

    cargo test --workspace
    AINTEGRA_ADDR=127.0.0.1:8080 cargo run -p aintegra-api

Quick try:

    curl -XPOST localhost:8080/v1/workflows -H 'content-type: application/json' -d '{"name":"hello","nodes":[
      {"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"hi":"${body.name}"}}}],"edges":[["t","m"]]}'
    curl -XPOST localhost:8080/v1/workflows/<id>/run -H 'content-type: application/json' -d '{"body":{"name":"Ana"}}'
    curl -N localhost:8080/v1/executions/<exec_id>/stream

## Persistence

Without `DATABASE_URL` everything is in memory. With it, the API applies `db/migrations` on start, writes every change
through an ordered background writer, and restores workflows, versions, variables, deployments, catalogs and recent
executions (with tasks and logs) on boot, and continues executions a crash interrupted (see Crash recovery below). Secure variables are AES-256-GCM encrypted (`AINTEGRA_MASTER_KEY`, or a
generated `.aintegra-master.key` — back it up).

    docker compose up -d postgres        # or: podman run -p 5432:5432 -e POSTGRES_USER=aintegra -e POSTGRES_PASSWORD=aintegra -e POSTGRES_DB=aintegra pgvector/pgvector:pg17
    DATABASE_URL=postgres://aintegra:aintegra@localhost:5432/aintegra cargo run -p aintegra-api
    AINTEGRA_TEST_DATABASE_URL=postgres://aintegra:aintegra@localhost:5432/aintegra cargo test -p aintegra-api --test pg

## Security

`AINTEGRA_TOKENS="alice:admin:tok1,bob:editor:tok2,carol:viewer:tok3"` adds role-based tokens (viewer = read-only, editor = change and run,
admin = also reveal secrets, deploy, audit log). `/metrics` exposes Prometheus counters. Audit entries record the token name. Webhook triggers accept a `secret`
(literal or `${secret.name}`): callers send `X-Webhook-Secret` or an HMAC-SHA256 body signature in `X-Hub-Signature-256`.

Retention: finished executions older than `AINTEGRA_RETENTION_DAYS` (default 30, `0` = keep) are purged hourly, in memory and in PostgreSQL.
On SIGTERM/Ctrl-C the server drains the database writer before exiting.

Set `AINTEGRA_API_TOKEN` (admin) to require `Authorization: Bearer <token>` on `/v1/*` (the UI asks for it once). Webhook ingress
(`/hooks/*`) and `/healthz` stay open; webhooks are expected to carry their own authentication.
- **OIDC / JWT login:** set `AINTEGRA_JWT_JWKS_URL` (RS256/ES256 keys from Keycloak, Auth0, Entra ID…) or `AINTEGRA_JWT_SECRET` (HS256), plus optional `AINTEGRA_JWT_ISSUER` and `AINTEGRA_JWT_AUDIENCE`. Bearer JWTs are verified locally. The role comes from the `aintegra_role`, `role` or `roles` claim (or Keycloak's `realm_access.roles`): `admin`, `editor` or `viewer` (default `viewer`). The audit log records `preferred_username`. A webhook trigger with `auth: "jwt"` requires such a token too, and exposes the caller as the `x-aintegra-user` header (`${header.x-aintegra-user}`).
- **OpenTelemetry:** set `OTEL_EXPORTER_OTLP_ENDPOINT` (for example `http://localhost:4318`) and every finished execution is exported to `/v1/traces` as one trace, with a span per task. HTTP agents also forward a W3C `traceparent` header.

## Docker

`docker build -t aintegra-studio .` builds one image with the API and the web UI (`/healthz` is the container health check). With compose: `AINTEGRA_MASTER_KEY=$(openssl rand -base64 32) docker compose --profile app up --build` starts Postgres and the app on port 8080. Keep the master key: secure variables cannot be decrypted without it. Without `AINTEGRA_MASTER_KEY` the container generates one into the `appkey` volume (`/var/lib/aintegra`). Step-by-step local deployment, backups and troubleshooting: [docs/RUNBOOK.md](docs/RUNBOOK.md).

## Camel runtime

`camel-runtime/` is a small Apache Camel 4 (JVM) runtime for deployments. Build it with `mvn -f camel-runtime/pom.xml package`, then run `java -jar camel-runtime/target/aintegra-camel-runtime-0.1.0.jar <bundle dir>`, where the directory holds a deployment bundle (`GET /v1/deployments/{id}/bundle`: the YAML routes plus `manifest.json`). Webhook triggers become Camel `platform-http` endpoints (port `PORT`, default 8081), control flow becomes Camel EIPs (choice, split, doTry, multicast), and every `aintegra:<agent>` step calls back to the server (`AINTEGRA_URL`, `AINTEGRA_API_TOKEN`) through `POST /v1/agents/{type}/execute`. That bridge resolves `${secret.x}` references on the server, so secrets never reach the Camel process. Task retries (with exponential backoff on transient errors) are applied; per-task timeouts and `mapToProperties` (`$.body.path` form) are applied too. `scripts/camel-prepare-bundle.sh` creates a sample bundle.
- **Load limit:** set `AINTEGRA_MAX_RUNNING=n` and webhook calls get `429` with `Retry-After: 1` while `n` executions are in flight. `/metrics` exposes `aintegra_running_executions`.
- **Variables:** global, per-environment (`env:prod` overrides the global of the same name for deployments in prod) and workflow-local. Export and import them as JSON from the Variables page. Secure values are never exported; enter them again after import.
- **Failure alerts:** set `AINTEGRA_ALERT_WEBHOOK`, or a workflow property `alert_webhook`, and every failed execution is POSTed there as JSON with a `text` field (Slack and Teams incoming webhooks accept it).
- **Plugin agents:** drop a JSON file per REST connector into `AINTEGRA_PLUGIN_DIR` (`{"id","label","description","base_url","auth":"bearer|basic|api_key|none","operations":[{"name","method","path","body":"json|form|raw|none"}]}`) and it appears in the palette at the next start, with no code or rebuild. Path placeholders like `{team}` come from `params`; the rest of `params` becomes the query string. Rejected files are logged with the reason.

## Web UI

    cd web && npm install && npm run build      # then the API serves web/dist at http://127.0.0.1:8080/
    cd web && npm run dev                       # or Vite dev server with a proxy to the API on :8080

Pages: workflows list, designer (React Flow canvas, agent palette, config window, validate/publish/run),
executions (live task tree + streamed log, step replay), API catalog (OpenAPI upload, versions, mock data),
variables (secure values, audited reveal), connections (shared endpoints and credentials, test button), deployments (version → environment, change summary, Camel bundle).

Designer: a single click selects a task and a double click opens its settings window (drag, resize, maximize, Esc closes).
Delete removes the selected task, Ctrl+Z / Ctrl+Y undo and redo, Ctrl+C / Ctrl+V copy a task, Ctrl+S saves (also while typing in a field). The palette has a search box.
The design is validated as you edit: tasks with problems get a badge, and `${var.x}`, `${global.x}`, `${secret.x}` or `${task.x}` references
that match nothing are flagged. The Versions window compares any published version with the draft and restores it as the draft, and the JSON
button edits the whole design as text. Script and JSONata editors have a test pane that runs the code against a sample body
(`POST /v1/scripts/test`). Deployments can be undeployed or rolled back to the version that ran before; executions can be searched and paged,
and show the cause chain of an error with links between a parent execution and the sub-workflow it called.

- Failure alerts can also be emailed: set `AINTEGRA_ALERT_SMTP` (`host[:port]`) and `AINTEGRA_ALERT_EMAIL_TO` (optional `AINTEGRA_ALERT_EMAIL_FROM`, `AINTEGRA_ALERT_SMTP_USER`, `AINTEGRA_ALERT_SMTP_PASSWORD`).
- `DELETE /v1/executions/{id}` (admin) erases a finished execution, its tasks and events (right to erasure); audited.

## Status

Working today: the engine (control flow, retries, timeouts, mocks, schema checks), 60+ agent types, Postgres persistence, the
API catalog, versioned publish and deploy, the Camel JVM runtime with an agent bridge, bearer, role and OIDC authentication, OTLP
traces, the web designer with live executions and replay, and a Docker image. Connectors that talk to real servers are tested against
real servers (Postgres, MySQL, MongoDB, Redis, RabbitMQ, Kafka, ActiveMQ, LDAP, SFTP, FTP); SMPP uses a stub SMSC.

`db.jdbc` takes a JDBC URL. The server runs PostgreSQL, MySQL/MariaDB and SQLite itself. Other engines (Oracle and SQL Server drivers are bundled) run in the Camel runtime: it asks the server to resolve the task settings (so `${secret.x}` works), then executes the statement with JDBC. Put further driver jars (DB2, Informix, …) in a directory and set `AINTEGRA_JDBC_DRIVERS` on the runtime. Connections are pooled per URL and user (HikariCP, `AINTEGRA_JDBC_POOL_SIZE`, default 5; idle ones close after a minute), and bad credentials or an unreachable host fail on first use instead of after retries. Such engines cannot be run from the Studio's own run window, only from a deployed route.

Flow control also covers `flow.split` (split / aggregate, concurrent by default, `aggregate`: collect, merge, concat, count, first or last),
`while` / `until` conditions on loops (with `max_iterations`), `flow.subflow` (call another workflow by id or name, wait for its output or
fire and forget; depth is limited to 8), a per-task circuit breaker (`circuit: {threshold, cooldown_ms}`) and jittered retry backoff.
Deploying validates the version first and refuses mocks in `prod`. Webhooks convert XML, CSV, YAML and form bodies to JSON unless the trigger sets `parse: false`.

The Camel export covers the same control flow as the engine: decisions are evaluated by the server (`aintegra:flow.decision`), for-each and
split loops iterate over the resolved `items` with the same aggregation modes (`aintegraAgg_*` strategies), and `while` / `until` loops
become a Camel `loop` with `doWhile` whose condition is checked by the server each round. `scripts/camel-e2e.sh` runs the same workflow in
the engine and in Camel and compares the answers.

- **Connections:** the Connections page (`/v1/connections`) keeps named endpoints and credentials: a database URL, a broker list, an API
  base URL with its `Authorization` header, SMTP, LDAP, SFTP, LLM or AWS settings. A task sets `"connection": "<name>"` (the designer has a
  picker) and the connection fills every setting the task leaves empty; a relative task `url` is joined to the connection's `base_url`.
  Secret settings are encrypted at rest, masked in every response and reach the task as `${secret.conn_<name>_<key>}`, resolved only when
  it runs. "Test" runs `SELECT 1`, `PING` or an HTTP GET where the kind supports it, otherwise a TCP connect. A connection in use cannot be
  deleted or renamed. GitOps snapshots carry connections without their secret values.
- **Crash recovery:** the engine checkpoints each execution after the trigger and after every top-level task (encrypted, table
  `checkpoint`). When the server starts with `DATABASE_URL` and finds executions that were still running, it continues them from the
  last checkpoint (set `AINTEGRA_RESUME=false` to mark them failed with `INTERRUPTED` instead). A failed execution can also be run again
  from the failed task, keeping the earlier tasks' results: `POST /v1/executions/{id}/resume`, or "Run again from the failed task" in the UI.
- **Live streams:** besides SSE, `GET /v1/executions/ws` and `/v1/executions/{id}/ws` stream the same events over WebSocket
  (`?after=<seq>`, `task=<id>`, `level=<level>` filters).
- **Safe concurrent edits:** `GET /v1/workflows/{id}` returns an `ETag` (and `If-None-Match` gives `304`); `PUT` with `If-Match` answers
  `412 STALE_WRITE` when someone saved in between. The designer sends it and asks whether to overwrite or reload.
- **Idempotency:** `Idempotency-Key` on `POST /v1/workflows/{id}/run` and on webhook calls returns the first answer again for 24 hours
  (header `idempotent-replay: true`); a duplicate that arrives while the first is still running gets `409 IN_PROGRESS`.
- **Visual mapper:** "Map data…" in a task's settings window links fields of the last run's input (or an earlier task's output, or pasted
  JSON) to task settings or to the fields of a Map task's new body, and output fields to properties. Each link stays an editable expression
  with a default value or a number/text/boolean conversion, and the preview resolves it against the sample on the server
  (`GET /v1/workflows/{id}/samples`, `POST /v1/expressions/preview`; secrets come back masked).
- **`${` completion:** expression fields and the code editors suggest properties, variables (global, workflow, secret), task outputs and
  input fields as you type `${`; a missing variable or secret can be created from the list.

GitOps: `GET /v1/gitops/export` and `POST /v1/gitops/import` move workflow drafts and non-secure variables as one JSON snapshot; `scripts/gitops.sh export|import <dir>` keeps them as files in a git directory.

Multi-tenant storage: several instances can share one PostgreSQL database, each with its own `AINTEGRA_TENANT` (default `default`).
Row-level security (migration `0003_rls`) hides other tenants' rows and refuses writes into them, so connect with a role that is **not** a
superuser and does not own the tables with `BYPASSRLS` (superusers bypass RLS).

gRPC bridge: set `AINTEGRA_GRPC_ADDR` (e.g. `0.0.0.0:9090`) on the server and `AINTEGRA_GRPC_URL=host:9090` on the Camel runtime to use
`aintegra.Bridge/Execute` instead of HTTP for agent calls (same tokens, via `authorization` metadata).
TLS: set `AINTEGRA_GRPC_TLS_CERT` and `AINTEGRA_GRPC_TLS_KEY` (PEM files) on the server, plus `AINTEGRA_GRPC_TLS_CLIENT_CA` to require client certificates; the runtime then needs
`AINTEGRA_GRPC_TLS_CA` (PEM that signed the server certificate; or `AINTEGRA_GRPC_TLS=true` to use the system trust store) and, for mutual TLS, `AINTEGRA_GRPC_TLS_CERT` / `AINTEGRA_GRPC_TLS_KEY`.
Without those the bridge is plaintext and logs a warning.

Several tenants in one process: `AINTEGRA_TENANTS=acme,globex` adds tenants next to the default one. Each has its own engine, data, schedules and
credentials (`AINTEGRA_API_TOKEN_ACME`, `AINTEGRA_TOKENS_ACME`; a JWT works only where its `aintegra_tenant` claim matches, and only on the default tenant when the claim is absent). Pick a tenant
with `/t/acme/v1/…` (also for webhooks: `/t/acme/<hook path>`) or the `X-Aintegra-Tenant` header. A non-default tenant without credentials refuses every management call. Reads and writes always filter by tenant,
and row-level security backs that up for non-superuser roles. The web UI, metrics, gRPC bridge and OTLP export serve the default tenant only.

SQL Server and Oracle are tested against real servers (`AINTEGRA_TEST_MSSQL=host:port`, `AINTEGRA_TEST_ORACLE=host:port` when running `mvn test` in `camel-runtime`; CI runs the SQL Server one). See
[docs/IMPLEMENTATION_PLAN.md](docs/IMPLEMENTATION_PLAN.md) for the progress log.
