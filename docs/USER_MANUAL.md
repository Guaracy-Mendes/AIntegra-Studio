# AIntegra Studio user manual

This manual is for people who design, test, deploy and monitor integrations in the AIntegra Studio web interface. It assumes you know what JSON is and roughly what an HTTP API does. It does not assume you know Rust, Apache Camel or the server internals.

To install and run the server itself, see the [local deployment runbook](RUNBOOK.md).

The screenshots show a small demo: an online shop's **Order intake** workflow, a **Nightly stock sync** and a **Partner catalog import**. The same examples run through the text, so you can follow along on your own server.

## Contents

1. [Introduction](#1-introduction)
2. [Key concepts](#2-key-concepts)
3. [Getting started](#3-getting-started)
4. [The workflow list](#4-the-workflow-list)
5. [The designer](#5-the-designer)
6. [Data and expressions](#6-data-and-expressions)
7. [Triggers](#7-triggers)
8. [Flow control](#8-flow-control)
9. [Errors, retries and timeouts](#9-errors-retries-and-timeouts)
10. [Running and testing](#10-running-and-testing)
11. [Executions](#11-executions)
12. [Variables and secrets](#12-variables-and-secrets)
13. [Connections](#13-connections)
14. [API catalog](#14-api-catalog)
15. [Deployments](#15-deployments)
16. [Administration and roles](#16-administration-and-roles)
17. [Keyboard shortcuts](#17-keyboard-shortcuts)
18. [Troubleshooting](#18-troubleshooting)
19. [Glossary](#19-glossary)
20. [Appendix A: agent reference](#appendix-a-agent-reference)

---

## 1. Introduction

AIntegra Studio is an integration platform. You draw a **workflow** on a canvas: something starts it (a web request, a schedule, a new file, a queue message), then a chain of **tasks** reads, reshapes, checks and sends data to other systems. Every task is an **agent**: a small, single-purpose building block such as "HTTP request", "Map", "PostgreSQL" or "Kafka produce".

A typical life cycle looks like this:

1. **Design** the workflow in the designer and save it as a draft.
2. **Test** it with sample data, using mock data for systems you can't reach yet.
3. **Publish** the draft. This freezes it as a numbered, unchangeable version (v1, v2, …).
4. **Deploy** a version to an environment (dev, test or prod). Its trigger starts receiving work.
5. **Monitor** the executions, replay what happened step by step, and re-run failures.

Everything stays on your own server. The platform needs no internet access, and secrets are encrypted at rest.

## 2. Key concepts

**Workflow.** A diagram of tasks joined by arrows, plus a few workflow-wide settings: the name, the mode, and starting values for properties. You can edit the draft as often as you like; published versions never change.

**Task (agent).** One box on the canvas. Each task has a type (for example `http.request`), a label, and a **configuration**: a JSON object with its settings. Tasks pass a JSON **body** along the arrows. A task receives the body produced by the task before it and hands its own result to the next.

**Trigger.** The first task of a workflow. It decides how executions start: webhook, schedule, file, database, Kafka, RabbitMQ, or manual. A workflow has exactly one trigger.

**Envelope.** What travels between tasks: the **body** (the data), the **headers** (for example the HTTP headers of a webhook call), and the execution's **properties**. In expressions you reach them as `${body…}`, `${header…}` and `${prop…}`.

**Properties.** Named values that live for one execution. Any task can set them ("Map output to properties", or the *Set property / variable* agent), and any later task can read them with `${prop.name}`. Use them to remember an order id, a customer number, or a flag for a later decision.

**Variables.** Values that live outside executions and are managed on the **Variables** page:

- *Global* variables, `${global.name}`, are shared by every workflow.
- *Environment* variables override a global variable of the same name when a deployment runs in that environment. For example, `region` can be `eu` globally and `eu-west` in prod.
- *Workflow* variables, `${var.name}`, belong to one workflow.
- *Secure* variables are secrets, `${secret.name}`. They are encrypted, and masked in logs, outputs and the UI.

**Connection.** A named set of connection settings, such as a database URL, a Kafka broker list, or an API base URL with an authorization header. Tasks refer to a connection by name instead of repeating the settings. Change the connection once and every task that uses it follows.

**Mode.** Each workflow is either **sync** or **async**:

- *sync*: the caller of a webhook waits and receives the workflow's answer.
- *async*: the caller gets `202 Accepted` with an execution id at once, and the work continues in the background.

**Version.** Publishing turns the current draft into the next version number. Versions are immutable, so you can always compare, restore or roll back to them.

**Deployment and environment.** A deployment puts one version of a workflow to work in one environment: `dev`, `test` or `prod`. Each workflow has at most one active deployment per environment.

**Execution.** One run of a workflow. It records every task's input, output, timing and log, so you can inspect and replay it later.

## 3. Getting started

### 3.1 Opening the studio

Open the address your administrator gave you in a browser; for a local install that is usually `http://127.0.0.1:8080/`.

If the server is protected, the browser asks *"This server requires an API token"* the first time. Paste the token you were given. The browser remembers it; clear the site data to sign out. What you are allowed to do depends on the role attached to the token (see [roles](#16-administration-and-roles)).

### 3.2 Finding your way around

The top bar has one entry per area:

| Page | What it is for |
|---|---|
| **Workflows** | List, create, import, export and delete workflows; open one in the designer |
| **Executions** | Every run, with its tasks, data, log and replay |
| **API catalog** | OpenAPI descriptions of the APIs you call, with versions and mock data |
| **Variables** | Global, environment, workflow and secure values |
| **Connections** | Shared connection settings for databases, brokers and APIs |
| **Deployments** | Which version runs in which environment; deploy, roll back, undeploy |
| **Admin** | The list of available connectors, and the audit log |

Press **Ctrl+K** (⌘K on a Mac) anywhere to open the **command palette**. Type part of the name of a page, a workflow or a recent execution, and press Enter to jump there.

![The command palette](manual/img/29-command-palette.png)

### 3.3 Your first workflow in ten minutes

This walk-through builds a webhook that greets the caller. It touches every step of the life cycle.

1. On **Workflows**, type `Hello` in *New workflow name* and click **New workflow**. The designer opens with a single *Start* (manual trigger) task.
2. In the agent list on the left, open **Triggers**, then drag **Webhook** onto the canvas. Select the old *Start* task and press **Delete**. A workflow has only one trigger.
3. Double-click the webhook task. In **Configuration**, enter:

   ```json
   { "path": "/hello", "method": "POST" }
   ```

4. From **Flow control**, drag **Respond** onto the canvas. Connect the webhook to it: drag from the small dot on the right edge of the webhook to the respond task.
5. Double-click **Respond** and set:

   ```json
   { "status": 200, "body": { "message": "Hello ${body.name | 'stranger'}" } }
   ```

6. Click **Run**. In *Input body*, type `{"name": "Ana"}` and click **Run now**. The result shows `{"message": "Hello Ana"}`.
7. Click **Publish**. The toolbar says *Published v1*.
8. Open **Deployments**: choose *Hello*, *v1*, *dev*, and click **Deploy**.
9. Call it from a terminal:

   ```bash
   curl -X POST http://127.0.0.1:8080/hooks/hello \
        -H 'content-type: application/json' -d '{"name":"Ana"}'
   ```

10. Open **Executions**: the call is at the top, marked *webhook*.

## 4. The workflow list

![The workflow list](manual/img/01-workflows.png)

The **Workflows** page lists every workflow with its mode, number of tasks, latest published version ("draft only" if none yet) and last edit time.

- **New workflow** creates an empty sync workflow with a manual trigger and opens it in the designer.
- **Import…** reads a `.workflow.json` file (as produced by Export) and creates a new workflow from it. The imported workflow gets a new id; its name and tasks are kept.
- **Export** downloads the workflow's current draft as JSON. Use it to share a design or keep a copy in version control.
- **Delete** removes the workflow after asking for confirmation.
- Click a workflow's name to open it in the designer.

## 5. The designer

![The designer with the Order intake workflow](manual/img/02-designer.png)

The designer has three parts:

- the **agent list** on the left, grouped by category and searchable;
- the **canvas** in the middle, with zoom controls and a minimap;
- the **toolbar** at the top: name, mode, undo and redo, **JSON**, **Versions**, **Save**, **Validate**, **Publish**, **Run** and **Close**.

The color strip on the left of each task shows its category: green for triggers, purple for flow control, blue for data, orange for API calls, teal for connectors. Under the label you see the agent type. Containers also show how many tasks they hold (*flow.loop · 1 inside*).

### 5.1 Adding tasks

Type in **Search agents…** to filter the list, then either drag an agent onto the canvas or click it to add it near the top left.

![Searching the agent list](manual/img/03-palette-search.png)

To **connect** two tasks, drag from the dot on the right edge of one task to the other task. Arrows show the order in which tasks run.

A **Decision** task has two outgoing arrows, labeled `true` and `false`. The first arrow you draw from a decision is labeled `true`, the second `false`. To change a label, double-click the arrow and type the new one.

To **remove** a task or an arrow, click it to select it and press **Delete**. Removing a task also removes its arrows. To move the whole diagram, drag the empty canvas; to zoom, scroll or use the + and − buttons.

### 5.2 The task window

Double-click a task to open its window. You can drag it by its title, maximize it with the square button, and close it with × or **Esc**.

![The task window of an HTTP request with a connection](manual/img/04-config-window.png)

| Field | What it does |
|---|---|
| **Label** | The name shown on the canvas and in executions. |
| **Connection** | For agents that talk to another system: pick a [connection](#13-connections) of a matching kind. Settings you leave out of the configuration come from the connection. *— none —* means the task carries all its own settings. |
| **Configuration** | The agent's settings as JSON. The hint above the field lists the settings this agent knows. The field turns red while the JSON is invalid; nothing is lost while you type. |
| **Edit script… / Edit expression…** | Opens a full code editor for settings that hold code (JavaScript or JSONata). See [6.4](#64-scripts-and-jsonata). |
| **Map data…** | Opens the visual mapper. See [6.3](#63-the-mapper). |
| **Map output to properties** | Copies values from this task's output into properties, as `{"name": "$.body.field"}`. Later tasks read them with `${prop.name}`. |
| **Schemas & mock data** | Optional JSON Schemas for this task's input and output, and mock data. See [6.5](#65-schemas-and-mock-data). |
| **Retry attempts, Wait between tries, Backoff** | How often to retry a failing call, and how long to wait between attempts. See [section 9](#9-errors-retries-and-timeouts). |
| **Timeout (ms)** | How long one attempt may take. The default is 60 000 ms (one minute). |
| **Circuit breaker after** | After this many failed executions in a row, the task fails at once for a cool-down period instead of calling the remote system again. |
| **Use mock data when the run enables mocks** | When a run is started with *Use mock data*, this task returns its mock output instead of running. |
| **Inside container / Lane** | Puts the task inside a loop, split, parallel or try container (and, for try, in the try, catch or finally lane). See [section 8](#8-flow-control). |
| **Delete task** | Removes the task. The id next to it is how other tasks refer to this one, for example `${task.shape.output}`. |

Changes apply to the diagram immediately. They are stored when you **Save**.

### 5.3 Saving, undo and the JSON view

- **Save** (or **Ctrl+S**, which also works while you are typing in a field) stores the draft on the server.
- If someone else saved the same workflow after you opened it, Save asks what to do. Choose **OK** to overwrite their changes with yours, or **Cancel** to load their version (your unsaved changes are discarded).
- **Undo** and **redo** (the arrow buttons, or **Ctrl+Z** and **Ctrl+Y** / **Ctrl+Shift+Z**) step through your changes.
- **Ctrl+C** and **Ctrl+V** copy the selected task, settings included.
- **JSON** shows the whole workflow as JSON. You can edit it and click **Apply to diagram**, or **Reload from diagram** to discard your edits. This is also where you set the workflow's starting **properties**, in the top-level `"properties"` object.

![The JSON view](manual/img/12-json.png)

### 5.4 Validation

The designer checks the workflow as you edit. Tasks with problems get a badge:

- a red **!** is an *error*. The workflow can't be published, run or deployed until it is fixed. Examples: a missing required setting, an arrow to nowhere, two triggers.
- an amber **?** is a *warning*. The workflow can still run, but probably not as you intend. Examples: an expression that refers to a variable or task that doesn't exist.

Hover over a badge to read the message. Click **Validate** to save and list every issue in a panel at the bottom left. Warnings don't block: the toolbar shows *Valid* even when warnings remain.

![A warning: the expression refers to a variable that doesn't exist](manual/img/10-validation.png)

In this example, `${global.partner_ready}` refers to a global variable that was never created. The workflow is valid, but the run fails at that task with *CONFIG_ERROR: unresolved reference* (see [section 11](#11-executions)).

### 5.5 Versions and publishing

**Publish** saves the draft and turns it into the next version. If nothing changed since the last version, it says so instead of creating a duplicate.

**Versions** lists every published version with its date and note. For each one you can:

- **Compare with draft**: shows which tasks were added, removed or changed, how many arrows were added or removed, and whether the workflow properties changed.
- **Restore**: replaces the draft with that version, so you can continue from it. Unsaved changes are lost; the designer asks first.

![Comparing a published version with the draft](manual/img/11-versions.png)

Publishing doesn't start anything. A version only starts receiving work once it is [deployed](#15-deployments).

### 5.6 Sync and async

The selector next to the name sets the workflow's mode:

- **sync**: a webhook caller waits for the result. The response is whatever the **Respond** task produced, or otherwise the body at the end of the workflow, with status 200. If the execution fails, the caller gets status 500 with the error and the execution id.
- **async**: the caller gets `202 Accepted` and `{"execution_id": "…"}` at once. Use this for long work, or when the caller doesn't need the answer.

Use sync for request/response APIs, and async for scheduled jobs, file and queue processing, and slow back-end work.

## 6. Data and expressions

### 6.1 Expressions

Most settings accept **expressions**: `${…}` placeholders that are replaced by data when the task runs.

| Expression | Value |
|---|---|
| `${body.id}` | Field `id` of the body this task received |
| `${body.items[0].sku}` | First element of an array, then a field |
| `${body}` | The whole body |
| `${header.content-type}` | A header of the incoming request |
| `${prop.order_id}` | A property set earlier in this execution |
| `${var.batch_size}` | A workflow variable |
| `${global.region}` | A global variable (or its environment override) |
| `${secret.crm_token}` | A secure variable (masked in logs and outputs) |
| `${task.shape.output.order_id}` | The output of an earlier task, by its id |
| `${item}`, `${index}` | Inside a loop or split: the current element and its position |
| `${error.message}` | Inside a catch lane: the error that was caught |

**Defaults.** Separate alternatives with `|`; the first one that has a value wins, and a quoted text is a literal: `${prop.channel | global.default_channel | 'web'}`.

**Types are kept.** When a setting is exactly one expression, such as `"${body.items}"`, the value keeps its JSON type (array, number, object…). When the expression is part of a longer text, such as `"Order ${body.id}"`, the value is turned into text.

**Inline JavaScript.** A setting that is entirely `{{ … }}` is evaluated as a JavaScript expression with `body`, `headers`, `props`, `vars` and (in loops) `item` and `index` in scope. For example: `{{ body.total > 100 }}` or `{{ body.items.length }}`.

**A literal `${`.** Write `$${` to get the characters `${` without an expression.

If a reference can't be resolved when the task runs (a missing property, variable or field), the task fails with `CONFIG_ERROR: unresolved reference`. Use a default (`| 'x'`) for values that may be missing.

### 6.2 Autocomplete

Type `${` in any configuration field and a list of suggestions appears. It offers fields from the sample data, properties, variables, secrets and earlier tasks. Use the arrow keys and Enter or Tab to insert one, or keep typing to filter.

![Autocomplete after typing ${glo](manual/img/05-autocomplete.png)

If you type a reference to a variable that doesn't exist yet, the field offers to **create** it on the spot: it asks for the value and adds it as a workflow variable, global variable or secret.

### 6.3 The mapper

**Map data…** opens a visual mapper for the selected task. It has two tabs.

**Input → new body** (for *Map* tasks) or **Input → task settings** (for other agents) links fields of the data coming in to the task's settings.

![Mapping an incoming order to a new body](manual/img/06-mapper-request.png)

- On the left is the **source**: a tree of the sample data, with each field's type and sample value. Choose the sample in **Sample**: *input of this task (last run)*, *output of* an earlier task *(last run)*, or *pasted JSON* if the workflow hasn't run yet.
- On the right are the **targets**: the settings or body fields being built. Each target holds an expression you can edit directly.
- To link a field, drag it from the left onto a target, or click the field and then click the target. A line shows each link.
- Use **Default…** to add a fallback value, and **123**, **abc** and **bool** to convert the value to a number, text or true/false.
- Under each target, `= …` previews the value it will produce with the sample. *New body with the sample* at the bottom shows the whole result.
- Type a name in the empty field at the bottom of the targets and press Enter to add a new target.

**Output → properties** links fields of this task's output to properties, which later tasks read as `${prop.name}`.

![Mapping a field of the output to a property](manual/img/07-mapper-response.png)

The mapper writes ordinary configuration. Close it and you see the same expressions in the task window, where you can keep editing them by hand.

### 6.4 Scripts and JSONata

For logic that is easier to write than to map, use the **Script (JavaScript)** agent or the **Transform (JSONata)** agent. **Edit script…** or **Edit expression…** opens a full code editor with syntax highlighting and `${` completion.

![Editing and testing a script](manual/img/08-script-editor.png)

- A script receives `body`, `headers`, `props`, `vars`, `item` and `log`, and its return value becomes the new body. For example: `return { sku: body.sku, amount: Number(body.qty) * body.price }`.
- `log("text")` writes a line into the execution log.
- Scripts run in a sandbox: they can't read files or open network connections. Use agents for that.
- A **JSONata** expression reshapes the body declaratively. For example, `items[stock < 10]` keeps the low-stock items.

Below the editor, type a **Sample body** and click **Test** to run the code right away. The result (or the error) appears next to it, with the time taken. Changes apply to the task immediately; remember to Save the workflow.

### 6.5 Schemas and mock data

Open **Schemas & mock data** in the task window to protect a task with JSON Schemas:

- If an **Input schema** is set and the incoming body doesn't match it, the task fails with `INPUT_SCHEMA` before doing anything.
- If an **Output schema** is set and the result doesn't match, the task fails with `OUTPUT_SCHEMA`.
- **Infer from sample…** builds a schema from a JSON example you paste, and **Clear** removes it.
- **Fill mock from output schema** creates mock data that matches the output schema, and switches the task's mock on.

![Output schema and mock data of a catalog call](manual/img/09-mock-schemas.png)

**Mock data** lets you test a workflow before the systems it talks to are available. Tick **Use mock data when the run enables mocks** and enter the **Mock output body**. When a run is started with *Use mock data*, this task returns the mock body instead of running. Mock data is never used in production; see [section 15](#15-deployments).

To check a whole body against a schema as a step of its own, use the **Validate** agent; *Order intake* starts with one ("Check order").

## 7. Triggers

The trigger is the first task of a workflow. Triggers other than *Manual* only start executions once a version is **deployed**, and they use the settings of the deployed version.

### Webhook

Starts an execution for each HTTP call to `/hooks/<path>` on the server.

```json
{ "path": "/web-orders", "method": "POST", "secret": "${secret.shop_hook}" }
```

| Setting | Meaning |
|---|---|
| `path` | The address after `/hooks`. Required. |
| `method` | `POST` (default), `GET`, `PUT`, `PATCH` or `DELETE`. |
| `secret` | Optional. The caller must either send it in an `X-Webhook-Secret` header, or sign the raw body with it (HMAC-SHA256) in `X-Hub-Signature-256` or `X-Signature` as `sha256=<hex>`. A wrong or missing secret gets `401`. |
| `auth` | `"jwt"`: the caller must send a bearer token your identity provider vouches for. The caller's name is then in `${header.x-aintegra-user}`. |
| `parse` | `false` keeps a non-JSON body as plain text instead of converting it. |

**Request bodies.** JSON bodies arrive as they are. XML, CSV, YAML and form bodies are converted to JSON automatically, based on the `Content-Type`; the original format is kept in `${header.content-type-original}`. Anything else arrives as text.

**Repeated deliveries.** If the caller sends an `Idempotency-Key` header, a repeated call with the same key gets the first answer again (with header `idempotent-replay: true`) instead of starting a second execution.

**Busy server.** If your administrator set a limit on concurrent executions, calls beyond it get `429` with `Retry-After: 1`.

A sync workflow answers with its result, and the response carries the execution id in `X-Execution-Id`. An async workflow answers `202` with `{"execution_id": "…"}`.

### Schedule

Starts an execution on a timetable.

```json
{ "cron": "0 2 * * *" }
```

- `cron`: a cron expression, with 5 fields (minute hour day month weekday) or 6 (seconds first). `0 2 * * *` means every day at 02:00; `*/5 * * * *` means every five minutes.
- `interval_ms`: alternatively, run every N milliseconds.

The execution starts with an empty body.

### File watcher

Starts one execution for each new file in a folder on the server.

```json
{ "dir": "/data/inbox", "pattern": "*.csv", "poll_ms": 5000 }
```

| Setting | Meaning |
|---|---|
| `dir` | The folder to watch. Required. |
| `pattern` | Which files, for example `*.csv`. Default `*`. |
| `poll_ms` | How often to look, in milliseconds. Default 1000. |
| `processed_dir` | Where finished files are moved. Default: a `.processed` folder inside `dir`. |
| `after` | `"delete"` deletes the file instead of moving it. |

The body is `{"name", "path", "size", "content", "encoding"}`. Text files arrive with `encoding: "utf8"`, other files base64-encoded. Files larger than 10 MB are skipped and logged. Add a **Format** task to turn CSV or XML content into JSON.

### Database poll

Starts one execution for each new row returned by a PostgreSQL query.

```json
{
  "connection": "orders-db",
  "query": "SELECT id, customer, total FROM orders WHERE ($1::int IS NULL OR id > $1::int) ORDER BY id",
  "cursor_column": "id",
  "from": "now"
}
```

- `url` (or a `connection`), `query` and `cursor_column` are required.
- The query receives the last value of the cursor column it has seen as `$1` (empty on the first poll). It must return only newer rows, ordered by that column. The cursor column must grow for new rows, for example an id or a timestamp.
- `from: "now"` skips the rows already in the table when the deployment starts.
- `poll_ms` sets how often to query (default 1000).

The body is the row as a JSON object.

The last value seen is kept in memory. After a server restart, polling starts over: with `from: "now"` it skips the rows already there (including any added while the server was down); without it, it processes every row again. If rows must never be processed twice, have the workflow mark them as done, for example with a `processed` column that the query filters on.

### Kafka consumer

One execution per record of a topic partition.

```json
{ "connection": "events", "topic": "orders", "partition": 0, "from": "earliest" }
```

`brokers` (or a connection), `topic`, `partition` (default 0), `from` (`latest` by default, or `earliest`) and `poll_ms`. The body is the record's value.

The read position is kept in memory while the server runs. After a restart, reading starts again at the end of the topic (or at the beginning with `earliest`). Records that arrive while the server is down are skipped unless you use `earliest`, in which case older records are read again.

### RabbitMQ consumer

One execution per message taken from a queue: `url` (or a connection), `queue` and `poll_ms`. A message is acknowledged as soon as it is taken, so it is delivered at most once, even if the execution then fails.

For the database, Kafka and RabbitMQ triggers, settings can be expressions such as `${secret.orders_db_url}`. They are resolved with the variables of the environment the workflow is deployed to.

### Manual

The workflow only starts from the **Run** button, the API, or another workflow's **Call workflow** task. Use it for workflows under construction and for sub-workflows.

## 8. Flow control

### Decision

Chooses the next path with a condition.

```json
{ "condition": "{{ body.total > 100 }}" }
```

The `true` arrow is followed when the condition holds, the `false` arrow otherwise. The condition can also be a plain expression such as `${prop.vip}`. The body passes through unchanged.

### Containers: loop, split, parallel, try

Loop, split, parallel and try are **containers**: they run the tasks *inside* them. To put a task inside a container, open the task's window and pick the container in **Inside container**. Tasks inside a container are connected to each other with arrows as usual, but not to tasks outside it. The container itself sits in the main flow.

![A try container with a task in its catch lane](manual/img/14-container.png)

### Loop

Runs the tasks inside once per element of a list, and collects the results.

```json
{ "items": "${body.items}", "concurrency": 1, "aggregate": "collect" }
```

| Setting | Meaning |
|---|---|
| `items` | The list to go through. If left out, the body itself must be a list. |
| `concurrency` | How many elements to process at the same time. Default 1 (one after another), at most 64. |
| `aggregate` | How to combine the results: `collect` (a list, default), `merge` (one object with all fields), `concat` (join lists), `count` (`{"count": n}`), `first`, `last`. |
| `continue_on_error` | `true` puts `{"error": …}` in place of a failed element instead of stopping. |
| `max_iterations` | Safety limit, default 1000. More elements fail with `LOOP_LIMIT`. |
| `while` / `until` | Instead of `items`: repeat while (or until) a JavaScript condition on `body` holds. The body of each round feeds the next. |

Inside the loop, each element arrives as the body, and is also available as `${item}` with its position in `${index}`. In *Order intake*, the loop *Price each line* runs the script *Price line* once per order line.

### Split / aggregate

The same as a loop, but processing 8 elements at a time by default. Use it for independent calls that can run in parallel, such as one API call per customer.

### Parallel

Runs several branches at the same time on the same input. Each task inside without an incoming arrow starts a branch. The result is a list with one body per branch. If any branch fails, the parallel task fails.

### Try / Catch

Runs the tasks in its **try** lane. If one of them fails, the **catch** lane runs instead, with the body `{"error": {...}}` and the error in `${error.code}` and `${error.message}`. The **finally** lane, if any, runs in both cases.

Set the lane in the task window, under **Lane**, after choosing the try container.

![Choosing the lane of a task inside a try container](manual/img/15-lane.png)

If the catch lane succeeds, the try task succeeds and the workflow continues. Without a catch lane, the error continues after the finally lane runs. In *Nightly stock sync*, publishing to Kafka is wrapped in a try, and the catch lane records the failure in a property instead of failing the whole job.

### Call workflow

Runs another workflow as a step, and uses its result as the body.

```json
{ "workflow": "CRM stub", "wait": true }
```

- `workflow`: the id or name of the workflow to call. Required.
- `version`: a specific version. By default the latest published version is used, or the draft if nothing is published yet.
- `wait`: `false` starts the other workflow and continues at once with `{"execution_id", "status": "running"}`.
- `body`: what to send. By default, the current body.

Calls can be nested up to 8 levels deep. The called execution shows up in **Executions** with a link back to its caller.

### Delay

Waits `ms` milliseconds before continuing.

### Respond

Sets the answer a sync workflow gives to its caller.

```json
{ "status": 202, "body": { "crm_id": "CRM-${body.order_id}" } }
```

The webhook caller receives this status and body as JSON.

The workflow can continue after a Respond task, but the answer is fixed by it. When several Respond tasks run, the last one wins.

## 9. Errors, retries and timeouts

When a task fails, the execution stops at that task and is marked **failed**, unless the task is inside a try container with a catch lane. Every error has a **code** and a **message**, for example `TIMEOUT: task exceeded 10000 ms`.

**Retries.** Set **Retry attempts** to more than 1 to retry calls that fail for temporary reasons, such as timeouts, connection errors, `429` and `5xx` answers. Errors that won't go away by retrying, such as `400` or an invalid configuration, are not retried.

- **Wait between tries** is the base delay (default 500 ms).
- **Backoff** sets how the delay grows:
  - `fixed` waits the same time each attempt;
  - `exponential` doubles the delay each attempt (500, 1000, 2000 ms…);
  - `jitter` waits a random time between half and one and a half times the exponential delay, to avoid many clients retrying in step.

*Notify CRM* in *Order intake* retries 3 times with exponential backoff and a 10-second timeout.

**Timeout.** Each attempt of a task may take at most **Timeout (ms)**, 60 000 by default. A longer attempt is stopped with `TIMEOUT`, which counts as temporary, so it is retried.

**Circuit breaker.** With **Circuit breaker after** set to *N*, after *N* failed executions in a row the task stops calling the remote system for the **cool-down** time (default 30 s). During the cool-down it fails at once with `CIRCUIT_OPEN`. The first success closes the circuit again.

**Alerts.** Your administrator can have failed executions sent to a webhook or by email.

## 10. Running and testing

Click **Run** in the designer to start the current draft (it is saved first).

![The run window](manual/img/13-run-window.png)

- **Input body (JSON)** is the body the trigger hands to the first task. For a webhook workflow, type what the caller would send.
- **Use mock data** makes every task that has mock data switched on return its mock body instead of running.
- **Environment** chooses which environment's variables and connections apply: dev, test or prod. Mock data can't be used with prod.
- **Run now** starts the execution. A sync workflow shows its result and status here. **Open execution** opens the full record.

Executions started from the designer run the draft and are shown as version **v0** in the execution list.

**Test individual pieces** without running the whole workflow:

- the *Test* pane of the script and JSONata editors ([6.4](#64-scripts-and-jsonata));
- the `= …` previews in the mapper ([6.3](#63-the-mapper));
- **Test** on the Connections page ([section 13](#13-connections)).

## 11. Executions

The **Executions** page lists runs, newest first.

![An execution of Order intake](manual/img/16-execution.png)

On the left:

- Filter by status: *all*, *running*, *succeeded*, *failed* or *cancelled*.
- **Search** by workflow name, execution id, correlation id or trigger.
- Each row shows the status, workflow, how it started (manual, webhook, schedule, mock…), duration and time.

On the right, the selected execution:

- The header shows the workflow, status, version, environment and trigger.
- **Tasks** lists every task that ran, with its type and duration. Tasks inside loops appear once per round (*Price line #1*). A green dot means succeeded, red failed.
- Click a task to see its **Input** (configuration after expressions were resolved, and the body it received), its **Output**, and its **Log**. Secret values are masked throughout.
- If a task called another workflow, **Open the called execution** takes you there. An execution started by another one shows *Called by execution …*.

### 11.1 Replay

Drag the **Replay** slider, or click **Replay**, to watch the execution unfold over time. Tasks light up in the order they ran, and the log shows only what had happened up to that moment. **Show all** returns to the complete view.

![Replaying an execution part way](manual/img/17-replay.png)

### 11.2 When an execution fails

The error code and message are shown under the header, and the failed task is marked red. The log shows the sequence of events that led to it.

![A failed execution with "Run again from the failed task"](manual/img/18-execution-failed.png)

- **Run again with the same input** starts a new execution from the beginning with the same body.
- **Run again from the failed task** starts a new execution that continues *at the failed task*, reusing the results of the tasks that succeeded before it. Fix the cause first: create the missing variable, correct the connection, or wait for the remote system. Then continue without repeating work that already happened, such as a payment or an email. The new execution shows *Continues execution …* with a link to the original.
- **Cancel** stops an execution that is still running.

When the input was rejected, the error explains which part. Here the webhook body didn't match the schema of the *Check order* task:

![An execution rejected by schema validation](manual/img/19-execution-validation-error.png)

**After a server restart**, executions that were running continue automatically from the last task they finished. Your administrator can turn this off.

Finished executions are kept for 30 days by default.

## 12. Variables and secrets

![The Variables page with a revealed secret](manual/img/20-variables.png)

To add a variable:

1. Type its **name**.
2. Choose its **scope**: *Global*, *Environment: dev / test / prod*, or one workflow.
3. Type the **value**, as text or JSON (`10`, `true` and `{"a": 1}` keep their type).
4. Tick **Secure** for passwords, tokens and keys.
5. Click **Add variable**.

How to use them:

| Scope | Reference | Notes |
|---|---|---|
| Global | `${global.region}` | Shared by every workflow. |
| Environment | `${global.region}` | Same reference: when a deployment runs in that environment, the environment value replaces the global one. |
| Workflow | `${var.low_stock_threshold}` | Only that workflow sees it. |
| Secure | `${secret.crm_token}` | Encrypted at rest; masked as `••••` in the UI, logs, inputs and outputs. |

**Reveal** shows a secure value to an admin, and the reveal is recorded in the audit log. **Hide** masks it again.

**Export** downloads all variables as JSON; secure values are left out. **Import…** loads such a file: it creates new variables, updates existing ones and lists the secure ones you need to enter by hand. Use the pair to copy settings from one server to another.

## 13. Connections

A connection stores how to reach a system once, so tasks only name it. Secret settings (passwords, tokens, URLs with credentials) are encrypted and never shown again.

![The Connections page with test results](manual/img/21-connections.png)

**To create a connection:**

1. Click **New connection**.
2. Choose the **kind**. The form shows the usual settings for that kind, with examples.
3. Give it a **name** (for example `crm-api` or `orders-db`) and a description.
4. Fill in the settings. Use **Add secret setting** for extra secret values such as `headers.Authorization`.
5. Save.

![Creating an HTTP connection](manual/img/22-connection-form.png)

Available kinds: PostgreSQL, MySQL / MariaDB, JDBC (SQL Server, Oracle…), MongoDB, Redis, RabbitMQ, Kafka, HTTP / REST API, SFTP / FTP, SMTP (email), LDAP / Active Directory, ActiveMQ / JMS, SMPP (SMS), LLM endpoint (OpenAI-compatible), AWS / S3-compatible, and *Generic* for any other settings.

![The settings template for a Kafka connection](manual/img/23-connection-templates.png)

**Test** checks that the system can be reached. Where possible it makes a real call: `SELECT 1` for a database, `PING` for Redis, a request to an HTTP API. Otherwise it opens a network connection to the host and port. The result appears next to the connection, for example *PostgreSQL answered* or *the server answered with HTTP 200*.

**Using a connection in a task.** In the task window, choose it in **Connection**; only connections of a matching kind are listed. The task's configuration then only needs what is specific to the call. Settings the task leaves out come from the connection, and nested objects such as `headers` are merged. A relative `url` such as `/orders` is joined to the connection's `base_url`.

```json
{ "connection": "crm-api", "method": "POST", "url": "/orders", "body": "${body}" }
```

The **Used by** column shows which workflows use each connection. A connection that is in use can't be renamed (you get *IN_USE*), so you don't break workflows by accident. Create a new one and switch the tasks over instead.

## 14. API catalog

The catalog holds OpenAPI 3 descriptions of the APIs your workflows call.

![The API catalog with operations and mock data](manual/img/24-catalog.png)

- **Upload OpenAPI file** reads a JSON or YAML file. Uploading a changed file creates a new version, with a check for **breaking changes** that could affect callers:

- removed operations, parameters, responses or response fields;
- parameters or request fields that became required;
- changed types.

An unchanged file says *No changes*.
- Select an API to see its versions and operations: method, path, operation id and summary.
- **Mock data** shows an example response generated from the operation's response schema.

**Calling a catalog API.** Use the **Catalog API call** agent:

```json
{ "catalog": "inventory-api", "operation": "listStock", "params": { "warehouse": "${global.region}" } }
```

| Setting | Meaning |
|---|---|
| `catalog` | The API's id in the catalog. Required. |
| `operation` | The operation id. Required. |
| `version` | A catalog version; the latest by default. |
| `params` | Path and query parameters, by name. |
| `body` | The request body. |
| `base_url`, `headers` | Override the server address or add headers (or use a `connection`). |
| `mock` | `true` returns the generated example response without calling the API. |

## 15. Deployments

![The Deployments page with "What changed?"](manual/img/25-deployments.png)

**To deploy:**

1. Choose the workflow, the version and the environment.
2. Optionally click **What changed?** to compare the version with the one before it: tasks added, removed or changed, and arrows added or removed.
3. Click **Deploy**.

Deploying a version to an environment where the workflow already runs **replaces** it. The old deployment is shown as *superseded*. Deployments are refused when:

- the version has validation errors, or a task names a connection that doesn't exist (`VALIDATION_FAILED`);
- the environment is **prod** and a task has mock data switched on (`MOCKS_IN_PROD`). Switch the mock off, publish and deploy again.

For each **active** deployment:

- **Roll back to vN** redeploys the version that ran before it in that environment.
- **Undeploy** stops the deployment: its trigger stops receiving work. Running executions finish.
- **Camel bundle** shows the Apache Camel route files generated for this deployment, with their hash. Operators use them to run the same integration on the Camel runtime.

![The generated Camel bundle](manual/img/26-camel-bundle.png)

**Environments and variables.** The same version can run in dev, test and prod at once. Each deployment uses its environment's variable values, so keep URLs and credentials that differ per environment in [environment variables or connections](#12-variables-and-secrets), not in the workflow itself.

## 16. Administration and roles

### Connectors

**Admin → Connectors** lists every agent on this server by category, with its type id and description. *available* marks agents that run today; agents marked *camel* run on the Camel runtime. Use **Filter connectors** to search.

![The connector list](manual/img/27-admin-connectors.png)

### Audit log

**Admin → Audit log** records who did what and when:

- publishing and restoring versions, deploying and undeploying;
- creating, changing, deleting and importing variables and connections, and testing connections;
- uploading to the API catalog;
- revealing a secret;
- resuming or erasing executions.

Saving a draft is not recorded; publish to leave a trace.

![The audit log](manual/img/28-admin-audit.png)

### Roles

When the server uses tokens or single sign-on, each user has one of three roles:

| Role | Can |
|---|---|
| **viewer** | See everything except secret values: workflows, executions, variables, deployments. Run *Validate*. |
| **editor** | Everything a viewer can, plus create and change workflows, variables, connections and catalog entries, publish, and run workflows. |
| **admin** | Everything an editor can, plus deploy and undeploy, reveal secrets, read the audit log and delete executions. |

An action your role doesn't allow is refused with *this action needs the editor role* (or *admin role*).

## 17. Keyboard shortcuts

| Keys | Where | Action |
|---|---|---|
| Ctrl+K / ⌘K | Anywhere | Open or close the command palette |
| ↑ ↓, Enter | Command palette, autocomplete | Move, choose |
| Ctrl+S | Designer (also while typing) | Save |
| Ctrl+Z | Designer | Undo |
| Ctrl+Y or Ctrl+Shift+Z | Designer | Redo |
| Ctrl+C, Ctrl+V | Designer | Copy and paste the selected task |
| Delete or Backspace | Designer | Delete the selected task or arrow |
| Double-click a task | Designer | Open its window |
| Double-click an arrow | Designer | Edit its label |
| Esc | Designer | Close the open windows (the mapper first) |
| Tab or Enter | Autocomplete | Insert the suggestion |
| Esc | Autocomplete, mapper | Close the suggestions, drop the picked field |

## 18. Troubleshooting

| Message | What it means | What to do |
|---|---|---|
| `VALIDATION_FAILED` | The workflow has errors (red **!** badges), or a task names a connection that doesn't exist. | Click **Validate** and fix the listed issues. |
| `CONFIG_ERROR: unresolved reference: ${…}` | An expression points at a property, variable, secret or field that has no value when the task runs. | Create the variable, check the spelling and the task id, or add a default: `${prop.x \| 'none'}`. |
| `INPUT_SCHEMA` / `OUTPUT_SCHEMA: n violation(s)` | The data doesn't match the task's schema. The message names the fields. | Fix the sender or the mapping, or relax the schema. |
| `TIMEOUT: task exceeded n ms` | The remote system was too slow. | Raise **Timeout**, add retries, or check the remote system. |
| `CIRCUIT_OPEN` | The task failed too often and is pausing. | Fix the remote problem; the circuit closes after the cool-down. |
| `LOOP_LIMIT` | A loop has more elements than `max_iterations`, or a while/until loop didn't stop. | Raise `max_iterations` or fix the condition. |
| `SUBFLOW_NOT_FOUND`, `SUBFLOW_DEPTH` | The called workflow doesn't exist, or calls are nested more than 8 deep. | Check the name; avoid workflows that call themselves. |
| `MOCKS_IN_PROD` | Mock data can't be used in production. | Switch off the tasks' mock data, publish and deploy again. |
| *Someone else saved this workflow after you opened it* | Two people edited the same workflow. | OK keeps yours; Cancel loads theirs. |
| `IN_USE` | A connection that workflows use can't be renamed. | Create a new connection and switch the tasks to it. |
| `401` on a webhook | The secret, signature or bearer token is wrong or missing. | Check the caller's `X-Webhook-Secret`, signature or token. |
| `404 webhook route` | No **active** deployment has a webhook with that path and method. | Deploy the workflow; check `path` and `method`. |
| `429 OVERLOADED` | The server is running its maximum number of executions. | The caller should retry after a second. |
| *This server requires an API token* | The server is protected. | Ask your administrator for a token. |
| *this action needs the admin role* | Your role doesn't allow this action. | Ask an admin. |

The execution log is the best place to start: click the failed task, read its **Input** (what it actually received, after expressions) and the error in the **Log**.

## 19. Glossary

| Term | Meaning |
|---|---|
| Agent | A building block, one type of task, such as `http.request` or `data.map`. |
| Body | The JSON data passed from task to task. |
| Catalog | The stored OpenAPI descriptions of the APIs you call. |
| Connection | Named, shared settings for reaching a system. |
| Container | A task that runs other tasks: loop, split, parallel, try. |
| Deployment | One version of a workflow running in one environment. |
| Draft | The editable, unpublished state of a workflow (shown as v0 when run). |
| Environment | dev, test or prod: where a deployment runs, and which variable values it uses. |
| Execution | One run of a workflow, with all its data and log. |
| Expression | A `${…}` placeholder or a `{{ … }}` JavaScript snippet in a setting. |
| Lane | Part of a try container: try, catch or finally. |
| Mock data | A stand-in result a task returns during tests instead of running. |
| Property | A named value that lives for one execution (`${prop.name}`). |
| Trigger | The first task, which decides how executions start. |
| Variable | A named value managed outside executions: global, environment, workflow or secure. |
| Version | An immutable, numbered snapshot of a workflow, made by Publish. |

---

## Appendix A: agent reference

This list is generated from the server's agent catalog. *Required* settings must be present (directly or through a connection) for the workflow to be valid. Any setting can also hold an expression. For connector agents, most settings can come from a [connection](#13-connections). **Admin → Connectors** shows the same list for your server.

### Triggers

#### Database poll (`trigger.db`)

One execution per new row of a PostgreSQL query (url, query, cursor_column, poll_ms).

Settings: see [Triggers](#7-triggers).

#### File watcher (`trigger.file`)

One execution per file appearing in a folder (dir, pattern, poll_ms, after: delete|move).

Settings: see [Triggers](#7-triggers).

#### Kafka consumer (`trigger.kafka`)

One execution per record (brokers, topic, partition, from: latest|earliest, poll_ms).

Settings: see [Triggers](#7-triggers).

#### Manual (`trigger.manual`)

Run from the UI or API.

Settings: see [Triggers](#7-triggers).

#### RabbitMQ consumer (`trigger.rabbit`)

One execution per message taken from a queue (url, queue, poll_ms).

Settings: see [Triggers](#7-triggers).

#### Schedule (`trigger.schedule`)

Cron or interval.

Settings: see [Triggers](#7-triggers).

#### Webhook (`trigger.webhook`)

HTTP endpoint that starts the workflow.

Settings: see [Triggers](#7-triggers).

#### Workflow event (`trigger.wf`)

Started by another workflow.

Settings: see [Triggers](#7-triggers).


### Flow control

#### Call workflow (`flow.subflow`)

Run another workflow (workflow: id or name, version, wait: true|false, body) and use its result.

Settings: see [Flow control](#8-flow-control).

#### Decision (`flow.decision`)

Branch on a condition (edge labels true/false).

Settings: see [Flow control](#8-flow-control).

#### Delay (`flow.delay`)

Wait before continuing.

| Setting | Type | Required |
|---|---|---|
| `ms` | integer |  |

#### Loop (`flow.loop`)

For-each over `items` (or the body array), or `while` / `until` a JavaScript condition on `body`; max_iterations guard.

Settings: see [Flow control](#8-flow-control).

#### Parallel (`flow.parallel`)

Run branches concurrently.

Settings: see [Flow control](#8-flow-control).

#### Respond (`flow.respond`)

Return a response to the caller of a sync workflow.

| Setting | Type | Required |
|---|---|---|
| `status` | any |  |
| `body` | any |  |
| `headers` | object |  |

#### Split / aggregate (`flow.split`)

Children run per item, 8 at a time by default (concurrency); results combined by `aggregate`: collect, merge, concat, count, first, last.

Settings: see [Flow control](#8-flow-control).

#### Try / Catch (`flow.try`)

Lanes: try, catch, finally.

Settings: see [Flow control](#8-flow-control).


### Data

#### Filter (`data.filter`)

Keep array elements matching a condition (`item`).

| Setting | Type | Required |
|---|---|---|
| `condition` | string | yes |

#### Format (⇄ JSON) (`data.format`)

Translate XML, CSV, YAML, SOAP, form, text ⇄ JSON.

| Setting | Type | Required |
|---|---|---|
| `direction` | `to_json` \| `from_json` | yes |
| `format` | `xml` \| `csv` \| `yaml` \| `soap` \| `form` \| `text` \| `json` | yes |
| `array_hints` | array of string |  |
| `strip_namespaces` | boolean |  |
| `root` | string |  |
| `delimiter` | string |  |
| `infer_types` | boolean |  |

#### Map (`data.map`)

Build a new body from resolved expressions.

| Setting | Type | Required |
|---|---|---|
| `mapping` | object |  |
| `mode` | `replace` \| `merge` |  |

#### Script (JavaScript) (`data.script`)

Custom logic in a sandboxed script.

| Setting | Type | Required |
|---|---|---|
| `script` | string | yes |
| `language` | `javascript` |  |

#### Set property / variable (`data.setprop`)

Store a value in the execution property bag.

| Setting | Type | Required |
|---|---|---|
| `name` | string | yes |
| `value` | any |  |

#### Transform (JSONata) (`data.transform`)

Reshape the body with a JSONata expression.

| Setting | Type | Required |
|---|---|---|
| `expression` | string | yes |

#### Validate (`data.validate`)

Validate the body against a JSON Schema.

| Setting | Type | Required |
|---|---|---|
| `schema` | object | yes |


### API calls

#### Catalog API call (`api.catalog`)

Call an operation of an API from the catalog.

| Setting | Type | Required |
|---|---|---|
| `catalog` | string | yes |
| `version` | string |  |
| `operation` | string | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `headers` | object |  |
| `mock` | boolean |  |

#### HTTP/S API call (`api.http`)

REST call with method, headers, query and body.

| Setting | Type | Required |
|---|---|---|
| `method` | `GET` \| `POST` \| `PUT` \| `PATCH` \| `DELETE` |  |
| `url` | string | yes |
| `headers` | object |  |
| `query` | object |  |
| `body` | any |  |
| `timeout_ms` | integer |  |
| `secret` | string |  |

#### HTTP/S request (`http.request`)

Direct HTTP call, no catalog.

| Setting | Type | Required |
|---|---|---|
| `method` | `GET` \| `POST` \| `PUT` \| `PATCH` \| `DELETE` |  |
| `url` | string | yes |
| `headers` | object |  |
| `query` | object |  |
| `body` | any |  |
| `timeout_ms` | integer |  |
| `secret` | string |  |


### Connectors

#### ActiveMQ / JMS (`jms`)

Send to and receive from queues and topics (STOMP).

| Setting | Type | Required |
|---|---|---|
| `host` | string | yes |
| `port` | integer |  |
| `username` | string |  |
| `password` | string |  |
| `operation` | `send` \| `receive` | yes |
| `destination` | string | yes |
| `message` | any |  |
| `headers` | object |  |
| `max` | integer |  |
| `wait_ms` | integer |  |

#### Asterisk (ARI) (`asterisk`)

Originate and control calls through the Asterisk REST Interface.

| Setting | Type | Required |
|---|---|---|
| `operation` | `originate` \| `list_channels` \| `hangup` \| `play` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### AWS (`aws`)

S3, SQS and SNS with SigV4 signing (also MinIO / LocalStack).

| Setting | Type | Required |
|---|---|---|
| `operation` | `s3_get` \| `s3_put` \| `s3_delete` \| `s3_list` \| `sqs_send` \| `sns_publish` | yes |
| `region` | string |  |
| `endpoint` | string |  |
| `access_key` | string | yes |
| `secret_key` | string | yes |
| `session_token` | string |  |
| `bucket` | string |  |
| `key` | string |  |
| `prefix` | string |  |
| `body` | any |  |
| `content_type` | string |  |
| `queue_url` | string |  |
| `topic_arn` | string |  |
| `message` | string |  |

#### Azure (`azure`)

Blob storage and Service Bus REST (SAS or bearer token).

| Setting | Type | Required |
|---|---|---|
| `operation` | `blob_get` \| `blob_put` \| `servicebus_send` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### Elasticsearch (`elastic`)

Index, get, search and delete documents.

| Setting | Type | Required |
|---|---|---|
| `operation` | `index` \| `index_auto_id` \| `get` \| `search` \| `delete` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### Google Cloud (`gcp`)

Pub/Sub publish, Cloud Storage objects and BigQuery queries (OAuth token).

| Setting | Type | Required |
|---|---|---|
| `operation` | `pubsub_publish` \| `storage_get` \| `bigquery_query` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### GraphQL (`graphql`)

Run a GraphQL query or mutation.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `query` | string | yes |
| `variables` | object |  |
| `operation_name` | string |  |
| `headers` | object |  |

#### gRPC (`grpc`)

Call a unary gRPC method with JSON request and response.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `method` | string | yes |
| `request` | any |  |
| `metadata` | object |  |
| `descriptor_set` | string |  |
| `ca_cert` | string |  |
| `timeout_ms` | integer |  |

#### JDBC (`db.jdbc`)

Run a SQL statement through a JDBC-style URL (PostgreSQL, MySQL, MariaDB, SQLite).

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `query` | string | yes |
| `params` | array |  |
| `max_rows` | integer |  |

#### Kafka (REST proxy) (`kafka`)

Produce records through a Confluent-compatible REST proxy.

| Setting | Type | Required |
|---|---|---|
| `operation` | `produce` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### Kafka consume (`kafka.consume`)

Read a batch of records from a partition.

| Setting | Type | Required |
|---|---|---|
| `brokers` | string | yes |
| `topic` | string | yes |
| `partition` | integer |  |
| `offset` | any |  |
| `max_records` | integer |  |
| `wait_ms` | integer |  |

#### Kafka produce (`kafka.produce`)

Publish a record to a topic.

| Setting | Type | Required |
|---|---|---|
| `brokers` | string | yes |
| `topic` | string | yes |
| `key` | string |  |
| `value` | any |  |
| `headers` | object |  |
| `partition` | integer |  |
| `create_topic` | boolean |  |
| `tls` | boolean |  |
| `ca_cert` | string |  |
| `sasl_username` | string |  |
| `sasl_password` | string |  |
| `sasl_mechanism` | `PLAIN` \| `SCRAM-SHA-256` \| `SCRAM-SHA-512` |  |

#### Keycloak (`keycloak`)

Admin REST: users and tokens.

| Setting | Type | Required |
|---|---|---|
| `operation` | `get_token` \| `list_users` \| `get_user` \| `create_user` \| `delete_user` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### LDAP (`ldap`)

Search and modify directory entries, or verify a user's password.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `bind_dn` | string |  |
| `password` | string |  |
| `operation` | `search` \| `add` \| `modify` \| `delete` \| `authenticate` | yes |
| `base` | string |  |
| `filter` | string |  |
| `scope` | `base` \| `one` \| `sub` |  |
| `attributes` | array |  |
| `limit` | integer |  |
| `dn` | string |  |
| `entry` | object |  |
| `changes` | object |  |
| `user_dn` | string |  |
| `user_password` | string |  |

#### MongoDB (`mongo`)

Query and modify MongoDB collections.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `database` | string | yes |
| `collection` | string | yes |
| `operation` | `find` \| `find_one` \| `insert_one` \| `insert_many` \| `update_many` \| `delete_many` \| `count` \| `aggregate` | yes |
| `filter` | object |  |
| `document` | object |  |
| `documents` | array |  |
| `update` | object |  |
| `pipeline` | array |  |
| `sort` | object |  |
| `limit` | integer |  |
| `upsert` | boolean |  |

#### MySQL / MariaDB (`db.mysql`)

Run a SQL statement with bound parameters.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `query` | string | yes |
| `params` | array |  |
| `max_rows` | integer |  |

#### Neo4j (`neo4j`)

Run Cypher through the HTTP transactional endpoint.

| Setting | Type | Required |
|---|---|---|
| `operation` | `cypher` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### PostgreSQL (`db.postgres`)

Run a SQL statement with bound parameters.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `query` | string | yes |
| `params` | array |  |

#### RabbitMQ get (`rabbit.get`)

Take one message from a queue (null body when empty).

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `queue` | string | yes |

#### RabbitMQ publish (`rabbit.publish`)

Publish a message to an exchange or queue.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `exchange` | string |  |
| `routing_key` | string |  |
| `message` | any |  |
| `declare_queue` | boolean |  |
| `persistent` | boolean |  |

#### Reactive stream (SSE) (`reactive`)

Collect events from a Server-Sent Events stream.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `headers` | object |  |
| `max_events` | integer |  |
| `max_wait_ms` | integer |  |
| `event` | string |  |

#### Redis (`redis`)

Run a Redis command (GET, SET, HGETALL, LPUSH, PUBLISH, …).

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `command` | string | yes |
| `args` | array |  |

#### Send email (`email.send`)

Send a message over SMTP.

| Setting | Type | Required |
|---|---|---|
| `host` | string | yes |
| `port` | integer |  |
| `tls` | `none` \| `starttls` \| `tls` |  |
| `username` | string |  |
| `password` | string |  |
| `from` | string | yes |
| `to` | any | yes |
| `cc` | any |  |
| `bcc` | any |  |
| `reply_to` | string |  |
| `subject` | string | yes |
| `text` | string |  |
| `html` | string |  |

#### ServiceNow (`servicenow`)

Table API: create, read and query records.

| Setting | Type | Required |
|---|---|---|
| `operation` | `create_record` \| `get_record` \| `query` \| `update_record` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### SFTP (`ftp`)

List, read, write, delete and rename files over SFTP.

| Setting | Type | Required |
|---|---|---|
| `protocol` | `sftp` \| `ftp` \| `ftps` |  |
| `host` | string | yes |
| `port` | integer |  |
| `username` | string | yes |
| `password` | string |  |
| `private_key` | string |  |
| `host_key` | string |  |
| `operation` | `list` \| `read` \| `write` \| `delete` \| `rename` \| `stat` | yes |
| `path` | string |  |
| `to` | string |  |
| `content` | any |  |
| `encoding` | `utf8` \| `base64` |  |

#### SMPP (SMS) (`smpp`)

Send an SMS through an SMSC.

| Setting | Type | Required |
|---|---|---|
| `host` | string | yes |
| `port` | integer |  |
| `system_id` | string | yes |
| `password` | string | yes |
| `system_type` | string |  |
| `from` | string |  |
| `to` | string | yes |
| `text` | string | yes |
| `delivery_receipt` | boolean |  |

#### SOAP (`soap`)

Call a SOAP endpoint; the response is converted to JSON.

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `action` | string |  |
| `envelope` | string | yes |
| `version` | `1.1` \| `1.2` |  |
| `headers` | object |  |

#### Stripe (`stripe`)

Customers, payment intents and charges.

| Setting | Type | Required |
|---|---|---|
| `operation` | `create_customer` \| `retrieve_customer` \| `create_payment_intent` \| `retrieve_payment_intent` \| `list_charges` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### Webhook (outbound) (`webhook.out`)

Signed POST to a URL.

| Setting | Type | Required |
|---|---|---|
| `method` | `GET` \| `POST` \| `PUT` \| `PATCH` \| `DELETE` |  |
| `url` | string | yes |
| `headers` | object |  |
| `query` | object |  |
| `body` | any |  |
| `timeout_ms` | integer |  |
| `secret` | string |  |

#### WhatsApp (`whatsapp`)

Send messages with the WhatsApp Cloud API.

| Setting | Type | Required |
|---|---|---|
| `operation` | `send_message` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### X / Twitter DM (`xdm`)

Send and read direct messages (X API v2, bearer token).

| Setting | Type | Required |
|---|---|---|
| `operation` | `send_dm` \| `list_events` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |

#### Zendesk (`zendesk`)

Create, read and search tickets.

| Setting | Type | Required |
|---|---|---|
| `operation` | `create_ticket` \| `get_ticket` \| `update_ticket` \| `search` | yes |
| `params` | object |  |
| `body` | any |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `token` | string |  |
| `username` | string |  |
| `password` | string |  |
| `email` | string |  |
| `subdomain` | string |  |
| `instance` | string |  |


### AI & Agents

#### AI Agent (tools) (`ai.agent`)

LLM that plans and calls other agents as tools.

| Setting | Type | Required |
|---|---|---|
| `base_url` | string |  |
| `model` | string | yes |
| `system` | string |  |
| `goal` | string | yes |
| `max_steps` | integer |  |
| `api_key` | string |  |
| `tools` | array of object |  |

#### Embeddings (`ai.embed`)

Text → vector (OpenAI-compatible).

| Setting | Type | Required |
|---|---|---|
| `base_url` | string |  |
| `model` | string | yes |
| `input` | any | yes |

#### LLM prompt (`ai.llm`)

Chat completion on a local or hosted OpenAI-compatible model.

| Setting | Type | Required |
|---|---|---|
| `base_url` | string |  |
| `model` | string | yes |
| `system` | string |  |
| `prompt` | string | yes |
| `temperature` | number |  |
| `api_key` | string |  |
| `json_mode` | boolean |  |

#### PGVector (`pgvector`)

Store and search embeddings in PostgreSQL (cosine similarity).

| Setting | Type | Required |
|---|---|---|
| `url` | string | yes |
| `table` | string | yes |
| `operation` | `upsert` \| `search` | yes |
| `embedding` | array | yes |
| `id` | string |  |
| `content` | string |  |
| `metadata` | object |  |
| `top_k` | integer |  |
| `filter` | object |  |

#### RAG (`ai.rag`)

Ingest documents and answer questions from them (pgvector + LLM).

| Setting | Type | Required |
|---|---|---|
| `operation` | `ingest` \| `ask` | yes |
| `url` | string | yes |
| `table` | string | yes |
| `embed_model` | string | yes |
| `model` | string |  |
| `base_url` | string |  |
| `api_key` | string |  |
| `id` | string |  |
| `content` | string |  |
| `metadata` | object |  |
| `question` | string |  |
| `top_k` | integer |  |
| `filter` | object |  |
| `system` | string |  |


### Mock & Test

#### Assert (`mock.assert`)

Fail when a condition is false.

| Setting | Type | Required |
|---|---|---|
| `condition` | string | yes |
| `message` | string |  |

#### Mock source (`mock.source`)

Emit fixed data.

| Setting | Type | Required |
|---|---|---|
| `data` | any |  |

