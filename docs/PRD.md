# AIntegra — Product Requirements Document (PRD)

| | |
|---|---|
| **Product** | AIntegra — web-based, agentic Integration Management System (iPaaS) |
| **Inspiration** | MuleSoft Anypoint, Celigo, Boomi, Workato, Jitterbit |
| **Doc status** | Draft v1.0 — for review |
| **Audience** | Product, architecture, backend (Rust), frontend, DevOps |
| **Companion doc** | [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) |

> **Decisions recorded as "Architect's call" (AC-n)** are choices made by the author where the brief left room. They are listed in §20 so they can be confirmed or reversed.

---

## 1. Vision & Purpose

AIntegra lets integration developers visually design, version, deploy and observe integration workflows that connect SaaS apps, databases, message brokers, protocols and AI services. Its distinguishing idea: **every workflow task is an autonomous agent, the workflow itself is an agentic graph, and every payload between agents is canonical JSON.** Format translation (XML, CSV, SOAP, EDI, binary, etc.) is itself the job of a dedicated agent at the edges, so the interior of the platform never deals with heterogeneous formats.

### 1.1 Problem
Incumbent iPaaS products are heavy, JVM-centric, proprietary, and treat AI as an add-on. Debugging is fragmented (logs per component), versioning of designs/schemas is weak, and secrets/variables handling is inconsistent across tools.

### 1.2 Goals
1. Visual, versioned workflow design with a rich diagram editor and a full script/mapping experience.
2. A uniform **agent contract**: one JSON envelope in, one JSON envelope out, for every task including triggers.
3. A broad, extensible catalog of connector agents (≈40 families at launch, see §8).
4. First-class observability: per-execution, per-task consolidated logs, streamed live to the UI and persisted for replay/debug.
5. API catalog with OpenAPI import, schema versioning, mock data and mapping.
6. Variables/properties (local, global, secure) usable *everywhere* data is entered.
7. Versioned, auditable deployment of workflows to the runtime (Rust engine + Apache Camel).

### 1.3 Non-goals (v1)
- Full B2B/EDI trading-partner management.
- Marketplace/billing for third-party connectors.
- Low-code *UI-building* (forms/portals).
- Mobile apps.
- Replacing Camel's component library by re-implementing it in Rust (we reuse it).

### 1.4 Anti-goals (a technically-working product that would still be a failure)
- Different JSON shapes per connector leaking into the designer (breaks the "uniform agent" idea).
- Secrets visible in logs, API responses, exports or version diffs.
- Un-reproducible executions (a run that cannot be tied to an exact workflow version + variable snapshot).
- A designer where fields accept only literals and not expressions.

### 1.5 Success metrics
| Metric | Target |
|---|---|
| Time for a new user to build, mock-test and deploy a 5-task workflow | ≤ 15 min |
| Log latency (task event → visible in UI) | p95 ≤ 500 ms |
| Engine overhead per task (excluding connector I/O) | p95 ≤ 5 ms |
| Sustained throughput per engine node (simple 5-task flows) | ≥ 2,000 executions/s |
| Execution reproducibility (version + variable snapshot recorded) | 100 % |
| Secret leakage incidents in logs/API | 0 |

---

## 2. Personas

| Persona | Needs |
|---|---|
| **Integration Developer** | Design flows, map data, script, test with mocks, version, deploy. |
| **Operations / Support** | See what ran, what failed, why; filter, drill down, re-run, alert. |
| **API/Platform Owner** | Maintain API catalog, schemas, versions; govern variables & secrets. |
| **Administrator / Security** | Tenants, RBAC, secrets backend, audit, environments. |

---

## 3. Scope Overview

```
┌────────────────────────────── Frontend (React SPA) ──────────────────────────────┐
│ Diagram editor · Palette · Task config · Schema/mapping · Script editor · Mocks  │
│ Catalog UI · Variables UI · Executions monitor (live) · Deployments · Admin      │
└───────────────▲──────────────────────────────────────────────┬───────────────────┘
        REST/JSON │                         SSE / WebSocket (logs)│
┌───────────────┴──────────────────────────────────────────────▼───────────────────┐
│                          Rust Control Plane (axum)                               │
│  Auth/RBAC · Workflow & Version API · Catalog API · Vars API · Deploy API ·      │
│  Execution API · Log Stream Hub                                                  │
└───────┬───────────────────────┬──────────────────────────────┬───────────────────┘
        │ Postgres              │ Embedded Bus (in-process)    │ gRPC
┌───────▼───────┐   ┌───────────▼──────────────┐   ┌───────────▼──────────────────┐
│ Metadata,     │   │ Rust Agent Runtime       │   │ Camel Runtime (JVM sidecar)  │
│ versions,     │   │ Orchestrator · Agent SDK │◄─►│ Connector components,        │
│ exec logs     │   │ Script sandbox · Format  │   │ route deployments (versioned)│
│ (partitioned) │   │ agent · Triggers         │   │                              │
└───────────────┘   └──────────────────────────┘   └──────────────────────────────┘
```

---

## 4. Core Concepts

| Concept | Definition |
|---|---|
| **Agent** | A unit with: `type`, config schema, input/output schema, lifecycle, and the `Envelope → Envelope` contract. Every workflow node is an agent instance (**task agent**). |
| **Trigger agent** | An agent with no inbound edge that *produces* the initial envelope (webhook, schedule, queue consumer, file watcher, manual, event). |
| **Workflow (agentic)** | A directed graph of agents plus control agents (decision, loop, split…). The orchestrator walks the graph; edges carry envelopes. |
| **Envelope** | The canonical JSON message between agents (§5). |
| **Format Agent** | Dedicated agent translating any payload format ⇄ JSON (XML, CSV, YAML, SOAP, EDI-X12 (later), Protobuf, Avro, form-encoded, binary/base64). |
| **Workflow Version** | Immutable snapshot of a design. Drafts are mutable; publishing creates version *N*. |
| **Deployment** | A version bound to an environment; produces runtime artifacts (agent graph for Rust engine and/or Camel route bundle). |
| **Execution** | One run of a deployed version; has task runs, events, logs. |
| **Catalog API** | A registered API (OpenAPI/other) with versioned schemas; operations usable by tasks. |
| **Property / Variable** | Named values (§10). Properties = config-like, environment-scoped. Variables = runtime-scoped (local to workflow/execution, or global). |

### 4.1 "Agentic" semantics
Two orchestration modes are supported on the same graph model:
- **Deterministic (default):** the graph edges are the program. Predictable, auditable.
- **Agentic (opt-in per `AI Agent` node):** an AI agent node may be given a *tool set* (other agents/catalog operations/sub-workflows) and a goal; it plans and invokes tools via LLM function-calling inside a bounded budget (max steps, tokens, time, allow-listed tools). Every tool call is logged as a child task run.

---

## 5. Canonical Envelope (internal JSON contract)

All inter-agent data is JSON. Example:

```json
{
  "id": "msg_01J…",
  "execution_id": "exe_01J…",
  "correlation_id": "…",
  "source": { "task_id": "t_trigger", "agent_type": "trigger.webhook" },
  "headers":  { "content-type-original": "application/xml", "…": "…" },
  "body":     { },
  "attributes": { "http": { "method": "POST", "path": "/orders", "query": {} } },
  "properties": { },
  "error": null,
  "meta": { "ts": "2026-…Z", "attempt": 1, "payload_bytes": 1824 }
}
```

Rules:
- `body` is always valid JSON (object, array, scalar). Binary → `{ "$binary": { "encoding":"base64","mime":"…","ref":"blob://…" } }`; large blobs are stored by reference (object store) not inline.
- `headers`/`attributes` are metadata not subject to mapping unless referenced.
- `properties` is the **execution-scoped property bag** to which task requests are mapped (§12.4).
- `error` follows a fixed shape: `{code, message, details, retryable, task_id, cause[]}`.
- Max inline body size configurable (default 1 MiB); above → blob reference.
- JSON Schema (2020-12) of the envelope is published and versioned.

---

## 6. Functional Requirements — Backend

IDs: **BE-x**. Priority: **P0** (MVP), **P1** (v1), **P2** (later).

### 6.1 Agent runtime & orchestration
| ID | Requirement | Pri |
|---|---|---|
| BE-1 | Agent SDK (Rust trait): `describe()`, `validate(config)`, `execute(ctx, envelope) -> Result<Envelope>`, optional `start/stop` (triggers), `mock(ctx, envelope)`. | P0 |
| BE-2 | Orchestrator executes the graph with sequential, parallel (fan-out/fan-in), and conditional edges; async runtime (tokio); per-task timeout, retry policy (fixed/exponential/jitter), and circuit-breaker. | P0 |
| BE-3 | Sync vs async flow: **sync** workflows return the terminal envelope to the caller (e.g., HTTP response); **async** acknowledge immediately and continue; **async call task** fires a sub-flow/connector without waiting, with optional callback/join. | P0 |
| BE-4 | Control agents: Decision (if/else, switch), Loop (for-each, while, until, with max-iterations guard), Split, Aggregate (collect/merge/reduce, completion by count/time/condition), Try/Catch/Finally, Parallel, Sub-workflow call, Delay, Error-handler. | P0 |
| BE-5 | Execution state persisted after every task (durable). Crash recovery resumes from last completed task (at-least-once, idempotency keys supported). | P1 |
| BE-6 | Back-pressure and concurrency limits per workflow/tenant/agent type. | P1 |
| BE-7 | Cancel / pause / resume / re-run (from start or from failed task) of an execution. | P1 |
| BE-8 | Agentic AI node (bounded planning loop, tool allow-list, budget caps, guardrails, full tool-call tracing). | P1 |

### 6.2 Format translation
| ID | Requirement | Pri |
|---|---|---|
| BE-10 | **Format Agent** with `direction: to_json | from_json`, `format` ∈ {xml, csv/tsv, yaml, json (pass-through/pretty), form-urlencoded, multipart, soap-envelope, protobuf, avro, fixed-width, html→json, text, binary}. Config: schema/hints (e.g., XML array hints, CSV header/delimiter, WSDL operation). | P0 (xml, csv, yaml, form, text) / P1 (soap, protobuf, avro, fixed-width) |
| BE-11 | Connector/trigger agents auto-insert (visible, removable) Format Agents at their boundary when native payload ≠ JSON. Designer shows them as "adapters". | P0 |
| BE-12 | Lossless-ness rules documented: XML attributes → `@attr`, text → `#text`, namespaces preserved in `$ns`. | P0 |

### 6.3 Scripting, mapping & expressions
| ID | Requirement | Pri |
|---|---|---|
| BE-20 | Sandboxed script engine. **AC-1:** JavaScript (QuickJS via `rquickjs`) for scripts; **JSONata** for declarative mappings/transforms; (P2: Python via WASM / Rhai). CPU-time, memory, and instruction limits; no FS/network unless via granted host functions. | P0 |
| BE-21 | Script context exposes: `envelope`, `body`, `headers`, `props`, `vars`, `secrets` (masked-in-log), `task(id).output`, `log.info/warn/error`, `env`. | P0 |
| BE-22 | Script use-sites: mapping, transformation, decision predicate, loop control (collection / condition), aggregation reducer, error classification, trigger filter. | P0 |
| BE-23 | Expression interpolation in **every string config field** (§10.3), evaluated before the agent executes; interpolation sandboxed and non-recursive. | P0 |
| BE-24 | Static analysis API: validate script syntax, infer referenced variables/properties, dry-run with sample data. | P1 |

### 6.4 Triggers
| ID | Requirement | Pri |
|---|---|---|
| BE-30 | Trigger agents: Webhook/HTTP endpoint, Schedule (cron/interval), Manual, Kafka/RabbitMQ/ActiveMQ/JMS consumer, File/FTP poll, DB poll/CDC (P1), Email (P2), Event from another workflow, WhatsApp/X DM/Stripe/Zendesk webhooks, Asterisk events. | P0 (webhook, schedule, manual, Kafka, RabbitMQ) |
| BE-31 | Trigger lifecycle bound to deployment: activating a deployment starts triggers; undeploy stops them; blue/green switch without lost messages. | P0 |
| BE-32 | Webhook auth: none, API key, HMAC signature, JWT/OIDC (Keycloak), mTLS (P1). | P0 |

### 6.5 Execution logging & streaming
| ID | Requirement | Pri |
|---|---|---|
| BE-40 | Every task run emits ordered events: `task.scheduled`, `task.started`, `task.input` (post-interpolation, secrets masked), `task.log` (script/agent logs), `task.output`, `task.retry`, `task.error`, `task.finished`, `task.skipped`. | P0 |
| BE-41 | **Consolidated by task:** the persisted model is `execution → task_run (tree) → events/log lines`, with duration, status, attempt count, input/output summaries, error with stack/cause chain. Loop/split iterations are child runs with index. | P0 |
| BE-42 | **Streaming:** `GET /executions/{id}/stream` (SSE) and `/ws` (WebSocket). Supports `Last-Event-ID`/cursor replay, filters (task, level), and a global `GET /executions/stream` for the live list (status transitions). | P0 |
| BE-43 | Payload retention policy: full payloads for N days (configurable, default 7), summaries (hash, size, truncated preview) for M days; per-workflow overrides; "debug mode" per execution to capture full payloads. Large payloads in object store. | P1 |
| BE-44 | Log fan-out pipeline: agent → in-process ring buffer → embedded bus (tokio broadcast topic per execution) → (a) Postgres writer (batched, durable), (b) stream hub → clients. Never blocks task execution (bounded queue + drop-with-marker policy for debug lines only; lifecycle events never dropped). | P0 |
| BE-45 | Secret masking performed server-side at event creation (value-based and key-based). | P0 |
| BE-46 | Metrics (Prometheus) & traces (OpenTelemetry) per execution/task. | P1 |

### 6.6 API Catalog
| ID | Requirement | Pri |
|---|---|---|
| BE-50 | CRUD for **APIs** → **versions** → **operations**, **schemas** (components). Types: OpenAPI 3.0/3.1/2.0 (Swagger), AsyncAPI (P1), GraphQL SDL (P1), WSDL (P1), Protobuf/gRPC (P1), plain JSON Schema. | P0 (OpenAPI) |
| BE-51 | Upload (file, URL, paste) with validation, `$ref` resolution, normalization to an internal model, and structured error report. | P0 |
| BE-52 | Immutable schema versions; semantic diff between versions with breaking-change detection; tag/deprecate; workflow tasks pin an API version and show an **upgrade-available** notice with impact analysis. | P0 / P1 (impact) |
| BE-53 | Per-API server definitions, auth schemes (apiKey, bearer, basic, OAuth2 client-credentials/auth-code, mTLS) bound to **connections** (secure). | P0 |
| BE-54 | Mock data generation from schema: examples → `example/examples` first, else generated by schema (formats, enums, min/max, patterns); deterministic seed; user-editable mock sets stored per task or per catalog operation. | P0 |

### 6.7 Variables & properties
See §10. Requirements BE-60…BE-66 below.
| ID | Requirement | Pri |
|---|---|---|
| BE-60 | Scopes: **global** (tenant), **environment**, **workflow** (local, versioned with the design), **execution** (runtime, ephemeral). Precedence: execution > workflow > environment > global (overridable). | P0 |
| BE-61 | **Secure** flag: encrypted at rest (AES-256-GCM envelope encryption; KMS/Vault pluggable), never returned in plaintext by list/get APIs (returns `"••••••"`), reveal requires explicit permission + audit entry, masked in logs/events/exports/diffs. | P0 |
| BE-62 | Typed values (string, number, boolean, json, list) with description, tags; import/export (secure values excluded unless re-entered). | P0 |
| BE-63 | Variable/property usage index ("where used") and rename-safe refactor. | P1 |
| BE-64 | Runtime variable writes from scripts/tasks (`vars.set`) scoped to execution (or workflow-instance state, P1). | P0 |

### 6.8 Versioning & deployment
| ID | Requirement | Pri |
|---|---|---|
| BE-70 | Workflow design is a canonical JSON/YAML document; draft autosave; **publish** → immutable version (monotonic integer + optional label/semver), with change note, author, content hash. | P0 |
| BE-71 | Version history, diff (graph-aware: nodes/edges/config/scripts), restore-as-draft, tag, compare to deployed. | P0 |
| BE-72 | Same versioning for API catalog schemas and (P1) variable sets/property sets snapshots. | P0 |
| BE-73 | **Deployment:** version × environment. Compile design → (a) Rust agent graph (execution plan) and (b) for connector nodes, a **Camel route bundle** pushed to the Camel Runtime. Atomic activate with health check; one-click rollback; blue/green; deployment audit trail. | P0 |
| BE-74 | Deployment pins: workflow version, referenced API versions, connection ids, **variable snapshot hash** (secure values by reference). Execution records these. | P0 |
| BE-75 | Optional GitOps: export/import design as files; sync with a Git repo (P2). | P2 |

### 6.9 Camel integration
| ID | Requirement | Pri |
|---|---|---|
| BE-80 | **AC-2:** Camel runs as a **separate JVM runtime (Camel Main/Quarkus)** — the *Camel Runtime* — reached over gRPC (`Deploy`, `Undeploy`, `Invoke`, `Health`, `Stream`). Rust never embeds the JVM. | P0 |
| BE-81 | Connector agents of type "Camel-backed" translate to Camel endpoint URIs + options; the runtime exposes them as *invocable endpoints* (request/reply with Envelope-JSON) and as *consumers* (event → Envelope pushed to Rust via gRPC stream). | P0 |
| BE-82 | Versioned route bundle (YAML DSL) generated per deployment, loaded in an isolated `CamelContext` per workflow-version (enables side-by-side versions). | P1 |
| BE-83 | Native-Rust agents are allowed where better (HTTP, Webhook, Kafka, Postgres, Redis, JSON/format, AI); the connector registry declares `backend: rust | camel`. | P0 |

### 6.10 Platform
| ID | Requirement | Pri |
|---|---|---|
| BE-90 | AuthN: OIDC (Keycloak-compatible), local users (dev), API tokens. AuthZ: RBAC (Admin, Developer, Operator, Viewer) + per-project/folder scoping. | P0 |
| BE-91 | Multi-tenancy (tenant_id on every row, row-level security), projects/folders, environments (dev/test/prod). | P0 |
| BE-92 | Audit log of all mutating actions and secret reveals. | P0 |
| BE-93 | Public REST API (OpenAPI-documented), idempotent writes, pagination, ETags. | P0 |
| BE-94 | Alerting hooks on execution failure (webhook/email/Slack) (P1). | P1 |
| BE-95 | Connections manager: reusable credentials/endpoints per connector type with "Test connection". | P0 |

---

## 7. Functional Requirements — Frontend

IDs **FE-x**. Stack (AC-3): React + TypeScript, **React Flow (xyflow)** for diagrams, **Monaco** for script editing, TanStack Query/Router, Zustand, Tailwind + Radix; light/dark themes.

### 7.1 Diagram editor
| ID | Requirement | Pri |
|---|---|---|
| FE-1 | Canvas: drag nodes, connect edges, pan/zoom, minimap, multi-select, copy/paste, undo/redo, auto-layout, grid snap, comments/notes, search-in-diagram. | P0 |
| FE-2 | **Task palette** (searchable, collapsible, drag-and-drop) with groups: **Triggers**, **Connectors**, **API calls** (catalogued + direct/ad-hoc), **Data** (Format, Map, Transform, Script), **Flow control** (Decision, Loop, Try/Catch/Finally, Parallel), **Split & Aggregate**, **Async/Sync calls**, **Sub-workflow**, **AI & Agents**, **Mock/Test**. | P0 |
| FE-3 | Container nodes for Loop, Try/Catch/Finally (3 lanes), Parallel branches, Split…Aggregate scopes with visible nesting. | P0 |
| FE-4 | Node badges: sync/async, retry, mock-on, validation errors; edge labels (condition/branch). | P0 |
| FE-5 | Live validation (missing config, unreachable nodes, type mismatches between mapped fields, unresolved `${…}` references). | P0 |
| FE-6 | Diagram ⇄ code view (YAML/JSON of the design, editable, round-trip). | P1 |
| FE-7 | Collaboration: soft lock/presence (P1), real-time co-edit (P2). | P1 |

### 7.2 Task configuration panel
| ID | Requirement | Pri |
|---|---|---|
| FE-10 | Task configuration opens in a **floating window** (double-click a task; non-modal so the canvas stays usable): draggable, resizable, maximizable, position/size remembered, follows the selected task while open, closes with Esc. Generic form generated from agent config schema, with tabs: **Config · Request · Response · Mapping · Script · Mock · Error handling · Logs (last run)**. | P0 |
| FE-11 | **Expression-aware fields:** every text/number/select field supports literal | `${…}` reference | script mode toggle. `${` triggers autocomplete of properties, variables, previous task outputs, secrets (shown masked), env. Unresolved refs flagged. | P0 |
| FE-12 | Reference syntax (see §10.3) with coalescing: `${prop.topic}`, `${var.orderId}`, `${prop.topic | var.topic | 'default'}`. Preview of resolved value using current sample/mock context (secrets masked). | P0 |
| FE-13 | **Schema definition UI during task design** (opens in its own floating window from the Request/Response tabs): define request/response schema manually (visual field tree builder, JSON Schema editor, "infer from sample JSON") **or** upload/paste (OpenAPI fragment/JSON Schema/XSD/WSDL) — *without* adding to the catalog. Alternatively pick from catalog operation. | P0 |
| FE-14 | **Request → Properties → Response mapping:** visual two-pane mapper: incoming envelope/schema (left) → task **request** params → **properties** (named execution-scoped values) → task **response** params. Drag-link fields, per-link expression, type coercion, default values, constant, array/iteration mapping, live preview with sample/mocks. | P0 |
| FE-15 | Catalog-aware tasks: pick API → version → operation; request/response schemas prefilled; server/auth/connection selector; "upgrade to version X" assistant. | P0 |
| FE-16 | Direct API call task: method, URL (with `${}`), headers, query, body, auth, TLS, retries — no catalog needed. | P0 |

### 7.3 Script & expression editing
| ID | Requirement | Pri |
|---|---|---|
| FE-20 | **Script editor opens in its own floating window** (non-modal, resizable, maximizable, editor + input/output test pane side by side). **Inline script** (single expression, `{{ … }}`-style mini editor inside any field) and **full script editor** (Monaco: syntax highlight, IntelliSense for `envelope/body/headers/props/vars/task()`, schema-typed autocomplete, lint, formatting, fullscreen/side-by-side). | P0 |
| FE-21 | Script/mapping use sites: mapping, transformation, decision predicate, loop control (collection source, break/continue condition), aggregation, error classification. Language selector (JS / JSONata). | P0 |
| FE-22 | **Script test pane:** input (sample, mock, or from last execution), run, output, console logs, timing, error pointer to line. | P0 |
| FE-23 | Reusable script library (shared snippets/functions, versioned) (P1). | P1 |

### 7.4 Mock data
| ID | Requirement | Pri |
|---|---|---|
| FE-30 | Per-task **Mock** tab: modes `off | static | generated | scenario list`. Mock sets (success, 4xx/5xx errors, empty, large) are generated from catalog/ad-hoc schemas (examples first, faker-style fallback), editable, seedable. | P0 |
| FE-31 | **Test run** the workflow (or a selected sub-graph) with mocks on any subset of tasks; mocked tasks are visibly tagged in execution view. Mock never active in prod deployments (enforced at deploy). | P0 |
| FE-32 | Pin/replay: "use output of execution X task Y as mock". | P1 |

### 7.5 Catalog, variables, connections UIs
| ID | Requirement | Pri |
|---|---|---|
| FE-40 | API catalog: list/search, upload (drag-drop/URL/paste), parse report, operation explorer, schema viewer, **version list + diff (breaking highlighted)**, usage ("used by workflows"), deprecate/tag. | P0 |
| FE-41 | Variables & properties manager: tabs Global / Environment / Workflow-local; table with type, scope, value (secure → masked, eye-icon to reveal if permitted, audit-logged), usage count, bulk import/export. Inline create-from-field ("create variable `x`" from the `${` autocomplete). | P0 |
| FE-42 | Connections manager (credentials per connector), test connection, secure fields masked. | P0 |

### 7.6 Execution monitoring & debugging (core experience)
```
┌ Executions ───────────────────────────────────────────────────────────────────────────┐
│ Filters: status ▾ workflow ▾ version ▾ env ▾ time ▾ trigger ▾ text …   ● Live ▢ Pause │
│ ┌─────────────┬────────────┬─────┬──────────┬────────┬──────────┬───────────────┐     │
│ │ Execution   │ Workflow   │ Ver │ Trigger  │ Status │ Duration │ Started       │     │
│ │ exe_01J…    │ Order Sync │ v12 │ webhook  │ ● RUN  │ 1.2s…    │ 12:01:04      │     │
│ │ exe_01H…    │ Order Sync │ v12 │ webhook  │ ✖ FAIL │ 3.4s     │ 12:00:58      │     │
│ └─────────────┴────────────┴─────┴──────────┴────────┴──────────┴───────────────┘     │
├ Selected: exe_01H…   [Diagram view | Tree view]  ───────────────────────────────────────┤
│ Task tree (status, duration)         │ Task detail                                     │
│ ▾ ✔ Trigger: Webhook        4ms      │ Status ✖ FAILED   attempt 3/3   1,204 ms        │
│   ✔ Format: XML→JSON       2ms       │ Tabs: Input │ Output │ Logs │ Error │ Timeline  │
│   ▾ ✔ Loop items[ ] (5)    210ms     │ Error: HTTP 502 from api.crm.com …              │
│      ✔ #0 Call CRM         38ms      │   code: UPSTREAM_ERROR  retryable: true         │
│      ✖ #3 Call CRM         1.2s      │   cause[0]: connect timeout …                   │
│   ◌ Kafka publish (skipped)          │ Logs (live) ▮ INFO … WARN … ERROR …             │
└────────────────────────────────────────────────────────────────────────────────────────┘
```
| ID | Requirement | Pri |
|---|---|---|
| FE-50 | **Executions list** of all triggered workflows with *current status* (queued, running, succeeded, failed, cancelled, partial/compensated, waiting), live-updating via stream, filters/sort/search, pagination (virtualized), bulk actions (cancel, re-run). | P0 |
| FE-51 | Clicking an execution opens the **task tree** (hierarchical: loops/splits/try-catch/sub-workflows/iterations) with *per-task current status*, durations, retry counts; tree and diagram (overlay colors on the design version that ran) views, switchable. | P0 |
| FE-52 | Clicking a task shows **task details**: resolved config, input envelope, output envelope (JSON viewer: collapse, search, copy, diff input vs output), variable/property changes, timeline, logs (live tail, level filter, search, download), **errors with cause chain & stack**, links to script line, mocks flag. Secrets always masked. | P0 |
| FE-53 | **Execution step playback:** an *executed workflow list visualization where steps are shown as processed* — step scrubber/timeline (Gantt) to replay order, parallelism and timing; "follow live" mode for running executions. | P0 |
| FE-54 | Re-run / re-run from failed task / run with edited input / open in designer at the exact version. | P1 |
| FE-55 | Dashboards: success rate, throughput, latency, top errors, per workflow. | P1 |
| FE-56 | Deep links to execution and task. | P0 |

### 7.7 Versioning & deployment UI
| ID | Requirement | Pri |
|---|---|---|
| FE-60 | Version panel: history, diff view (graph-aware visual diff + JSON diff), publish dialog (note, label), restore. | P0 |
| FE-61 | Deployments: choose env + version → pre-flight checks (unresolved vars, API pins, connections, mocks on) → deploy → status/health → rollback. Environment matrix (workflow × env → version). | P0 |

### 7.8 General UX
Light/dark themes, keyboard shortcuts & command palette, i18n-ready, accessibility (WCAG 2.1 AA), responsive ≥ 1280 px primary, autosave with conflict handling, permission-aware UI.

---

## 8. Agent (Task) Type Catalog

Each family is an agent type with sub-operations. `RS` = native Rust, `CM` = Camel-backed (via Camel Runtime). Priority shows first delivery wave: **W1** (MVP), **W2**, **W3**.

| Family | Agent types / operations (examples) | Backend | Wave |
|---|---|---|---|
| **Triggers** | Webhook, Schedule, Manual, Event-from-workflow | RS | W1 |
| **HTTP/S** | Request (all methods), OAuth flows, multipart, mTLS | RS | W1 |
| **REST OpenAPI** | Catalog operation call | RS | W1 |
| **Webhook** (out) | Post + signature | RS | W1 |
| **Kafka** | Produce, Consume(trigger), Admin | RS (rdkafka) / CM | W1 |
| **RabbitMQ** | Publish, Consume, RPC | RS (lapin) / CM | W1 |
| **PostgreSQL / JDBC** | Query, Exec, Tx, Bulk; JDBC for other DBs | RS (sqlx) / CM (JDBC) | W1 |
| **Redis** | GET/SET/Pub-Sub/Streams/Lock | RS | W1 |
| **AI series** | LLM chat/completion, embeddings, classify/extract, tool-calling **AI Agent**, RAG query; providers: Anthropic, OpenAI, Azure OpenAI, Google, local (OpenAI-compatible) | RS (+CM langchain4j optional) | W1 |
| **PGVector** | Upsert, similarity search | RS | W2 |
| **MongoDB** | find/insert/update/aggregate, change streams | RS / CM | W2 |
| **Elasticsearch** | index/search/bulk | RS / CM | W2 |
| **Neo4j** | Cypher query/tx | RS / CM | W2 |
| **ActiveMQ / JMS** | send/consume (queues/topics) | CM | W2 |
| **FTP/FTPS/SFTP** | list/get/put/delete, poll trigger | CM | W2 |
| **GraphQL** | query/mutation/subscription | RS | W2 |
| **gRPC** | unary/streaming via proto in catalog | RS (tonic) | W2 |
| **SOA/SOAP** | WSDL-driven call (catalog WSDL) + Format Agent | CM | W2 |
| **AWS series** | S3, SQS, SNS, Lambda, DynamoDB, Kinesis, EventBridge, SES, Secrets Mgr | CM / RS (aws-sdk) | W2 |
| **Azure series** | Blob, Service Bus, Event Hubs, Cosmos, Functions, Key Vault | CM | W2 |
| **Google Cloud series** | Pub/Sub, Storage, BigQuery, Firestore, Vertex AI | CM | W3 |
| **Keycloak** | token, user/realm admin ops | CM / RS | W2 |
| **LDAP** | search/bind/modify | CM | W3 |
| **Reactive Streams** | publisher/subscriber bridging (back-pressured stream segments) | RS / CM | W3 |
| **ServiceNow** | table API, incident ops | CM | W3 |
| **Zendesk** | tickets/users | CM | W3 |
| **Stripe** | customers/charges/payment intents, webhook trigger | CM / RS | W3 |
| **WhatsApp** | send/receive (Business API), webhook trigger | CM | W3 |
| **X/Twitter DM** | send/receive DM | CM | W3 |
| **SMPP** | submit/deliver SM | CM | W3 |
| **Asterisk** | AMI/ARI events & actions | CM | W3 |
| **Format** | XML/CSV/YAML/form/SOAP/Protobuf/Avro ⇄ JSON | RS | W1 |
| **Data** | Map, Transform (JSONata), Script (JS), Filter, Sort, Merge, Set Property/Variable, Validate (JSON Schema) | RS | W1 |
| **Flow control** | Decision, Switch, Loop, While, Try/Catch/Finally, Parallel, Split, Aggregate, Delay, Sub-workflow, Async call, Sync call, Error handler, Respond | RS | W1 |
| **Mock/Test** | Mock source, Assert | RS | W1 |

Extensibility (P1): **Agent Plugin SDK** — third parties add agents as (a) Rust crates compiled in, (b) WASM components (WASI) loaded dynamically, or (c) any Camel component via declarative descriptor (`agent.yaml` giving config schema, Camel URI template, I/O mapping).

---

## 9. Workflow Design Document (canonical format)

```yaml
apiVersion: aintegra/v1
kind: Workflow
metadata: { id: wf_order_sync, name: Order Sync, project: erp }
spec:
  mode: sync            # sync | async
  properties:           # workflow-local defaults, versioned with the design
    topic: orders.created
  nodes:
    - id: t1
      type: trigger.webhook
      config: { path: /orders, method: POST, auth: { type: hmac, secret: ${secret.webhook_key} } }
    - id: f1
      type: format.xml_to_json
    - id: loop1
      type: flow.loop
      config: { collection: "${body.items}", item: item, maxIterations: 1000 }
      children:
        - id: c1
          type: api.catalog_call
          config: { api: crm, version: 3, operation: getCustomer, connection: crm_prod }
          request:  { id: "${item.customerId}" }
          mapToProperties: { customer: "$.body" }
    - id: k1
      type: kafka.produce
      config: { topic: "${prop.topic | var.topic}", key: "${prop.customer.id}" }
  edges: [ [t1,f1], [f1,loop1], [loop1,k1] ]
  errorHandling: { default: { retry: { max: 3, backoff: exponential } } }
```
Stored as JSON in Postgres (`jsonb`) with JSON Schema validation; YAML is a view.

---

## 10. Variables, Properties & Expressions

### 10.1 Terms
- **Property**: configuration-like named value, usually environment-bound (e.g., `kafka.topic`, `crm.baseUrl`). Also the **execution-scoped property bag** that task requests are mapped into.
- **Variable**: value that can change at runtime (counters, accumulators, flags).
- Both can be **secure** (masked).

### 10.2 Scopes & precedence
`execution` > `workflow-local` > `environment` > `global`.

### 10.3 Reference syntax (AC-4)
| Form | Meaning |
|---|---|
| `${prop.name}` / `${property.name}` | property |
| `${var.name}` | variable (resolved by scope precedence) |
| `${global.name}`, `${local.name}` | force scope |
| `${secret.name}` | secure value (always masked in UI/log) |
| `${task.<id>.output.path}` | output of an earlier task |
| `${body.a.b[0]}`, `${header.x}`, `${env.NAME}` | current envelope |
| `${prop.a | var.b | 'literal'}` | **coalesce chain**: first defined wins — implements the brief's `${property|variable.name}` |
| `${…}` inside script | plain identifiers `props.a`, `vars.b`, `secrets.c` |
| `$${` | literal `${` escape |

Rules: resolved right before agent `execute`; type-preserving when the entire field is a single reference (`"${body.count}"` → number), string-interpolated otherwise; unresolved reference ⇒ validation error at design/deploy time and runtime error `UNRESOLVED_REF` (configurable `onMissing: error|empty|default`).

### 10.4 Secure values
Masked as `••••••` in API, UI, logs, events, exports, diffs, mocks. Resolution only inside the runtime process memory at call time; zeroized after use. Secrets are never accessible to the *debug payload capture* in clear text (value-based redaction using a per-execution set of resolved secrets).

---

## 11. Data Model (logical, Postgres)

```
tenant, user, role_binding, project, environment
workflow(id, project_id, name)               workflow_version(id, workflow_id, n, doc jsonb, hash, note, author, created_at, state[draft|published])
api(id, project_id, name, kind)              api_version(id, api_id, n, source, normalized jsonb, hash)
api_operation(id, api_version_id, op_id, method, path, req_schema, resp_schema)
connection(id, project_id, type, config jsonb, secret_refs)
variable(id, scope, scope_ref, name, type, value, is_secure, enc_blob, version)
deployment(id, workflow_version_id, environment_id, status, pins jsonb, var_snapshot_hash, camel_bundle_ref, created_by)
execution(id, deployment_id, workflow_version_id, trigger_type, status, started_at, ended_at, mode, correlation_id)
task_run(id, execution_id, parent_task_run_id, task_node_id, iteration_idx, agent_type, status, attempt, started_at, ended_at, input_ref, output_ref, error jsonb, is_mock)
task_event(id, execution_id, task_run_id, seq, ts, level, kind, data jsonb)   -- time-partitioned
blob(id, store_key, size, mime, retention_until)
audit_log(...)
```
Postgres: partition `task_event`/`execution` by day; row-level security by `tenant_id`; payloads > 64 KiB to object store (S3-compatible / local FS).

---

## 12. Key Flows

### 12.1 Design → deploy
Draft (autosave) → validate → publish version *N* → choose env → pre-flight → compile (Rust plan + Camel bundle) → push to Camel Runtime → activate triggers → health OK → mark active (previous version drains).

### 12.2 Execution
Trigger emits envelope → orchestrator creates `execution` → for each ready node: interpolate config → (mock?) → run agent → persist task_run + events → publish to embedded bus → next nodes. On error: retry policy → catch scope → finally → terminal status.

### 12.3 Log streaming
`agent → ring buffer → embedded bus topic exec.<id>.events → [PG batch writer] + [Stream Hub → SSE/WS → browser]`. Browser reconnect uses `Last-Event-ID` (seq) replay from PG then live tail with no gap/dup.

### 12.4 Request → properties → response mapping
Incoming envelope → *request mapping* builds the task's request params → agent executes → *response mapping* extracts fields from agent response into **properties** (`prop.customer`) and/or the outgoing envelope body. Later tasks reference these properties anywhere.

---

## 13. API Surface (REST, summarized)

```
POST/GET   /v1/workflows        /v1/workflows/{id}/versions   /…/publish   /…/diff?from=&to=
POST/GET   /v1/apis             /v1/apis/{id}/versions   (multipart upload)   /…/diff   /…/operations   /…/mock
CRUD       /v1/variables  /v1/connections  /v1/projects  /v1/environments
POST       /v1/deployments  /v1/deployments/{id}/activate|rollback
POST       /v1/workflows/{id}/test        (design-time run with mocks)
POST       /v1/scripts/validate | /run
GET        /v1/executions?filters…        /v1/executions/{id}   /…/tasks (tree)   /…/tasks/{tid}
GET (SSE)  /v1/executions/stream          /v1/executions/{id}/stream?cursor=
POST       /v1/executions/{id}/cancel|rerun
GET        /v1/agents (agent type descriptors incl. JSON-Schema config)   /v1/schemas/envelope
```
Webhook ingress on a separate listener/port: `/hooks/{tenant}/{path}`.

---

## 14. Non-Functional Requirements

| Area | Requirement |
|---|---|
| **Performance** | See §1.5. Zero-copy where possible (`bytes`, `serde_json::value::RawValue`). |
| **Scalability** | Stateless control plane & engine workers scale horizontally; v1 is single-node. Work distribution goes through the `Bus` trait (in-process queue backed by a Postgres `SKIP LOCKED` work table); a networked bus (e.g., NATS JetStream) can be added later behind the same trait; trigger ownership via leases. |
| **Availability** | 99.9 %; rolling deploys; no execution lost on node crash (§BE-5). |
| **Security** | TLS everywhere, OIDC, RBAC, secrets encryption + KMS, script sandbox, SSRF guard for outbound calls (deny-list/allow-list), tenant isolation (RLS), dependency auditing (`cargo-deny/audit`), signed releases, audit log. |
| **Compliance-ready** | GDPR data retention/erasure of payloads, audit export. |
| **Observability** | Prometheus metrics, OTel traces/logs, structured logs (`tracing`). |
| **Portability** | Docker/Compose (dev), Helm/Kubernetes (prod); single-node "all-in-one" mode (embedded bus; Postgres required). |
| **Maintainability** | Cargo workspace with clear crates; contract tests for agents; ≥ 80 % coverage on core crates. |
| **Usability** | Accessible, themeable, keyboard-friendly. |
| **Extensibility** | Agent SDK + plugin descriptors (§8). |

---

## 15. Technology Stack

| Layer | Choice | Rationale |
|---|---|---|
| Language (backend) | **Rust** (stable), `tokio` | Required; safe, fast, low footprint. |
| Web/API | `axum`, `tower`, `utoipa` (OpenAPI), `serde`, `validator` | |
| DB | PostgreSQL 16 + `sqlx` (compile-time checked), `pgvector` | |
| Bus / streaming | **Embedded Rust bus** (AC-5, option C): tokio channels for live fan-out + Postgres for durability/replay, behind a `Bus` trait | Zero extra services, lowest latency, fits air-gapped single node; Kafka remains a *connector*, not a platform dependency. |
| Cache/locks | Redis (optional) | |
| Scripting | `rquickjs` (JS), `jsonata-rs`; WASM (`wasmtime`) for plugins | |
| Schema | `jsonschema`, `openapiv3`/`oas3`, `schemars` | |
| AI | `rig`/custom HTTP clients; provider adapters; MCP client (P2) | |
| Camel Runtime | Apache Camel 4.x (Quarkus or Main), gRPC (`tonic` ↔ grpc-java), YAML DSL | AC-2 |
| Object store | S3-compatible (MinIO) / local FS | |
| Secrets | Envelope encryption (`aes-gcm`), pluggable KMS/Vault | |
| Frontend | React 18 + TS, Vite, React Flow, Monaco, TanStack Query/Router, Zustand, Tailwind, Radix, Vitest/Playwright | AC-3 |
| Auth | Keycloak/OIDC | |
| Observability | `tracing`, OpenTelemetry, Prometheus, Grafana, Loki (opt.) | |
| CI/CD | GitHub Actions, Docker, Helm | |

---

## 16. Rust Workspace Layout (reference)

```
crates/
  aintegra-core        # envelope, ids, errors, expression engine, json-path
  aintegra-agent-sdk   # Agent trait, registry, test harness
  aintegra-agents-*    # http, kafka, rabbit, pg, redis, ai, format, data, flow, camel-bridge
  aintegra-engine      # orchestrator, scheduler, retry, state persistence
  aintegra-script      # JS/JSONata sandbox
  aintegra-catalog     # OpenAPI import, normalize, diff, mockgen
  aintegra-vars        # scopes, secure vault
  aintegra-deploy      # compiler: design → plan + camel bundle
  aintegra-stream      # log pipeline, SSE/WS hub
  aintegra-api         # axum control plane
  aintegra-ingress     # webhook/trigger listener
camel-runtime/         # JVM sidecar (Gradle/Maven), gRPC server
web/                   # React SPA
deploy/                # docker-compose, helm
docs/
```

---

## 17. Release Scope

| Release | Contents |
|---|---|
| **Step 0 (design)** | Full clickable HTML UI mockup (offline, no external assets) covering all screens in §7; used for design sign-off before frontend build. |
| **MVP (alpha)** | Envelope, engine (sequential/parallel/decision/loop/try-catch), Webhook/Schedule/Manual triggers, HTTP/Format/Data/Script agents, Postgres, variables (+secure), designer + palette + config + script editor, execution list/tree/detail + live logs, workflow versioning. |
| **v1 (beta)** | API catalog (OpenAPI) + versions + diff + mocks, Camel Runtime + deployments, Kafka/RabbitMQ/Redis/AI/gRPC/GraphQL/SOAP, connections, RBAC/OIDC, retention, dashboards, replay/re-run. |
| **v1.x** | Remaining connector waves, plugin SDK/WASM, agentic AI planner hardening, GitOps, collaboration. |

---

## 18. Risks & Mitigations

| Risk | Mitigation |
|---|---|
| Rust + Camel are different ecosystems; gRPC bridge latency/complexity | Prefer native Rust for hot-path connectors; Camel for long-tail breadth; contract tests; benchmark early (Phase 1 spike). |
| Script sandbox escape / DoS | QuickJS limits, no ambient I/O, watchdog timers, fuzzing. |
| Log volume explosion | Retention tiers, summaries, sampling for debug lines, partitioning, object-store offload. |
| Schema/graph diff complexity | Canonical normalized form, stable IDs for nodes. |
| AI agent non-determinism & cost | Budgets, allow-lists, full tracing, mock/replay of LLM calls. |
| Scope breadth (40 connector families) | Waves (§8), declarative Camel descriptors, shared agent test-kit. |

---

## 19. Acceptance Criteria (selected, testable)

1. Given a deployed workflow with a loop of 5 items where item 3 fails after 3 retries, the UI shows the execution as FAILED, the tree shows 5 iteration nodes with #3 red (attempt 3/3), and clicking it shows the error cause chain — all updating live within 500 ms of each event.
2. A secure variable `crm.key` never appears in any API response, event, log, diff or export in clear text (automated scan over a full test run).
3. Typing `${` in the Kafka topic field lists `prop.*`, `var.*`, and prior task outputs; `${prop.topic | var.topic}` resolves to `var.topic` when `prop.topic` is undefined.
4. Uploading an OpenAPI 3.1 file creates API v1; uploading a changed file creates v2 with a diff flagging a removed required field as **breaking**.
5. A task bound to catalog op `getCustomer` can be mock-tested with generated data without network access; mocked runs are labeled and are rejected at deploy to a prod env.
6. Publishing workflow v13 and deploying to `prod` preserves v12 for rollback; rollback completes without dropping in-flight executions.
7. A non-JSON trigger (XML webhook) is converted to JSON by an auto-inserted Format Agent, and downstream tasks see only JSON.
8. Killing an engine node mid-execution results in the execution resuming on another node from the last completed task.

---

## 20. Architect's Calls & Open Questions

**Calls made (confirm or reverse):**
- **AC-1** JavaScript (QuickJS) + JSONata as script languages (Python deferred) — fits Rust embedding and sandboxing.
- **AC-2 (CONFIRMED by product owner)** Camel as a **separate JVM runtime over gRPC**, not embedded; "deploy to Camel" = versioned YAML-DSL route bundle per workflow version.
- **AC-3** React/TypeScript frontend (React Flow + Monaco).
- **AC-4** `${a | b | 'x'}` interpreted as **coalesce chain** (first defined wins).
- **AC-5 (CONFIRMED, option C)** Embedded Rust bus: in-process tokio channels for live fan-out/work dispatch, Postgres as the durable source of truth (work table with `FOR UPDATE SKIP LOCKED`, `task_event` table for replay), all behind a `Bus` trait so a networked bus can be added later. Kafka only as connector. *Trade-off accepted:* queue, retry and replay logic are ours to build and test (see plan Phase 1/3); multi-node needs a new `Bus` implementation, not a redesign.
- **AC-6** Single product tenant model with row-level security (not DB-per-tenant).
- **AC-7** "Agentic" = uniform agent contract + orchestrated graph; LLM-planned behavior is an opt-in node, not the default runtime.

**Product-owner answers (resolved):**
1. **On-prem / air-gapped at launch: YES (P0).** Consequences: no runtime dependency on internet or SaaS (no CDN fonts/scripts, bundled assets, offline docs); local LLM support is first-class (Ollama / vLLM / llama.cpp via OpenAI-compatible endpoint, plus local embeddings with PGVector); container images and Camel components shippable as an offline bundle; SaaS connectors (Stripe, WhatsApp…) simply unavailable offline; OIDC may be the bundled Keycloak or local users.
2. **Python scripting: not required.** JS (QuickJS) + JSONata confirmed (AC-1).
3. **Compliance (SOC2/ISO 27001/HIPAA/GDPR): future release only.** v1 keeps the security baseline (RBAC, audit log, secret encryption) but no certification work; retention/erasure features (BE-43) are not compliance-gated.
4. **Scale: local and small for now.** Target is a single node (Docker Compose, one Postgres, one AIntegra server with embedded bus, one Camel Runtime) on a developer/small-server machine; one default tenant is enough for v1 (multi-tenancy schema/RLS is kept, but tenant admin UX is deferred). Throughput targets in §1.5 become *aspirational*; the v1 gate is ≥ 200 exec/s on 4 vCPU / 8 GB.
5. **Camel-only deployment: not now; possible later for scaling.** Keep the compiler output (Camel route bundle) self-sufficient per node type so a Camel-only runner can be added without redesign; no work scheduled in v1.
