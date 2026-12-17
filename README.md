<p align="center"><img src="assets/logo.png" alt="AIntegra Studio" width="480"></p>

# AIntegra Studio

Agentic integration platform (iPaaS). Every workflow task is an agent exchanging a canonical JSON envelope.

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
- `schemas/` generated JSON Schemas / agent catalog; `db/migrations/` Postgres schema (not wired yet — stores are in-memory)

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
executions (with tasks and logs) on boot. Secure variables are AES-256-GCM encrypted (`AINTEGRA_MASTER_KEY`, or a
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
- **OIDC / JWT login:** set `AINTEGRA_JWT_JWKS_URL` (RS256/ES256 keys from Keycloak, Auth0, Entra ID…) or `AINTEGRA_JWT_SECRET` (HS256), plus optional `AINTEGRA_JWT_ISSUER` and `AINTEGRA_JWT_AUDIENCE`. Bearer JWTs are verified locally. The role comes from the `aintegra_role`, `role` or `roles` claim (or Keycloak's `realm_access.roles`): `admin`, `editor` or `viewer` (default `viewer`). The audit log records `preferred_username`.
- **OpenTelemetry:** set `OTEL_EXPORTER_OTLP_ENDPOINT` (for example `http://localhost:4318`) and every finished execution is exported to `/v1/traces` as one trace, with a span per task. HTTP agents also forward a W3C `traceparent` header.

## Web UI

    cd web && npm install && npm run build      # then the API serves web/dist at http://127.0.0.1:8080/
    cd web && npm run dev                       # or Vite dev server with a proxy to the API on :8080

Pages: workflows list, designer (React Flow canvas, agent palette, config window, validate/publish/run),
executions (live task tree + streamed log, step replay), API catalog (OpenAPI upload, versions, mock data),
variables (secure values, audited reveal), deployments (version → environment, change summary, Camel bundle).

## Status

Phase 1 walking skeleton: engine, agents, API and tests are green; persistence (Postgres), catalog/OpenAPI import,
Camel deployment and the React frontend are next (see the plan).
