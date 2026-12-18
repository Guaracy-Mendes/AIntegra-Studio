//! The executor: walks the workflow graph, runs every task as an agent, records consolidated task
//! runs and emits ordered events.
use crate::events::EventHub;
use crate::model::{is_side, Edge, Node, Workflow};
use crate::store::*;
use aintegra_agent_sdk::{AgentCtx, LogSink, Registry, ToolRunner};
use aintegra_core::{
    expr::{ExprCtx, Interp, Report},
    mask::Masker,
    new_id, script::ScriptRuntime, AgentError, Envelope, ErrorShape, EventKind, Level,
};
use chrono::Utc;
use futures::future::BoxFuture;
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};
use tokio::sync::watch;

const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_STEPS: usize = 10_000;

pub struct RunRequest {
    pub workflow: Workflow,
    pub version: u32,
    pub env: String,
    pub trigger: String,
    pub body: Value,
    pub headers: Map<String, Value>,
    pub use_mocks: bool,
    pub vars: Value,
    pub globals: Value,
    /// Resolved secret values by name (never persisted, masked everywhere).
    pub secrets: HashMap<String, String>,
    pub correlation_id: Option<String>,
    /// Continue from a checkpoint (see `RunStore::checkpoint`) instead of starting at the trigger.
    pub resume_from: Option<Value>,
}

impl RunRequest {
    pub fn new(workflow: Workflow, body: Value) -> Self {
        Self { workflow, version: 1, env: "dev".into(), trigger: "manual".into(), body, headers: Map::new(), use_mocks: false,
               vars: json!({}), globals: json!({}), secrets: HashMap::new(), correlation_id: None, resume_from: None }
    }
}

/// Saved after the trigger and after every top-level task: where to continue and with what. Kept for failed and
/// cancelled executions (re-run from the failed task) and for running ones (crash recovery); dropped on success.
#[derive(serde::Serialize, serde::Deserialize)]
struct Checkpoint {
    next: Option<String>,
    env: Envelope,
    #[serde(default)] props: Map<String, Value>,
    #[serde(default)] outputs: Map<String, Value>,
    #[serde(default)] response: Option<(Value, Value)>,
}

#[derive(Debug, Clone)]
pub struct ExecutionOutcome {
    pub execution_id: String,
    pub status: ExecStatus,
    /// Body of the `flow.respond` task if one ran, otherwise the final body.
    pub output: Value,
    /// `{status, headers}` from the respond task, when present.
    pub http: Option<Value>,
    pub error: Option<ErrorShape>,
}

pub struct Started {
    pub execution_id: String,
    pub handle: tokio::task::JoinHandle<ExecutionOutcome>,
}

/// Builds the run request for a workflow called by `flow.subflow` (the API layer knows where workflows,
/// versions and variables live; the engine does not).
pub trait SubflowLoader: Send + Sync {
    /// `workflow` is an id or a name; `version` None means the latest published version, else the draft.
    fn request(&self, workflow: &str, version: Option<u32>, env: &str, body: Value, headers: Map<String, Value>) -> Result<RunRequest, String>;
}

const MAX_SUBFLOW_DEPTH: u64 = 8;

#[derive(Clone)]
pub struct Engine {
    pub registry: Arc<Registry>,
    pub script: Arc<dyn ScriptRuntime>,
    pub hub: Arc<EventHub>,
    pub store: Arc<RunStore>,
    cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    loader: Arc<RwLock<Option<Arc<dyn SubflowLoader>>>>,
    /// workflow/node → (consecutive failures, open until)
    circuits: Arc<Mutex<HashMap<String, (u32, Option<Instant>)>>>,
}

struct State {
    exec_id: String,
    env_name: String,
    wf: Workflow,
    edges: Vec<Edge>,
    use_mocks: bool,
    vars: Value,
    globals: Value,
    secrets: Value,
    headers: Value,
    props: Mutex<Map<String, Value>>,
    outputs: Mutex<Map<String, Value>>,
    masker: Arc<RwLock<Masker>>,
    response: Mutex<Option<(Value, Value)>>,
    started: Instant,
    /// Milliseconds already spent before this process took over (resumed executions).
    base_ms: u64,
    cancel: watch::Receiver<bool>,
}

impl State {
    fn elapsed_ms(&self) -> u64 { self.base_ms + self.started.elapsed().as_millis() as u64 }
}

/// Position inside the tree: parent task run, loop iteration and scope variables.
#[derive(Clone, Default)]
struct Cx { parent: Option<String>, iteration: Option<usize>, scope: Value }

struct Sink { hub: Arc<EventHub>, exec: String, run: String, task: String, masker: Arc<RwLock<Masker>> }
impl LogSink for Sink {
    fn log(&self, level: Level, message: String) {
        let m = self.masker.read().unwrap().mask_str(&message);
        self.hub.append(&self.exec, Some(self.run.clone()), Some(self.task.clone()), level, EventKind::TaskLog, json!({"message": m}));
    }
}

type Res = Result<Envelope, ErrorShape>;

fn shape(code: &str, msg: impl Into<String>, task: &str) -> ErrorShape { AgentError::new(code, msg).into_shape(Some(task.to_string())) }

/// The truth rule used by decisions and loop conditions: empty, zero, `false`, `no` and `null` are false.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b, Value::Null => false,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !matches!(s.trim().to_ascii_lowercase().as_str(), "" | "false" | "0" | "no" | "null"),
        Value::Array(a) => !a.is_empty(), Value::Object(_) => true,
    }
}

/// `$.a.b[0]` path on a JSON value.
pub fn json_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let p = path.trim().trim_start_matches('$').trim_start_matches('.');
    let mut cur = v;
    if p.is_empty() { return Some(cur); }
    for seg in p.split('.') {
        let (name, idxs) = match seg.find('[') { Some(i) => (&seg[..i], &seg[i..]), None => (seg, "") };
        if !name.is_empty() { cur = cur.get(name)?; }
        for part in idxs.split('[').filter(|s| !s.is_empty()) { cur = cur.get(part.trim_end_matches(']').parse::<usize>().ok()?)?; }
    }
    Some(cur)
}

impl Engine {
    pub fn new(registry: Arc<Registry>, script: Arc<dyn ScriptRuntime>) -> Self {
        Self { registry, script, hub: Arc::new(EventHub::new()), store: Arc::new(RunStore::new()), cancels: Default::default(), loader: Default::default(), circuits: Default::default() }
    }

    /// Enables `flow.subflow`.
    pub fn set_loader(&self, l: Arc<dyn SubflowLoader>) { *self.loader.write().unwrap() = Some(l); }

    /// Delete finished executions older than `max_age` (memory and, through `Persist`, the database).
    pub fn purge_older_than(&self, max_age: Duration) -> usize {
        let cutoff = Utc::now() - chrono::Duration::from_std(max_age).unwrap_or_else(|_| chrono::Duration::days(36500));
        let ids = self.store.purge_finished_before(cutoff);
        for id in &ids { self.hub.remove(id); }
        ids.len()
    }

    /// Erase a finished execution everywhere (memory, events, database). `Err` when it is still running.
    pub fn erase(&self, id: &str) -> Result<bool, ()> { let r = self.store.remove_finished(id)?; if r { self.hub.remove(id); } Ok(r) }

    /// Request cancellation; running tasks are aborted at the next await point.
    pub fn cancel(&self, execution_id: &str) -> bool {
        self.cancels.lock().unwrap().get(execution_id).map(|tx| tx.send(true).is_ok()).unwrap_or(false)
    }

    /// Run to completion. Requires the multi-thread tokio runtime (inline `{{ }}` scripts block in place).
    pub async fn run(&self, req: RunRequest) -> ExecutionOutcome {
        let s = self.start(req);
        s.handle.await.unwrap_or_else(|e| ExecutionOutcome { execution_id: s.execution_id, status: ExecStatus::Failed, output: Value::Null, http: None,
            error: Some(ErrorShape { code: "ENGINE_PANIC".into(), message: e.to_string(), details: Value::Null, retryable: false, task_id: None, cause: vec![] }) })
    }

    /// Create the execution record, spawn the run and return immediately.
    /// Executions currently in flight.
    pub fn running(&self) -> usize { self.cancels.lock().unwrap().len() }

    pub fn start(&self, req: RunRequest) -> Started { self.start_with(req, None) }

    /// Continue an execution that was interrupted (server crash or restart) under its own id, from `req.resume_from`.
    pub fn resume(&self, execution_id: &str, req: RunRequest) -> Started { self.start_with(req, Some(execution_id.to_string())) }

    fn start_with(&self, req: RunRequest, existing: Option<String>) -> Started {
        let exec_id = existing.clone().unwrap_or_else(|| new_id("exec"));
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().unwrap().insert(exec_id.clone(), tx);
        let mut masker = Masker::new();
        masker.extend(req.secrets.values().cloned());
        let (corr, base_ms, name) = match existing.as_ref().and_then(|id| self.store.get_exec(id)) {
            Some(prev) => {
                self.store.update_exec(&exec_id, |e| { e.status = ExecStatus::Running; e.ended_at = None; e.duration_ms = None; e.output = None; e.error = None; });
                self.hub.reopen(&exec_id);
                (prev.correlation_id.clone(), (Utc::now() - prev.started_at).num_milliseconds().max(0) as u64, prev.workflow_name)
            }
            None => {
                let corr = req.correlation_id.clone().unwrap_or_else(|| new_id("corr"));
                let exe = Execution {
                    id: exec_id.clone(), workflow_id: req.workflow.id.clone(), workflow_name: req.workflow.name.clone(), version: req.version, env: req.env.clone(),
                    trigger: req.trigger.clone(), status: ExecStatus::Running,
                    mode: match req.workflow.mode { crate::model::Mode::Sync => "sync", _ => "async" }.into(),
                    correlation_id: corr.clone(), uses_mocks: req.use_mocks, started_at: Utc::now(), ended_at: None, duration_ms: None,
                    input: masker.mask_value(&req.body), output: None, error: None,
                };
                self.store.put_exec(exe.clone());
                (corr, 0, exe.workflow_name)
            }
        };
        self.hub.publish_exec(json!({"id": exec_id, "status": "running", "workflow": name}));
        let me = self.clone();
        let id2 = exec_id.clone();
        let handle = tokio::spawn(async move { me.drive(id2, req, masker, corr, rx, base_ms).await });
        Started { execution_id: exec_id, handle }
    }

    /// Saves where the top-level walk stands, so the execution can continue from here after a crash or a failure.
    fn checkpoint(&self, st: &State, next: Option<String>, env: &Envelope) {
        let cp = Checkpoint { next, env: env.clone(), props: st.props.lock().unwrap().clone(), outputs: st.outputs.lock().unwrap().clone(), response: st.response.lock().unwrap().clone() };
        if let Ok(v) = serde_json::to_value(&cp) { self.store.save_checkpoint(&st.exec_id, v); }
    }

    async fn drive(self, exec_id: String, req: RunRequest, masker: Masker, corr: String, cancel: watch::Receiver<bool>, base_ms: u64) -> ExecutionOutcome {
        let edges = req.workflow.scoped_edges();
        let secrets: Map<String, Value> = req.secrets.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
        let cp: Option<Checkpoint> = req.resume_from.as_ref().and_then(|v| serde_json::from_value(v.clone()).ok());
        let (props, outputs, response) = match &cp {
            Some(c) => (c.props.clone(), c.outputs.clone(), c.response.clone()),
            None => (req.workflow.properties.clone(), Map::new(), None),
        };
        let st = Arc::new(State {
            exec_id: exec_id.clone(), env_name: req.env.clone(), edges, use_mocks: req.use_mocks, vars: req.vars.clone(), globals: req.globals.clone(), secrets: Value::Object(secrets),
            headers: Value::Object(req.headers.clone()), props: Mutex::new(props), outputs: Mutex::new(outputs),
            masker: Arc::new(RwLock::new(masker)), response: Mutex::new(response), started: Instant::now(), base_ms, cancel, wf: req.workflow.clone(),
        });
        let root = req.workflow.root_scope();
        let (input, start) = match cp {
            Some(c) => { let mut e = c.env; e.execution_id = exec_id.clone(); (e, c.next) }
            None => {
                let mut input = Envelope::new(&exec_id, req.body.clone());
                input.correlation_id = Some(corr);
                input.headers = req.headers.clone();
                input.properties = req.workflow.properties.clone();
                (input, st.wf.entry(&root, &st.edges))
            }
        };
        let resumed = req.resume_from.is_some();
        self.hub.append(&exec_id, None, None, Level::Info, EventKind::ExecutionStarted,
            json!({"workflow": req.workflow.name, "version": req.version, "trigger": req.trigger, "env": req.env, "mocks": req.use_mocks, "resumed_at": if resumed { json!(start) } else { Value::Null }}));
        self.checkpoint(&st, start.clone(), &input);
        let result = match start {
            Some(entry) => self.clone().walk(st.clone(), root, Some(entry), input, Cx { scope: json!({}), ..Default::default() }).await,
            // everything had already run when the checkpoint was taken
            None if resumed => Ok(input),
            None => Err(shape("NO_ENTRY", "workflow has no entry node", "")),
        };
        let cancelled = *st.cancel.borrow();
        let (status, err, final_body) = match result {
            Ok(env) => (ExecStatus::Succeeded, None, env.body),
            Err(e) if cancelled || e.code == "CANCELLED" => (ExecStatus::Cancelled, Some(e), Value::Null),
            Err(e) => (ExecStatus::Failed, Some(e), Value::Null),
        };
        let resp = st.response.lock().unwrap().clone();
        let (output, http) = match resp { Some((b, h)) => (b, Some(h)), None => (final_body, None) };
        let output = st.masker.read().unwrap().mask_value(&output);
        let dur = st.elapsed_ms();
        if status == ExecStatus::Succeeded { self.store.drop_checkpoint(&exec_id); }
        let st_name = match status { ExecStatus::Succeeded => "succeeded", ExecStatus::Failed => "failed", _ => "cancelled" };
        self.hub.append(&exec_id, None, None, if err.is_some() { Level::Error } else { Level::Info }, EventKind::ExecutionFinished,
            json!({"status": st_name, "duration_ms": dur, "error": err}));
        self.store.update_exec(&exec_id, |e| { e.status = status; e.ended_at = Some(Utc::now()); e.duration_ms = Some(dur); e.output = Some(output.clone()); e.error = err.clone(); });
        self.hub.publish_exec(json!({"id": exec_id, "status": st_name, "duration_ms": dur, "workflow": req.workflow.name}));
        self.cancels.lock().unwrap().remove(&exec_id);
        ExecutionOutcome { execution_id: exec_id, status, output, http, error: err }
    }

    fn walk(self, st: Arc<State>, scope: Vec<String>, start: Option<String>, env: Envelope, cx: Cx) -> BoxFuture<'static, Res> {
        Box::pin(async move {
            let mut cur = start;
            let mut env = env;
            let mut steps = 0;
            while let Some(id) = cur.take() {
                steps += 1;
                if steps > MAX_STEPS { return Err(shape("LOOP_GUARD", "too many steps in one scope (cycle?)", &id)); }
                let node = st.wf.node(&id).cloned().ok_or_else(|| shape("NO_NODE", format!("unknown node {id}"), &id))?;
                let (out, decision) = self.clone().run_node(st.clone(), &node, env, cx.clone()).await?;
                env = out;
                let outgoing: Vec<&Edge> = st.edges.iter().filter(|e| e.from == id && scope.contains(&e.to) && !is_side(e)).collect();
                cur = match decision {
                    Some(b) => {
                        let want: &[&str] = if b { &["true", "yes", "y"] } else { &["false", "no", "n", "else"] };
                        outgoing.iter().find(|e| e.label.as_deref().map(|l| want.contains(&l.to_ascii_lowercase().as_str())).unwrap_or(false)).map(|e| e.to.clone())
                    }
                    None => outgoing.first().map(|e| e.to.clone()),
                };
                if cx.parent.is_none() { self.checkpoint(&st, cur.clone(), &env); }
            }
            Ok(env)
        })
    }

    fn expr_ctx(&self, st: &State, env: &Envelope, cx: &Cx) -> ExprCtx {
        let mut props = st.props.lock().unwrap().clone();
        for (k, v) in &env.properties { props.insert(k.clone(), v.clone()); }
        ExprCtx { props: Value::Object(props), vars: st.vars.clone(), globals: st.globals.clone(), secrets: st.secrets.clone(), body: env.body.clone(),
                  headers: Value::Object(env.headers.clone()), env: json!({}), tasks: Value::Object(st.outputs.lock().unwrap().clone()), scope: cx.scope.clone() }
    }

    /// Resolve `${}` in a config value, registering any secrets with the masker.
    fn resolve(&self, st: &State, v: &Value, env: &Envelope, cx: &Cx, raw: &[String]) -> Result<Value, AgentError> {
        let ctx = self.expr_ctx(st, env, cx);
        let script = self.script.clone();
        let scope = json!({"body": ctx.body, "headers": ctx.headers, "props": ctx.props, "vars": ctx.vars, "secrets": {}, "item": cx.scope.get("item").cloned().unwrap_or(Value::Null), "env": {}});
        let cb = move |code: &str| -> Result<Value, String> {
            let (script, scope, code) = (script.clone(), scope.clone(), code.to_string());
            tokio::task::block_in_place(move || tokio::runtime::Handle::current().block_on(async move { script.eval(&code, scope).await.map(|o| o.value).map_err(|e| e.0) }))
        };
        let interp = Interp::new(&ctx).with_script(&cb);
        let mut rep = Report::default();
        let out = match v {
            Value::Object(m) => {
                let mut o = Map::new();
                for (k, x) in m {
                    o.insert(k.clone(), if raw.contains(k) { x.clone() } else { interp.resolve_value(x, &mut rep).map_err(|e| AgentError::config(e.to_string()))? });
                }
                Value::Object(o)
            }
            other => interp.resolve_value(other, &mut rep).map_err(|e| AgentError::config(e.to_string()))?,
        };
        if !rep.secrets.is_empty() { st.masker.write().unwrap().extend(rep.secrets.clone()); }
        Ok(out)
    }

    /// Returns the output envelope and, for decision nodes, the branch taken.
    async fn run_node(self, st: Arc<State>, node: &Node, env: Envelope, cx: Cx) -> Result<(Envelope, Option<bool>), ErrorShape> {
        if *st.cancel.borrow() { return Err(shape("CANCELLED", "execution cancelled", &node.id)); }
        let run_id = new_id("run");
        let offset = st.elapsed_ms();
        let t0 = Instant::now();
        self.store.put_task(TaskRun {
            id: run_id.clone(), execution_id: st.exec_id.clone(), parent_id: cx.parent.clone(), node_id: node.id.clone(),
            label: if node.label.is_empty() { node.id.clone() } else { node.label.clone() }, agent_type: node.type_id.clone(), iteration: cx.iteration,
            status: TaskStatus::Running, attempt: 1, is_mock: false, started_at: Some(Utc::now()), ended_at: None, duration_ms: None, offset_ms: Some(offset),
            input: None, output: None, error: None,
        });
        let ev = |level, kind, data: Value| { self.hub.append(&st.exec_id, Some(run_id.clone()), Some(node.id.clone()), level, kind, data); };
        ev(Level::Info, EventKind::TaskScheduled, json!({"agent_type": node.type_id, "label": node.label, "iteration": cx.iteration, "parent": cx.parent}));
        ev(Level::Info, EventKind::TaskStarted, json!({"attempt": 1}));

        let raw = match node.type_id.as_str() {
            // loop conditions are evaluated once per iteration, not up front
            "flow.loop" | "flow.split" => vec!["while".to_string(), "until".to_string()],
            t => self.registry.get(t).map(|a| a.descriptor().raw_config_keys).unwrap_or_default(),
        };
        let masker = st.masker.clone();
        let mut decision = None;
        let mut is_mock = false;
        let mut attempts = 1u32;
        let child_cx = Cx { parent: Some(run_id.clone()), iteration: None, scope: cx.scope.clone() };

        let result: Res = async {
            let cfg = self.resolve(&st, &node.config, &env, &cx, &raw).map_err(|e| e.into_shape(Some(node.id.clone())))?;
            let in_v = {
                let m = masker.read().unwrap();
                json!({"config": m.mask_value(&cfg), "body": m.mask_value(&env.body)})
            };
            ev(Level::Debug, EventKind::TaskInput, json!({"config": in_v["config"], "input": in_v["body"]}));
            self.store.update_task(&st.exec_id, &run_id, |t| t.input = Some(in_v));
            if let Some(sc) = &node.input_schema { check_schema("INPUT_SCHEMA", sc, &env.body, &node.id)?; }

            match node.type_id.as_str() {
                "flow.decision" => {
                    let c = cfg.get("condition").or_else(|| cfg.get("expression")).cloned().unwrap_or(Value::Bool(false));
                    let b = truthy(&c);
                    decision = Some(b);
                    Ok(env.with_body(env.body.clone()).tap(|e| { e.attributes.insert("decision".into(), json!(b)); }))
                }
                "flow.loop" | "flow.split" => self.clone().run_loop(&st, node, &cfg, env.clone(), &child_cx).await,
                "flow.try" => self.clone().run_try(&st, node, env.clone(), &child_cx).await,
                "flow.parallel" => self.clone().run_parallel(&st, node, env.clone(), &child_cx).await,
                _ => {
                    if st.use_mocks && node.mock.as_ref().map(|m| m.enabled).unwrap_or(false) {
                        is_mock = true;
                        ev(Level::Info, EventKind::TaskLog, json!({"message": "mock data used (task not executed)"}));
                        let m = node.mock.as_ref().unwrap();
                        let data = match (&m.data, &node.output_schema) { (Value::Null, Some(sc)) => aintegra_catalog::mock_from_schema(sc), (Value::Object(o), Some(sc)) if o.is_empty() => aintegra_catalog::mock_from_schema(sc), (d, _) => d.clone() };
                        return Ok(env.with_body(data));
                    }
                    if node.type_id == "flow.subflow" { return self.clone().run_subflow(&st, node, &cfg, env.clone()).await; }
                    let breaker = node.circuit.as_ref().map(|c| (format!("{}/{}", st.wf.id, node.id), c.clone()));
                    if let Some((key, _)) = &breaker {
                        if let Some((_, Some(until))) = self.circuits.lock().unwrap().get(key) {
                            if Instant::now() < *until { return Err(shape("CIRCUIT_OPEN", format!("circuit open after repeated failures; retry in {} ms", until.saturating_duration_since(Instant::now()).as_millis()), &node.id)); }
                        }
                    }
                    let agent = self.registry.get(&node.type_id).ok_or_else(|| shape("AGENT_UNAVAILABLE", format!("agent type `{}` is not available", node.type_id), &node.id))?;
                    let policy = node.retry.clone();
                    let max = policy.as_ref().map(|p| p.max_attempts.max(1)).unwrap_or(1);
                    let timeout = Duration::from_millis(node.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
                    let mut last: Option<AgentError> = None;
                    for attempt in 1..=max {
                        attempts = attempt;
                        if attempt > 1 {
                            let p = policy.as_ref().unwrap();
                            let exp = p.backoff_ms.saturating_mul(1 << (attempt - 2).min(10));
                            let wait = match p.backoff.as_deref() {
                                Some("exponential") => exp,
                                // full jitter: a random wait between half and one and a half times the exponential delay
                                Some("jitter") => { let r = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) % 1000) as u64; exp / 2 + exp * r / 1000 }
                                _ => p.backoff_ms,
                            };
                            ev(Level::Warn, EventKind::TaskRetry, json!({"attempt": attempt, "wait_ms": wait, "after": last.as_ref().map(|e| e.message.clone())}));
                            tokio::time::sleep(Duration::from_millis(wait)).await;
                        }
                        let props = st.props.lock().unwrap().clone();
                        let actx = AgentCtx {
                            task_id: node.id.clone(), attempt, config: cfg.clone(), vars: st.vars.clone(), props: Value::Object(props), scope: cx.scope.clone(),
                            log: Arc::new(Sink { hub: self.hub.clone(), exec: st.exec_id.clone(), run: run_id.clone(), task: node.id.clone(), masker: masker.clone() }),
                            script: self.script.clone(),
                            tools: Some(Arc::new(EngineTools { engine: self.clone(), st: st.clone(), cx: cx.clone(), env: env.clone() })),
                        };
                        let mut cancel = st.cancel.clone();
                        let fut = agent.execute(&actx, env.clone());
                        let r = tokio::select! {
                            r = tokio::time::timeout(timeout, fut) => match r { Ok(r) => r, Err(_) => Err(AgentError::new("TIMEOUT", format!("task exceeded {} ms", timeout.as_millis())).retryable()) },
                            _ = cancel.wait_for(|c| *c) => Err(AgentError::new("CANCELLED", "execution cancelled")),
                        };
                        match r {
                            Ok(o) => { if let Some((key, _)) = &breaker { self.circuits.lock().unwrap().remove(key); } return Ok(o) }
                            Err(e) => { let again = e.retryable && attempt < max; last = Some(e); if !again { break; } }
                        }
                    }
                    if let Some((key, c)) = &breaker {
                        let mut m = self.circuits.lock().unwrap();
                        let ent = m.entry(key.clone()).or_insert((0, None));
                        ent.0 += 1;
                        if ent.0 >= c.threshold.max(1) { *ent = (0, Some(Instant::now() + Duration::from_millis(c.cooldown_ms))); }
                    }
                    Err(last.unwrap().into_shape(Some(node.id.clone())))
                }
            }
        }.await;

        let result = match (result, &node.output_schema) {
            (Ok(o), Some(sc)) => check_schema("OUTPUT_SCHEMA", sc, &o.body, &node.id).map(|_| o),
            (r, _) => r,
        };
        let dur = t0.elapsed().as_millis() as u64;
        match result {
            Ok(mut out) => {
                // property mapping: `$.body.x` path on the output envelope, or a `${}` expression on it
                let mut mapped = Map::new();
                for (name, spec) in &node.map_to_properties {
                    let v = match spec {
                        Value::String(s) if s.trim_start().starts_with('$') && !s.contains("${") => json_path(&out.as_value(), s).cloned().unwrap_or(Value::Null),
                        other => self.resolve(&st, other, &out, &cx, &[]).map_err(|e| e.into_shape(Some(node.id.clone())))?,
                    };
                    mapped.insert(name.clone(), v);
                }
                {
                    let mut p = st.props.lock().unwrap();
                    for (k, v) in &out.properties { p.insert(k.clone(), v.clone()); }
                    for (k, v) in mapped { p.insert(k.clone(), v.clone()); out.properties.insert(k, v); }
                }
                out.source = Some(aintegra_core::Source { task_id: node.id.clone(), agent_type: node.type_id.clone() });
                out.meta.attempt = attempts;
                st.outputs.lock().unwrap().insert(node.id.clone(), json!({"output": out.body.clone()}));
                if node.type_id == "flow.respond" {
                    *st.response.lock().unwrap() = Some((out.body.clone(), json!({"status": out.attributes.get("http").and_then(|h| h.get("status")).cloned().unwrap_or(json!(200)), "headers": out.headers})));
                }
                let m = st.masker.read().unwrap();
                let shown = m.mask_value(&out.body);
                drop(m);
                ev(Level::Info, EventKind::TaskOutput, json!({"output": shown, "properties": mapped_names(&node.map_to_properties)}));
                ev(Level::Info, EventKind::TaskFinished, json!({"status": "succeeded", "duration_ms": dur, "attempts": attempts, "mock": is_mock}));
                self.store.update_task(&st.exec_id, &run_id, |t| { t.status = TaskStatus::Succeeded; t.ended_at = Some(Utc::now()); t.duration_ms = Some(dur); t.output = Some(shown); t.attempt = attempts; t.is_mock = is_mock; });
                Ok((out, decision))
            }
            Err(mut e) => {
                if e.task_id.is_none() { e.task_id = Some(node.id.clone()); }
                let msg = st.masker.read().unwrap().mask_str(&e.message);
                e.message = msg;
                ev(Level::Error, EventKind::TaskError, serde_json::to_value(&e).unwrap_or(Value::Null));
                ev(Level::Error, EventKind::TaskFinished, json!({"status": "failed", "duration_ms": dur, "attempts": attempts}));
                let e2 = e.clone();
                self.store.update_task(&st.exec_id, &run_id, |t| { t.status = TaskStatus::Failed; t.ended_at = Some(Utc::now()); t.duration_ms = Some(dur); t.error = Some(e2); t.attempt = attempts; });
                Err(e)
            }
        }
    }

    /// Evaluates a raw JavaScript condition for `while` / `until` loops.
    async fn condition(&self, st: &State, code: &Value, body: &Value, index: usize, node: &Node) -> Result<bool, ErrorShape> {
        let code = match code { Value::String(c) => c.trim().trim_start_matches("{{").trim_end_matches("}}").to_string(), Value::Bool(b) => return Ok(*b), _ => return Err(shape("CONFIG_ERROR", "loop condition must be a JavaScript expression", &node.id)) };
        let scope = json!({"body": body, "index": index, "item": body, "headers": st.headers, "props": Value::Object(st.props.lock().unwrap().clone()), "vars": st.vars, "secrets": {}, "env": {}});
        let out = self.script.eval(&code, scope).await.map_err(|e| shape("SCRIPT_ERROR", format!("loop condition: {}", e.0), &node.id))?;
        Ok(truthy(&out.value))
    }

    /// For-each (`items`, optionally `concurrency` > 1; `flow.split` defaults to 8) or condition loop (`while` / `until`).
    /// `aggregate`: collect (array, default), merge (objects), concat (arrays), count, first, last.
    async fn run_loop(self, st: &Arc<State>, node: &Node, cfg: &Value, env: Envelope, cx: &Cx) -> Res {
        let max = cfg.get("max_iterations").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(1000) as usize;
        let cont = cfg.get("continue_on_error").map(truthy).unwrap_or(false);
        let scope = node.children.clone();
        let entry = st.wf.entry(&scope, &st.edges);
        // condition loop: the body feeds itself until the condition says stop
        if let Some((cond, until)) = cfg.get("while").map(|c| (c.clone(), false)).or_else(|| cfg.get("until").map(|c| (c.clone(), true))) {
            let mut body = env.body.clone();
            let mut i = 0usize;
            loop {
                if !until && !self.condition(st, &cond, &body, i, node).await? { break; }
                if i >= max { return Err(shape("LOOP_LIMIT", format!("condition still true after max_iterations {max}"), &node.id)); }
                let icx = Cx { parent: cx.parent.clone(), iteration: Some(i), scope: json!({"item": body.clone(), "index": i}) };
                if let Some(e) = &entry { body = self.clone().walk(st.clone(), scope.clone(), Some(e.clone()), env.with_body(body.clone()), icx).await?.body; }
                i += 1;
                if until && self.condition(st, &cond, &body, i, node).await? { break; }
            }
            return Ok(env.with_body(body));
        }
        let items = match cfg.get("items").or_else(|| cfg.get("collection")) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Null) | None => match &env.body { Value::Array(a) => a.clone(), _ => return Err(shape("CONFIG_ERROR", "loop `items` must resolve to an array", &node.id)) },
            Some(_) => return Err(shape("CONFIG_ERROR", "loop `items` must resolve to an array", &node.id)),
        };
        if items.len() > max { return Err(shape("LOOP_LIMIT", format!("{} items exceed max_iterations {}", items.len(), max), &node.id)); }
        let default_conc = if node.type_id == "flow.split" { 8 } else { 1 };
        let conc = cfg.get("concurrency").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(default_conc).clamp(1, 64) as usize;
        let runs = items.into_iter().enumerate().map(|(i, item)| {
            let (me, st, scope, entry) = (self.clone(), st.clone(), scope.clone(), entry.clone());
            let icx = Cx { parent: cx.parent.clone(), iteration: Some(i), scope: json!({"item": item.clone(), "index": i}) };
            let input = env.with_body(item);
            async move {
                match entry { None => Ok(input.body), Some(e) => me.walk(st, scope, Some(e), input, icx).await.map(|o| o.body) }
            }
        });
        use futures::StreamExt;
        let outcomes: Vec<Result<Value, ErrorShape>> = futures::stream::iter(runs).buffered(conc).collect().await;
        let mut results = Vec::with_capacity(outcomes.len());
        for r in outcomes {
            match r {
                Ok(v) => results.push(v),
                Err(err) if cont && err.code != "CANCELLED" => results.push(json!({"error": err})),
                Err(err) => return Err(err),
            }
        }
        let out = match cfg.get("aggregate").and_then(|v| v.as_str()).unwrap_or("collect") {
            "merge" => { let mut m = Map::new(); for r in &results { if let Value::Object(o) = r { for (k, v) in o { m.insert(k.clone(), v.clone()); } } } Value::Object(m) }
            "concat" => Value::Array(results.iter().flat_map(|r| match r { Value::Array(a) => a.clone(), other => vec![other.clone()] }).collect()),
            "count" => json!({"count": results.len()}),
            "first" => results.first().cloned().unwrap_or(Value::Null),
            "last" => results.last().cloned().unwrap_or(Value::Null),
            "collect" => Value::Array(results),
            other => return Err(shape("CONFIG_ERROR", format!("unknown aggregate `{other}` (collect, merge, concat, count, first, last)"), &node.id)),
        };
        Ok(env.with_body(out))
    }

    /// Calls another workflow as a child execution. `wait: false` returns at once with the child's execution id.
    async fn run_subflow(self, st: &Arc<State>, node: &Node, cfg: &Value, env: Envelope) -> Res {
        let loader = self.loader.read().unwrap().clone().ok_or_else(|| shape("AGENT_UNAVAILABLE", "sub-workflow calls are not available here", &node.id))?;
        let target = cfg.get("workflow").and_then(|v| v.as_str()).filter(|v| !v.is_empty()).ok_or_else(|| shape("CONFIG_ERROR", "`workflow` is required", &node.id))?;
        let depth = st.headers.get("x-aintegra-depth").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0) + 1;
        if depth > MAX_SUBFLOW_DEPTH { return Err(shape("SUBFLOW_DEPTH", format!("sub-workflow calls nested deeper than {MAX_SUBFLOW_DEPTH}"), &node.id)); }
        let version = cfg.get("version").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).map(|v| v as u32);
        let wait = cfg.get("wait").map(truthy).unwrap_or(true);
        let body = cfg.get("body").cloned().unwrap_or_else(|| env.body.clone());
        let mut headers = Map::new();
        headers.insert("x-aintegra-depth".into(), json!(depth));
        headers.insert("x-aintegra-parent".into(), json!(st.exec_id));
        let mut req = loader.request(target, version, &st.env_name, body, headers).map_err(|e| shape("SUBFLOW_NOT_FOUND", e, &node.id))?;
        req.trigger = format!("subflow:{}", st.exec_id);
        req.use_mocks = st.use_mocks;
        req.correlation_id = env.correlation_id.clone();
        let started = self.start(req);
        let child = started.execution_id.clone();
        self.hub.append(&st.exec_id, None, Some(node.id.clone()), Level::Info, EventKind::TaskLog, json!({"message": format!("started sub-workflow execution {child}"), "child_execution_id": child}));
        if !wait { return Ok(env.with_body(json!({"execution_id": child, "status": "running"}))); }
        let mut cancel = st.cancel.clone();
        let outcome = tokio::select! {
            o = started.handle => o.map_err(|e| shape("ENGINE", e.to_string(), &node.id))?,
            _ = cancel.wait_for(|c| *c) => { self.cancel(&child); return Err(shape("CANCELLED", "execution cancelled", &node.id)); }
        };
        match outcome.status {
            ExecStatus::Succeeded => { let mut out = env.with_body(outcome.output); out.attributes.insert("subflow".into(), json!({"execution_id": child})); Ok(out) }
            _ => {
                let e = outcome.error.unwrap_or_else(|| shape("FAILED", "sub-workflow did not succeed", &node.id));
                Err(AgentError::new("SUBFLOW_FAILED", format!("sub-workflow `{target}` failed ({child})")).caused_by(e.code, e.message).with_details(json!({"child_execution_id": child})).into_shape(Some(node.id.clone())))
            }
        }
    }

    async fn run_try(self, st: &Arc<State>, node: &Node, env: Envelope, cx: &Cx) -> Res {
        let lane = |name: &str| -> Vec<String> {
            node.children.iter().filter(|c| st.wf.node(c).map(|n| n.lane.as_deref().unwrap_or("try") == name).unwrap_or(false)).cloned().collect()
        };
        let run_lane = |ids: Vec<String>, e: Envelope, cx: Cx| {
            let entry = st.wf.entry(&ids, &st.edges);
            let (me, st) = (self.clone(), st.clone());
            async move { match entry { Some(en) => me.walk(st, ids, Some(en), e, cx).await, None => Ok(e) } }
        };
        let mut out = run_lane(lane("try"), env.clone(), cx.clone()).await;
        let mut pending_err = None;
        if let Err(e) = &out {
            if e.code == "CANCELLED" { return out; }
            let catch = lane("catch");
            if catch.is_empty() { pending_err = Some(e.clone()); }
            else {
                let mut ce = env.with_body(json!({"error": e}));
                ce.error = Some(e.clone());
                let mut ccx = cx.clone();
                ccx.scope = json!({"error": e, "item": cx.scope.get("item").cloned().unwrap_or(Value::Null)});
                out = run_lane(catch, ce, ccx).await;
            }
        }
        let fin = lane("finally");
        if !fin.is_empty() {
            let base = out.as_ref().ok().cloned().unwrap_or_else(|| env.clone());
            run_lane(fin, base, cx.clone()).await?;
        }
        match pending_err { Some(e) => Err(e), None => out }
    }

    async fn run_parallel(self, st: &Arc<State>, node: &Node, env: Envelope, cx: &Cx) -> Res {
        let scope = node.children.clone();
        let incoming: Vec<&String> = st.edges.iter().filter(|e| scope.contains(&e.from) && scope.contains(&e.to)).map(|e| &e.to).collect();
        let heads: Vec<String> = scope.iter().filter(|c| !incoming.contains(c)).cloned().collect();
        let futs = heads.into_iter().map(|h| self.clone().walk(st.clone(), scope.clone(), Some(h), env.clone(), cx.clone()));
        let results = futures::future::join_all(futs).await;
        let mut bodies = vec![];
        let mut first_err = None;
        for r in results { match r { Ok(e) => bodies.push(e.body), Err(e) => { if first_err.is_none() { first_err = Some(e); } } } }
        match first_err { Some(e) => Err(e), None => Ok(env.with_body(Value::Array(bodies))) }
    }
}

fn check_schema(code: &str, schema: &Value, v: &Value, task: &str) -> Result<(), ErrorShape> {
    let validator = jsonschema::validator_for(schema).map_err(|e| shape("CONFIG_ERROR", format!("invalid schema: {e}"), task))?;
    let errs: Vec<String> = validator.iter_errors(v).map(|e| format!("{}: {}", e.instance_path(), e)).collect();
    if errs.is_empty() { Ok(()) } else { Err(AgentError::new(code, format!("{} violation(s): {}", errs.len(), errs.iter().take(3).cloned().collect::<Vec<_>>().join("; "))).with_details(json!({"errors": errs})).into_shape(Some(task.to_string()))) }
}

fn mapped_names(m: &Map<String, Value>) -> Vec<String> { m.keys().cloned().collect() }

trait Tap: Sized { fn tap(mut self, f: impl FnOnce(&mut Self)) -> Self { f(&mut self); self } }
impl Tap for Envelope {}

/// Runs agents on behalf of `ai.agent`. Tool configs are resolved with the call arguments as `body`.
struct EngineTools { engine: Engine, st: Arc<State>, cx: Cx, env: Envelope }

#[async_trait::async_trait]
impl ToolRunner for EngineTools {
    async fn run(&self, agent_type: &str, config: &Value, args: &Value) -> Result<Value, AgentError> {
        if agent_type == "ai.agent" || agent_type.starts_with("flow.") || agent_type.starts_with("trigger.") {
            return Err(AgentError::config(format!("`{agent_type}` cannot be used as a tool")));
        }
        let agent = self.engine.registry.get(agent_type).ok_or_else(|| AgentError::new("AGENT_UNAVAILABLE", format!("agent type `{agent_type}` is not available")))?;
        let raw = agent.descriptor().raw_config_keys;
        let call_env = self.env.with_body(args.clone());
        let cfg = self.engine.resolve(&self.st, config, &call_env, &self.cx, &raw)?;
        let actx = AgentCtx {
            task_id: format!("tool:{agent_type}"), attempt: 1, config: cfg, vars: self.st.vars.clone(), props: Value::Object(self.st.props.lock().unwrap().clone()),
            scope: self.cx.scope.clone(), log: Arc::new(aintegra_agent_sdk::NullSink), script: self.engine.script.clone(), tools: None,
        };
        let out = tokio::time::timeout(Duration::from_millis(DEFAULT_TIMEOUT_MS), agent.execute(&actx, call_env)).await
            .map_err(|_| AgentError::new("TIMEOUT", "tool timed out").retryable())??;
        Ok(self.st.masker.read().unwrap().mask_value(&out.body))
    }
}
