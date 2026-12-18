# AIntegra — Implementation Plan

Companion to [PRD.md](PRD.md). Requirement IDs (BE-x / FE-x / AC-x) refer to the PRD.

## 1. Approach

- **Vertical slices, walking skeleton first.** By end of Phase 1 a webhook → format → HTTP call → response flow runs end-to-end with live logs in a UI. Every later phase widens that slice.
- **Contract-first.** The Envelope JSON Schema, Agent trait, agent descriptor schema, event schema and REST OpenAPI are defined in Phase 0 and generate types for Rust and TypeScript (`schemars` → JSON Schema → `openapi-typescript`/`json-schema-to-typescript`).
- **Risk-first spikes** in Phase 0: (1) Rust⇄Camel gRPC bridge latency/ergonomics, (2) QuickJS sandbox limits, (3) React Flow with nested container nodes, (4) log pipeline throughput.
- **TDD for core crates**; each agent ships with the shared agent contract test-kit.
- Team assumption: 2 Rust backend, 1 JVM/Camel (part-time), 2 frontend, 1 DevOps/QA (part-time). Durations are ideal-week estimates for that team; scale accordingly.

## 2. Phases & Timeline (≈ 40 weeks to v1)

**Scope decisions (product owner):** air-gapped/on-prem is a launch requirement (local LLM, no external assets, offline bundle); scripting is JS + JSONata only; compliance certifications are post-v1; infra is single-node/small (Compose); Camel-only runner is a future scaling option.

| Phase | Name | Weeks | Output |
|---|---|---|---|
| 0 | Foundations & spikes | 1–3 | Repo, CI, contracts, spike reports, ADRs |
| 1 | Walking skeleton | 4–8 | Engine core, webhook trigger, HTTP/Format agents, execution log pipeline, minimal UI |
| 2 | Designer & data tooling | 9–14 | Full diagram editor, palette, config panel, expressions, scripts, mapping |
| 3 | Variables, versioning, flow control | 12–17 | Vars/secure, workflow versions/diff, loop/split/aggregate/try-catch, async/sync |
| 4 | API catalog & mocks | 16–21 | OpenAPI upload, versions/diff, catalog tasks, mocks, schema UI |
| 5 | Observability UX | 18–23 | Executions list/tree/detail, live streaming, playback, retention |
| 6 | Deployment & Camel | 22–29 | Deploy pipeline, Camel Runtime, route bundles, rollback, triggers lifecycle |
| 7 | Connector waves 1–3 | 26–38 | Connector agents (W1→W3) |
| 8 | Hardening & GA | 36–40 | Security, perf, HA, docs, beta/GA |

(Phases overlap; backend/frontend streams run in parallel.)

---

## Phase 0 — Foundations & Spikes (Weeks 1–3)

**Task 0 (FIRST TASK of the whole plan) — Full HTML UI mockup (Week 1, ~1 week)**
A static, clickable, fully offline mockup (`mockup/index.html` + `mockup/assets/`, plain HTML/CSS/JS, **no CDN or network dependency**, inline SVG icons, light/dark theme toggle, realistic fake data). It is throwaway-quality code but the approved design reference for the real React build. Screens and interactions:
1. **Shell:** top bar (project/env switcher, theme, user), left nav (Workflows, Executions, API Catalog, Variables, Connections, Deployments, Admin), command palette (Ctrl+K).
2. **Diagram editor:** canvas with draggable nodes/edges (simple JS), pan/zoom, minimap, container nodes (Loop, Try/Catch/Finally, Parallel, Split/Aggregate), sync/async/mock/error badges, palette sidebar (Triggers, Connectors, API calls, Data, Flow control, Split & Aggregate, Async/Sync, AI & Agents, Mock) with search and drag-drop, undo/redo bar, validation panel, code (YAML/JSON) view toggle.
3. **Task config window** (floating, draggable, resizable, maximizable; opens on double-click): tabs Config · Request · Response · Mapping · Script · Mock · Error handling · Last-run logs; `${` autocomplete popup (properties, variables, task outputs, secrets masked); literal/ref/script field mode toggle with resolved-value preview; schema definition window (manual field-tree, JSON Schema editor, upload, pick from catalog, live sample + schema preview); two-pane request → properties → response mapper with linking lines.
4. **Script editor window** (floating, resizable; opened from the Script tab) plus inline mini-editor (ƒ toggle on fields) (Monaco-style look), language selector JS/JSONata, test pane with input/output/console.
5. **Mock UI:** mock modes, scenario list, generated-data preview, "test run with mocks" with mocked-task tags.
6. **API catalog:** list, upload dialog with parse report, operation explorer, schema viewer, version list + diff with breaking-change highlighting, usage.
7. **Variables & properties:** global/environment/workflow tabs, secure masked values with reveal (audit notice), usage counts.
8. **Connections** list/test.
9. **Versions & deployments:** history, graph/JSON diff, publish dialog, environment matrix, pre-flight report, rollback.
10. **Executions (core):** live list with status chips and filters → task tree (loops/iterations/try-catch, statuses) → task detail (Input / Output / Logs live-tail / Error cause chain / Timeline); diagram-overlay view; step playback scrubber/Gantt; follow-live toggle.
**Done when:** product owner walks through all screens against PRD §7 requirement IDs, a traceability table (screen → FE-x) is attached, and feedback is folded in. Output becomes the design reference for Phase 1+ frontend work.

**Tasks**
1. Monorepo: Cargo workspace (layout in PRD §16), `web/`, `camel-runtime/`, `deploy/`. `rust-toolchain.toml`, `rustfmt`, `clippy -D warnings`, `cargo-deny`, `cargo-nextest`.
2. CI (GitHub Actions): lint, test, build, container images, SBOM; Postgres service container.
3. Dev environment: `docker compose` (Postgres+pgvector, MinIO, Keycloak, Camel Runtime stub, Ollama for local LLM). Single-node sizing target: 4 vCPU / 8 GB. **Air-gapped rule from day one:** no CDN/runtime internet fetches (frontend bundles fonts/icons/Monaco locally), offline image bundle (`docker save`) and offline Cargo/npm/Maven vendoring in CI to prove a build-and-run with network disabled.
4. **Contracts (crate `aintegra-core`)**: Envelope, ErrorShape, ids (ULID), Event schema, Agent descriptor schema; publish JSON Schemas under `/v1/schemas/*`.
5. **Spike A – Camel bridge:** minimal Camel Runtime exposing `Invoke(uri, envelope)` over gRPC (`tonic` ↔ `grpc-java`); measure p50/p95 latency, streaming consumer → Rust. *Exit criterion: p95 overhead ≤ 10 ms; decision memo on Quarkus vs Main.*
6. **Spike B – Script sandbox:** `rquickjs` with memory/CPU/time limits, host functions, JSONata evaluation; adversarial tests (infinite loop, memory bomb, prototype pollution).
7. **Spike C – Diagram:** React Flow with nested loop/try containers, 500-node performance, undo/redo model.
8. **Spike D – Log pipeline:** 20k events/s into the embedded bus → PG batch writer + SSE fan-out to 200 clients; verify no-gap/no-dup resume.
9. ADRs: bus (embedded Rust bus + Postgres, `Bus` trait), script languages, DB schema strategy, tenant model, auth.

**Exit criteria:** all spikes have go/no-go memos; CI green; schemas published; ADRs approved.

---

## Phase 1 — Walking Skeleton (Weeks 4–8)

**Backend**
1. `aintegra-agent-sdk`: `Agent` trait (`describe/validate/execute/mock/start/stop`), registry, descriptor → JSON-Schema form model, contract test-kit. (BE-1)
2. `aintegra-engine` v0: graph model, sequential + conditional edges, per-task timeout/retry, execution + task_run persistence (sqlx migrations v1), `Bus` trait with embedded implementation (tokio channels + Postgres `SKIP LOCKED` work table, visibility timeout, retry/dead-letter). (BE-2, BE-5 partial)
3. Expression engine v0 in `aintegra-core`: parse/resolve `${…}` with coalesce, type preservation, `$${` escape (BE-23). Property-based tests (`proptest`).
4. Agents: `trigger.webhook`, `trigger.manual`, `http.request`, `format.{xml,csv,yaml,form,text}`, `data.set_property`, `flow.respond`. (BE-10, BE-30)
5. Log pipeline v1: event model, ring buffer → embedded bus → PG batch writer (events carry per-execution monotonic `seq`); SSE hub with cursor replay; secret masking hook. (BE-40…45)
6. `aintegra-api`: auth stub (dev token), workflows CRUD (draft only), execution list/get/stream endpoints, agent descriptors endpoint. OpenAPI via `utoipa`.
7. `aintegra-ingress`: webhook listener.

**Frontend**
1. App shell, routing, theme (light/dark), API client generated from OpenAPI, auth stub.
2. Minimal designer: canvas, palette (static list), node config via generated forms, save draft.
3. Minimal execution viewer: list + live log tail via SSE.

**Exit criteria / demo:** POST XML to webhook → Format → HTTP call → respond; execution visible live in UI with per-task events; crash-restart resumes execution (smoke).

---

## Phase 2 — Designer & Data Tooling (Weeks 9–14)

**Frontend**
1. Diagram editor completion (FE-1…FE-5): copy/paste, undo/redo, multi-select, minimap, auto-layout (ELK), comments, containers (loop, try/catch/finally, parallel), live validation, search. (FE-1…5)
2. Palette (FE-2) with all groups, drag-drop, search; agent icons; descriptor-driven.
3. Task panel tabs scaffold (FE-10); **expression-aware field component** (`<ExprField>`) with `${` autocomplete, chips for resolved refs, preview, mode toggle literal/ref/script (FE-11, FE-12). Used by *all* generated form fields.
4. Monaco script editor + inline mini-editor; typed IntelliSense from schemas; test pane (FE-20…22).
5. Schema definition UI (FE-13): field-tree builder, JSON Schema editor, infer-from-sample, upload (JSON Schema/OpenAPI fragment/XSD).
6. Request→Properties→Response mapper (FE-14): two-pane linking, per-link expression, array mapping, preview.

**Backend**
1. `aintegra-script`: JS + JSONata sandbox, host API (`envelope, props, vars, secrets, task(), log`), limits, error line mapping. (BE-20…22)
2. Script validate/run endpoints, reference extraction (static analysis) (BE-24).
3. `data.*` agents: Map, Transform, Script, Filter, Sort, Merge, Validate.
4. Design-time validation service (graph integrity, unresolved refs, schema compatibility).

**Exit criteria:** user builds a 6-task flow with mapping and scripts visually, runs it in "test run" (no mocks yet), sees results.

---

## Phase 3 — Variables, Versioning & Flow Control (Weeks 12–17)

**Backend**
1. `aintegra-vars`: scopes/precedence, typed values, secure flag with AES-256-GCM envelope encryption, `KeyProvider` trait (local key / Vault / KMS), masking registry used by log pipeline. (BE-60…62, BE-45)
2. Audit log + reveal permission (BE-92).
3. Workflow versioning: publish immutable version (content hash), history, graph-aware diff, restore-as-draft (BE-70, 71). Stable node IDs.
4. Engine v1: parallel fan-out/in, decision/switch, loop (for-each/while/until + guards), split/aggregate (count/time/condition completion), try/catch/finally, sub-workflow, delay, async call vs sync call, error-handler, retry/backoff/circuit-breaker, cancel/pause/resume (BE-2…4, 6, 7).
5. Durable recovery & idempotency keys (BE-5): lease-based work claiming, replay from last checkpoint; chaos test (kill -9 workers).

**Frontend**
1. Variables & properties manager (FE-41), inline "create variable" from autocomplete, masked display/reveal flow.
2. Version panel, diff view (graph + JSON), publish dialog (FE-60).
3. Containers & edge semantics for new control nodes; Split/Aggregate pair UX.

**Exit criteria:** acceptance #2, #8 pass; loop+try/catch workflow works; secure vars verified by automated leak scan.

---

## Phase 4 — API Catalog & Mocks (Weeks 16–21)

**Backend**
1. `aintegra-catalog`: OpenAPI 2/3.0/3.1 parser, `$ref` resolution, normalization, validation report; storage of source + normalized model; operations index. (BE-50, 51)
2. API versions, hash-based immutability, semantic diff + breaking-change rules (BE-52).
3. Connections + auth schemes (apiKey, bearer, basic, OAuth2 client-credentials / auth-code with refresh) (BE-53, BE-95).
4. `api.catalog_call` agent (pins api/version/op/connection); direct `http.request` retained.
5. Mock generator (examples-first, schema-driven fallback, seeded) + mock mode in engine; "mock disallowed in prod" check (BE-54).
6. Usage index ("where used") + upgrade-impact analysis (BE-52, BE-63).

**Frontend**
1. Catalog UI: list, upload (file/URL/paste), parse report, operation explorer, schema viewer, versions + diff (FE-40).
2. Catalog-aware task config (FE-15); connections manager (FE-42).
3. Mock tab, scenarios, test-run with mocks, mocked-tag display (FE-30, 31).
4. Upgrade-available assistant.

**Exit criteria:** acceptance #4, #5 pass.

---

## Phase 5 — Observability UX (Weeks 18–23)

**Backend**
1. Consolidated task-run tree API (with iteration children), filters, pagination, cursor streaming of status transitions (global stream). (BE-41, 42)
2. Retention tiers + blob offload + debug-capture flag; partition management job (BE-43).
3. Re-run / re-run-from-failure (BE-7); metrics and OTel traces (BE-46).

**Frontend**
1. Executions list (virtualized, live, filters, bulk) (FE-50).
2. Execution detail: tree view + diagram overlay + task detail tabs (input/output/logs/error/timeline) (FE-51, 52).
3. Step playback & Gantt timeline, follow-live (FE-53).
4. Deep links (FE-56); dashboards (FE-55); re-run UX (FE-54).

**Exit criteria:** acceptance #1; p95 stream latency ≤ 500 ms at 200 concurrent viewers; 1M-event execution history remains snappy (virtualization + paging).

---

## Phase 6 — Deployment & Camel (Weeks 22–29)

**Backend**
1. `aintegra-deploy` compiler: design → execution plan (Rust) + Camel route bundle (YAML DSL) for Camel-backed nodes; pins (versions, connections, var snapshot hash) (BE-73, 74).
2. **Camel Runtime** (JVM): gRPC service `Deploy/Undeploy/Invoke/Consume/Health`; isolated `CamelContext` per workflow-version; component allow-list; metrics; Envelope⇄Exchange mapping; error mapping to Envelope error shape. (BE-80…82)
3. Camel descriptor system: `agent.yaml` (config schema, URI template, option mapping) so connectors are added declaratively. (BE-81)
4. Deployment lifecycle: pre-flight, atomic activate, blue/green trigger switch, drain, rollback, audit. (BE-31, 73)
5. Trigger leases and ownership across nodes.
6. OIDC (Keycloak), RBAC enforcement, tenants & RLS, environments (BE-90, 91).

**Frontend**
1. Deployments UI, pre-flight report, environment matrix, rollback (FE-61).
2. Environments/properties per env; RBAC-aware UI; admin screens.

**Exit criteria:** acceptance #6; Kafka consume trigger (Camel-backed) and RabbitMQ publish work through the bridge; blue/green with no message loss in a soak test.

---

## Phase 7 — Connector Waves (Weeks 26–38)

Each connector uses the same definition of done: descriptor + config schema; `execute` & `mock`; Format Agent auto-adapter; connection type & "test connection"; contract tests with Testcontainers (or recorded fixtures for SaaS); docs page; palette entry + icon.

| Wave | Connectors | Weeks |
|---|---|---|
| **W1** | HTTP/REST/Webhook (done P1/P4), Kafka, RabbitMQ, PostgreSQL/JDBC, Redis, AI series (LLM, embeddings, AI Agent tool-calling), Format, Data, Flow | 26–31 |
| **W2** | PGVector, MongoDB, Elasticsearch, Neo4j, ActiveMQ/JMS, FTP/S/SFTP, GraphQL, gRPC, SOAP, AWS, Azure, Keycloak | 30–35 |
| **W3** | Google Cloud, LDAP, Reactive Streams, ServiceNow, Zendesk, Stripe, WhatsApp, X DM, SMPP, Asterisk | 34–38 |

AI Agent node (BE-8) lands with W1: bounded planner loop, tool allow-list from palette/catalog/sub-workflows, budgets, guardrails, tool-call tracing as child task runs, LLM record/replay for tests.

---

## Phase 8 — Hardening & GA (Weeks 36–40)

1. **Security:** threat model, pen test, secret-leak fuzzing across APIs/logs/exports, SSRF guards, dependency audit, sandbox fuzzing.
2. **Performance:** load tests (k6/custom) vs PRD §1.5 targets; profiling (`tokio-console`, flamegraphs); tune batching.
3. **HA/DR:** multi-node chaos tests, backup/restore, migration rehearsal.
4. **Docs:** user guide, agent author guide, API reference, runbooks.
5. **Packaging:** Helm chart, Compose all-in-one, upgrade path, license/SBOM.
6. Beta program → GA.

---

## 3. Testing Strategy

| Level | Tooling | Scope |
|---|---|---|
| Unit | `cargo nextest`, `proptest` | expression engine, diff, mapping, masking |
| Contract | agent test-kit | every agent: descriptor valid, envelope in/out, error shape, mock parity, secret masking |
| Integration | Testcontainers (PG, Kafka, Rabbit, Redis, Mongo, ES), WireMock | agents, engine, bridge |
| E2E | Playwright | designer flows, execution viewer, catalog upload, deploy |
| Performance | k6 + custom harness | throughput, stream latency |
| Chaos | kill/restart scripts | recovery, no-loss |
| Security | fuzz (`cargo-fuzz`), SAST, secret-leak scanner | sandbox, parsers, APIs |
| Visual | Storybook + Chromatic-style snapshots | design system |

Quality gates: clippy/rustfmt/eslint clean; coverage ≥ 80 % on `core/engine/script/vars/catalog`; no `unwrap()` outside tests (lint).

## 4. Milestones & Demos

| M | Week | Demo |
|---|---|---|
| M0 | 1 | Clickable full UI mockup approved |
| M1 | 3 | Spike results, architecture sign-off |
| M2 | 8 | Walking skeleton end-to-end with live logs |
| M3 | 14 | Visual design with mapping & scripts |
| M4 | 17 | Versioned workflows, secure variables, full flow control |
| M5 | 21 | API catalog, mocks, mock test-runs |
| M6 | 23 | Full execution observability & playback |
| M7 | 29 | Versioned deployment to Camel, rollback |
| M8 | 38 | All connector waves |
| M9 | 40 | GA candidate |

## 5. Dependencies & Risk Register

| Risk | Impact | Mitigation | Owner |
|---|---|---|---|
| Camel bridge latency/complexity | High | Spike A; keep hot connectors native Rust; batch/streaming RPC | Backend lead |
| React Flow nested containers/perf | Med | Spike C; virtualize; fallback to flat model + visual grouping | FE lead |
| Sandbox security | High | Limits, fuzzing, external review in Phase 8 | Backend |
| Home-grown bus (queue/retry/replay bugs) | High | `Bus` trait with a shared conformance test-suite (ordering, at-least-once, visibility timeout, crash recovery, no-gap/no-dup replay); chaos tests in Phase 3; NATS implementation as fallback if soak tests fail | Backend lead |
| Log volume | High | Tiered retention, partitioning, blob offload, bounded queues | Backend/DevOps |
| Connector breadth | Med | Descriptor-driven Camel connectors; contract test-kit; waves | All |
| Scope creep from "agentic" AI | Med | Opt-in node, budgets; deterministic path is default | Product |
| Single JVM runtime as SPOF | Med | Multiple runtime replicas; health-gated deployments | DevOps |

## 6. Definition of Done (per feature)
Code + tests + docs; schema/OpenAPI updated; accessibility checked (UI); telemetry added; secrets-masking verified; migration scripts reversible; feature flag if user-visible and partial; demo-able in staging.

## 7. Immediate Next Steps (first 10 working days)
1. **Build the full HTML mockup (Phase 0, Task 0)** and review it with the product owner. Scripting (JS/JSONata), air-gapped, single-node and no-compliance-in-v1 are already confirmed; AC-2 (Camel sidecar) and AC-5 (embedded bus) are confirmed.
2. Create repository, CI, and Compose environment.
3. Write Envelope/Agent/Event JSON Schemas and generate Rust + TS types.
4. Run Spikes A–D; record go/no-go.
5. Draft DB migration v1 (tenant, project, workflow, workflow_version, execution, task_run, task_event).
6. Sketch designer UX (palette, task panel, execution viewer) for design review.

---

## Progress log

| Area | State |
|---|---|
| Task 0 — HTML mockup | Done (`mockup/`) |
| Phase 0 — contracts | Envelope, error shape, events, expression grammar, agent SDK, JSON Schemas (`schemas/`) |
| Phase 1 — walking skeleton | Done: engine (decision/loop/try/parallel, retry, timeout, mocks, cancel, ordered events), agents (format, data, http, flow, ai, JSONata transform, PostgreSQL), REST + SSE API, webhook ingress, scheduler, 1.4k exec/s in-memory |
| Persistence | PostgreSQL write-behind + startup restore, AES-256-GCM secure variables |
| API catalog | OpenAPI import, versions, breaking-change diff, mock data, `api.catalog` agent |
| Deployment | Immutable versions, per-env deployments, Camel YAML route bundle export (runtime not built) |
| Web UI | Workflows, designer, executions (live + replay), catalog, variables, deployments |
| AI | `ai.llm`, `ai.embed`, `ai.agent` (tool-calling loop over other agents, step limit, masked) |
| Connectors (real, tested) | HTTP, webhook.out, GraphQL, SOAP, PostgreSQL, PGVector, Redis, RabbitMQ publish/get |
| Editor | Monaco bundled locally (offline) in a code window for script/condition/query |
| Auth, observability, RAG, REST presets | JWT/OIDC bearer login with role claims, OTLP trace export, Kafka produce/consume/trigger (native protocol), MongoDB, MySQL/MariaDB, gRPC (reflection or descriptor set, unary, TLS), LDAP, SFTP (all tested against real servers), Camel JVM runtime with HTTP agent bridge (verified end to end), `traceparent` propagation, `ai.rag`, Ctrl+K palette, Elasticsearch/Stripe/Zendesk/ServiceNow/WhatsApp/Kafka REST proxy/Keycloak/Neo4j HTTP/GCP/Azure presets, AWS S3/SQS/SNS with SigV4 (verified against the AWS doc vector) | Done |
| Connectors on real servers | Kafka (produce/consume/trigger), MongoDB, MySQL/MariaDB, gRPC (reflection or descriptor set, unary, TLS), LDAP, SFTP, JMS over STOMP, SMPP (stub SMSC only), SSE streams, SMTP email, file-watcher and DB-poll triggers; JWKS RS256 login test | Done |
| Review pass (Dec 2026) | Sub-workflow call (sync/async, depth limit), split/aggregate, while/until loops, circuit breaker, jitter backoff; undeploy, rollback, restore version as draft; deploy validation and no mocks in prod; XML/CSV/YAML/form webhooks become JSON; script test endpoint; execution search and paging; variable precedence fix (env over global, local over both); live validation with unresolved-reference warnings; designer double-click windows, maximize, Esc, Delete, undo/redo, copy/paste, palette search, versions and JSON views | Done |
| Gap closure (Dec 2026) | Connections manager (BE-95: encrypted secrets, test, picker, in-use guard, GitOps), crash-recovery resume from checkpoints (AC8) and run-again-from-failed-task, WebSocket stream, ETag / If-Match and Idempotency-Key, visual request/response mapper with live preview (FE-14), `${` completion in fields and Monaco (FE-11), Camel decisions, for-each/split aggregation and while/until loops evaluated through the bridge (verified end to end); validation counts settings a connection provides; local deployment runbook (`docs/RUNBOOK.md`) | Done |
| User manual (Dec 2026) | `docs/USER_MANUAL.md` with 29 screenshots and a generated agent reference. Fixed while writing it: database / Kafka / RabbitMQ triggers now use the connection they name and resolve `${…}` per environment; arrows can be deleted with the Delete key. |
