use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor};
use aintegra_core::{AgentError, Envelope, EventKind};
use aintegra_engine::*;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::{atomic::{AtomicU32, Ordering}, Arc};

struct Flaky(Arc<AtomicU32>);
#[async_trait]
impl Agent for Flaky {
    fn descriptor(&self) -> AgentDescriptor { AgentDescriptor::new("test.flaky", "Flaky", "Test", "fails n times") }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        let fail = ctx.config.get("fail_times").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if n <= fail { return Err(AgentError::new("UPSTREAM_ERROR", "boom").retryable()); }
        Ok(input.with_body(json!({"attempts": n})))
    }
}
struct Hard;
#[async_trait]
impl Agent for Hard {
    fn descriptor(&self) -> AgentDescriptor { AgentDescriptor::new("test.fail", "Fail", "Test", "always fails") }
    async fn execute(&self, ctx: &AgentCtx, _i: Envelope) -> Result<Envelope, AgentError> {
        ctx.info(format!("about to fail with {}", ctx.cfg_str_or("token", "-")));
        Err(AgentError::new("HARD", "nope"))
    }
}
struct Hang;
#[async_trait]
impl Agent for Hang {
    fn descriptor(&self) -> AgentDescriptor { AgentDescriptor::new("test.hang", "Hang", "Test", "never returns") }
    async fn execute(&self, _c: &AgentCtx, i: Envelope) -> Result<Envelope, AgentError> { tokio::time::sleep(std::time::Duration::from_secs(60)).await; Ok(i) }
}

fn engine() -> (Engine, Arc<AtomicU32>) {
    let mut r = aintegra_agents::default_registry();
    let c = Arc::new(AtomicU32::new(0));
    r.register(Flaky(c.clone())).register(Hard).register(Hang);
    (Engine::new(Arc::new(r), Arc::new(aintegra_script::QuickJs::default())), c)
}
fn wf(v: Value) -> Workflow { serde_json::from_value(v).unwrap() }

#[tokio::test(flavor = "multi_thread")]
async fn linear_flow_maps_properties_and_responds() {
    let (e, _) = engine();
    let w = wf(json!({"name":"t","properties":{"greeting":"hi"},"nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"m","type":"data.map","config":{"mapping":{"msg":"${prop.greeting} ${body.name}"}},"mapToProperties":{"msg":"$.body.msg"}},
        {"id":"r","type":"flow.respond","config":{"status":201,"body":{"echo":"${prop.msg}","t":"${task.m.output.msg}"}}}],
        "edges":[["t","m"],["m","r"]]}));
    let o = e.run(RunRequest::new(w, json!({"name":"Ana"}))).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    assert_eq!(o.output, json!({"echo":"hi Ana","t":"hi Ana"}));
    assert_eq!(o.http.unwrap()["status"], 201);
    let tasks = e.store.tasks(&o.execution_id);
    assert_eq!(tasks.len(), 3);
    assert!(tasks.iter().all(|t| t.status == TaskStatus::Succeeded));
    // events are ordered with consecutive seq and finish with execution.finished
    let evs = e.hub.events(&o.execution_id);
    assert!(evs.windows(2).all(|p| p[1].seq == p[0].seq + 1));
    assert_eq!(evs.first().unwrap().kind, EventKind::ExecutionStarted);
    assert_eq!(evs.last().unwrap().kind, EventKind::ExecutionFinished);
}

#[tokio::test(flavor = "multi_thread")]
async fn decision_takes_labelled_branch() {
    let (e, _) = engine();
    let mk = |body| wf(json!({"nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"d","type":"flow.decision","config":{"condition":"${body.n}"}},
        {"id":"a","type":"flow.respond","config":{"body":"big"}},
        {"id":"b","type":"flow.respond","config":{"body":"small"}}],
        "edges":[["t","d"],["d","a","true"],["d","b","false"]]})).clone_with(body);
    trait W { fn clone_with(self, b: Value) -> (Workflow, Value); }
    impl W for Workflow { fn clone_with(self, b: Value) -> (Workflow, Value) { (self, b) } }
    let (w, b) = mk(json!({"n": true}));
    assert_eq!(e.run(RunRequest::new(w, b)).await.output, json!("big"));
    let (w, b) = mk(json!({"n": false}));
    assert_eq!(e.run(RunRequest::new(w, b)).await.output, json!("small"));
}

#[tokio::test(flavor = "multi_thread")]
async fn loop_runs_children_per_item() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"l","type":"flow.loop","config":{"items":"${body.items}"},"children":["x"]},
        {"id":"x","type":"data.map","config":{"mapping":{"sku":"${item.sku}","i":"${item.sku}"}}}],
        "edges":[["t","l"]]}));
    let o = e.run(RunRequest::new(w, json!({"items":[{"sku":"a"},{"sku":"b"},{"sku":"c"}]}))).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    let tasks = e.store.tasks(&o.execution_id);
    let it: Vec<_> = tasks.iter().filter(|t| t.node_id == "x").map(|t| t.iteration).collect();
    assert_eq!(it, vec![Some(0), Some(1), Some(2)]);
    let lp = tasks.iter().find(|t| t.node_id == "l").unwrap();
    assert!(tasks.iter().filter(|t| t.node_id == "x").all(|t| t.parent_id.as_deref() == Some(lp.id.as_str())));
    assert_eq!(lp.output.as_ref().unwrap().as_array().unwrap().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn loop_guard_rejects_too_many_items() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"l","type":"flow.loop","config":{"items":[1,2,3],"max_iterations":2},"children":["x"]},{"id":"x","type":"data.map","config":{}}]}));
    let o = e.run(RunRequest::new(w, json!(null))).await;
    assert_eq!(o.error.unwrap().code, "LOOP_LIMIT");
}

#[tokio::test(flavor = "multi_thread")]
async fn try_catch_finally() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"tr","type":"flow.try","children":["bad","onerr","fin"]},
        {"id":"bad","type":"test.fail"},
        {"id":"onerr","type":"data.map","lane":"catch","config":{"mapping":{"caught":"${body.error.code}"}}},
        {"id":"fin","type":"data.setprop","lane":"finally","config":{"name":"cleaned","value":true}},
        {"id":"r","type":"flow.respond","config":{"body":{"c":"${body.caught}","cleaned":"${prop.cleaned}"}}}],
        "edges":[["t","tr"],["tr","r"]]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    assert_eq!(o.output, json!({"c":"HARD","cleaned":true}));
    let tasks = e.store.tasks(&o.execution_id);
    assert_eq!(tasks.iter().find(|t| t.node_id == "bad").unwrap().status, TaskStatus::Failed);
}

#[tokio::test(flavor = "multi_thread")]
async fn try_without_catch_propagates_after_finally() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[
        {"id":"tr","type":"flow.try","children":["bad","fin"]},
        {"id":"bad","type":"test.fail"},
        {"id":"fin","type":"data.setprop","lane":"finally","config":{"name":"x","value":1}}]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    assert_eq!(o.status, ExecStatus::Failed);
    assert_eq!(o.error.unwrap().code, "HARD");
    assert!(e.store.tasks(&o.execution_id).iter().any(|t| t.node_id == "fin"));
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_recovers_from_retryable_errors_only() {
    let (e, c) = engine();
    let w = wf(json!({"nodes":[{"id":"f","type":"test.flaky","config":{"fail_times":2},"retry":{"max_attempts":3,"backoff_ms":1}}]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    assert_eq!(c.load(Ordering::SeqCst), 3);
    assert_eq!(e.store.tasks(&o.execution_id)[0].attempt, 3);
    assert!(e.hub.events(&o.execution_id).iter().filter(|x| x.kind == EventKind::TaskRetry).count() == 2);
    // non-retryable errors do not retry
    let w = wf(json!({"nodes":[{"id":"h","type":"test.fail","retry":{"max_attempts":5}}]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    assert_eq!(e.store.tasks(&o.execution_id)[0].attempt, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn timeout_fails_task() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"h","type":"test.hang","timeout_ms":50}]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    assert_eq!(o.error.unwrap().code, "TIMEOUT");
}

#[tokio::test(flavor = "multi_thread")]
async fn mocks_replace_execution_only_when_enabled() {
    let (e, c) = engine();
    let w = wf(json!({"nodes":[{"id":"f","type":"test.flaky","mock":{"enabled":true,"data":{"mocked":true}}}]}));
    let o = e.run(RunRequest::new(w.clone(), json!({}))).await;
    assert_eq!(o.output, json!({"attempts":1}));
    let mut r = RunRequest::new(w, json!({}));
    r.use_mocks = true;
    let before = c.load(Ordering::SeqCst);
    let o = e.run(r).await;
    assert_eq!(o.output, json!({"mocked":true}));
    assert_eq!(c.load(Ordering::SeqCst), before);
    assert!(e.store.tasks(&o.execution_id)[0].is_mock);
}

#[tokio::test(flavor = "multi_thread")]
async fn secrets_are_masked_in_events_and_store() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"h","type":"test.fail","config":{"token":"${secret.api}"}}]}));
    let mut r = RunRequest::new(w, json!({"note":"s3cr3t-value leaked?"}));
    r.secrets.insert("api".into(), "s3cr3t-value".into());
    let o = e.run(r).await;
    let all = serde_json::to_string(&(e.hub.events(&o.execution_id), e.store.tasks(&o.execution_id), e.store.get_exec(&o.execution_id))).unwrap();
    assert!(!all.contains("s3cr3t-value"), "secret leaked: {all}");
    assert!(all.contains("••••••"));
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_runs_branches() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[
        {"id":"p","type":"flow.parallel","children":["a","b"]},
        {"id":"a","type":"mock.source","config":{"data":1}},
        {"id":"b","type":"mock.source","config":{"data":2}}]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    assert_eq!(e.store.tasks(&o.execution_id).iter().find(|t| t.node_id == "p").unwrap().output, Some(json!([1, 2])));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_running_execution() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"h","type":"test.hang","timeout_ms":30000}]}));
    let s = e.start(RunRequest::new(w, json!({})));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(e.cancel(&s.execution_id));
    let o = s.handle.await.unwrap();
    assert_eq!(o.status, ExecStatus::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn inline_script_expressions_resolve() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"m","type":"data.map","config":{"mapping":{"total":"{{ body.a + body.b }}"}}}]}));
    let o = e.run(RunRequest::new(w, json!({"a":2,"b":3}))).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    assert_eq!(o.output, json!({"total":5}));
}

#[test]
fn validate_reports_unknown_agent() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"x","type":"nope.nothing"}]}));
    assert!(w.validate(&e.registry).iter().any(|i| i.level == "error" && i.message.contains("nope.nothing")));
}

/// Throughput gate from the PRD (≥ 200 executions/s on 4 vCPU). Run: cargo test --release -p aintegra-engine --test engine -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn throughput_gate() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"m","type":"data.map","config":{"mapping":{"a":"${body.n}"}}},
        {"id":"s","type":"data.script","config":{"script":"return {n: body.a * 2}"}},
        {"id":"r","type":"flow.respond","config":{"body":"${body}"}}],"edges":[["t","m"],["m","s"],["s","r"]]}));
    let n = 3000;
    let t0 = std::time::Instant::now();
    let mut hs = vec![];
    for i in 0..n { hs.push(e.start(RunRequest::new(w.clone(), json!({"n": i}))).handle); }
    for h in hs { assert_eq!(h.await.unwrap().status, ExecStatus::Succeeded); }
    let rate = n as f64 / t0.elapsed().as_secs_f64();
    println!("{n} executions (4 tasks each): {rate:.0} exec/s");
    assert!(rate >= 200.0, "too slow: {rate:.0}/s");
}

/// Scripted OpenAI-compatible server: answers each request with the next canned response.
async fn llm_stub(responses: Vec<Value>) -> (String, Arc<std::sync::Mutex<Vec<Value>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let seen = Arc::new(std::sync::Mutex::new(vec![]));
    let seen2 = seen.clone();
    tokio::spawn(async move {
        for resp in responses {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = vec![0u8; 65536];
            let mut n = 0;
            loop {
                n += s.read(&mut buf[n..]).await.unwrap();
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some(h) = text.find("\r\n\r\n") {
                    let len: usize = text[..h].to_lowercase().split("content-length:").nth(1).and_then(|x| x.lines().next()).and_then(|x| x.trim().parse().ok()).unwrap_or(0);
                    if n >= h + 4 + len { seen2.lock().unwrap().push(serde_json::from_str(&text[h + 4..h + 4 + len]).unwrap()); break; }
                }
            }
            let body = resp.to_string();
            s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    (format!("http://{addr}/v1"), seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn ai_agent_calls_tools_then_answers() {
    let (base, seen) = llm_stub(vec![
        json!({"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"lookup","arguments":"{\"sku\":\"A1\"}"}}]}}]}),
        json!({"choices":[{"message":{"role":"assistant","content":"{\"price\": 42}"}}],"usage":{"total_tokens":10}}),
    ]).await;
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"a","type":"ai.agent","config":{
        "base_url": base, "model":"m", "goal":"Find the price", "api_key":"${secret.llm}",
        "tools":[{"name":"lookup","description":"price lookup","agent":"data.map","config":{"mapping":{"sku":"${body.sku}","price":42,"key":"${secret.llm}"}},
                  "parameters":{"type":"object","properties":{"sku":{"type":"string"}}}}]}}]}));
    let mut r = RunRequest::new(w, json!({"order": 7}));
    r.secrets.insert("llm".into(), "sk-live-xyz".into());
    let o = e.run(r).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    assert_eq!(o.output["json"], json!({"price": 42}));
    assert_eq!(o.output["steps"][0]["tool"], "lookup");
    assert_eq!(o.output["steps"][0]["result"]["sku"], "A1"); // ${body.sku} was resolved from the model's arguments
    // the second request carries the tool result back to the model, and the first advertised the tool
    let reqs = seen.lock().unwrap().clone();
    assert_eq!(reqs[0]["tools"][0]["function"]["name"], "lookup");
    assert_eq!(reqs[1]["messages"].as_array().unwrap().last().unwrap()["role"], "tool");
    // secrets never reach events, stored runs or the output
    let all = serde_json::to_string(&(e.hub.events(&o.execution_id), e.store.tasks(&o.execution_id), &o.output)).unwrap();
    assert!(!all.contains("sk-live-xyz"), "leaked: {all}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ai_agent_step_limit_and_tool_errors_are_handled() {
    let call = |id: &str| json!({"choices":[{"message":{"role":"assistant","tool_calls":[{"id":id,"type":"function","function":{"name":"nope","arguments":"{}"}}]}}]});
    let (base, _) = llm_stub(vec![call("1"), call("2")]).await;
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"a","type":"ai.agent","config":{"base_url": base, "model":"m", "goal":"x", "max_steps": 2,
        "tools":[{"name":"t","agent":"data.map","config":{}}]}}]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    assert_eq!(o.error.unwrap().code, "AGENT_STEP_LIMIT");
    // an agent cannot be configured as its own tool
    let w = wf(json!({"nodes":[{"id":"a","type":"ai.agent","config":{"model":"m","goal":"x","tools":[{"name":"t","agent":"ai.agent"}]}}]}));
    assert!(w.validate(&e.registry).iter().any(|i| i.message.contains("cannot be a tool")));
}

#[tokio::test(flavor = "multi_thread")]
async fn retention_purges_old_finished_executions_only() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[{"id":"t","type":"trigger.manual"}]}));
    let old = e.run(RunRequest::new(w.clone(), json!({}))).await.execution_id;
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let fresh = e.run(RunRequest::new(w, json!({}))).await.execution_id;
    assert_eq!(e.purge_older_than(std::time::Duration::from_millis(15)), 1); // only the older one is past the cutoff
    assert!(e.store.get_exec(&old).is_none() && e.store.tasks(&old).is_empty() && e.hub.events(&old).is_empty());
    assert!(e.store.get_exec(&fresh).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn schemas_validate_input_and_output_and_drive_mocks() {
    let (e, _) = engine();
    let out_schema = json!({"type":"object","required":["id"],"properties":{"id":{"type":"integer"},"name":{"type":"string"}}});
    // output violating its schema fails the task
    let w = wf(json!({"nodes":[{"id":"m","type":"data.map","config":{"mapping":{"id":"not-a-number"}},"output_schema":out_schema}]}));
    let o = e.run(RunRequest::new(w, json!({}))).await;
    let err = o.error.unwrap();
    assert_eq!(err.code, "OUTPUT_SCHEMA");
    assert!(err.message.contains("id"), "{}", err.message);
    // input schema
    let w = wf(json!({"nodes":[{"id":"m","type":"data.map","config":{"mapping":{"x":1}},"input_schema":{"type":"object","required":["sku"]}}]}));
    assert_eq!(e.run(RunRequest::new(w.clone(), json!({}))).await.error.unwrap().code, "INPUT_SCHEMA");
    let ok = e.run(RunRequest::new(w, json!({"sku": "A"}))).await; assert_eq!(ok.status, ExecStatus::Succeeded, "{:?}", ok.error);
    // an empty mock is generated from the output schema
    let w = wf(json!({"nodes":[{"id":"f","type":"test.flaky","mock":{"enabled":true,"data":{}},"output_schema":out_schema}]}));
    let mut r = RunRequest::new(w, json!({})); r.use_mocks = true;
    assert_eq!(e.run(r).await.output, json!({"id": 1, "name": "string"}));
    // invalid schemas are caught by validation
    let w = wf(json!({"nodes":[{"id":"x","type":"data.map","output_schema":{"type":"nonsense"}}]}));
    assert!(w.validate(&e.registry).iter().any(|i| i.message.contains("output_schema")));
}

#[tokio::test(flavor = "multi_thread")]
async fn while_loop_feeds_its_own_output_until_the_condition_fails() {
    let (e, _) = engine();
    let w = wf(json!({"nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"l","type":"flow.loop","config":{"while":"body.n < 5"},"children":["inc"]},
        {"id":"inc","type":"data.script","config":{"script":"return {n: body.n + 2}"}}],
        "edges":[["t","l"]]}));
    let o = e.run(RunRequest::new(w, json!({"n": 0}))).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    assert_eq!(o.output, json!({"n": 6}));
    // `until` runs at least once; the guard stops endless loops
    let w = wf(json!({"nodes":[
        {"id":"l","type":"flow.loop","config":{"until":"true"},"children":["inc"]},
        {"id":"inc","type":"data.script","config":{"script":"return {n: body.n + 1}"}}]}));
    assert_eq!(e.run(RunRequest::new(w, json!({"n": 0}))).await.output, json!({"n": 1}));
    let w = wf(json!({"nodes":[{"id":"l","type":"flow.loop","config":{"while":"true","max_iterations":3},"children":[]}]}));
    assert_eq!(e.run(RunRequest::new(w, json!({}))).await.error.unwrap().code, "LOOP_LIMIT");
}

#[tokio::test(flavor = "multi_thread")]
async fn split_runs_items_concurrently_and_aggregates() {
    let (e, _) = engine();
    let mk = |agg: &str| wf(json!({"nodes":[
        {"id":"s","type":"flow.split","config":{"aggregate": agg},"children":["d"]},
        {"id":"d","type":"flow.delay","config":{"ms": 200}}]}));
    let t0 = std::time::Instant::now();
    let o = e.run(RunRequest::new(mk("collect"), json!([1, 2, 3, 4, 5, 6]))).await;
    assert_eq!(o.output, json!([1, 2, 3, 4, 5, 6]), "order is kept");
    assert!(t0.elapsed() < std::time::Duration::from_millis(1000), "items run in parallel: {:?}", t0.elapsed());
    assert_eq!(e.run(RunRequest::new(mk("count"), json!([1, 2]))).await.output, json!({"count": 2}));
    assert_eq!(e.run(RunRequest::new(mk("concat"), json!([[1], [2, 3]]))).await.output, json!([1, 2, 3]));
    assert_eq!(e.run(RunRequest::new(mk("merge"), json!([{"a": 1}, {"b": 2}]))).await.output, json!({"a": 1, "b": 2}));
    assert_eq!(e.run(RunRequest::new(mk("bogus"), json!([1]))).await.error.unwrap().code, "CONFIG_ERROR");
}

#[tokio::test(flavor = "multi_thread")]
async fn circuit_breaker_opens_after_repeated_failures() {
    let (e, _) = engine();
    let w = wf(json!({"id":"cb","nodes":[{"id":"h","type":"test.fail","circuit":{"threshold":2,"cooldown_ms":60000}}]}));
    for _ in 0..2 { assert_eq!(e.run(RunRequest::new(w.clone(), json!({}))).await.error.unwrap().code, "HARD"); }
    assert_eq!(e.run(RunRequest::new(w.clone(), json!({}))).await.error.unwrap().code, "CIRCUIT_OPEN");
}

#[tokio::test(flavor = "multi_thread")]
async fn jitter_backoff_retries() {
    let (e, c) = engine();
    let w = wf(json!({"nodes":[{"id":"f","type":"test.flaky","config":{"fail_times":2},"retry":{"max_attempts":3,"backoff_ms":2,"backoff":"jitter"}}]}));
    assert_eq!(e.run(RunRequest::new(w, json!({}))).await.status, ExecStatus::Succeeded);
    assert_eq!(c.load(Ordering::SeqCst), 3);
}

struct Loader(Vec<Workflow>);
impl SubflowLoader for Loader {
    fn request(&self, workflow: &str, _v: Option<u32>, env: &str, body: Value, headers: serde_json::Map<String, Value>) -> Result<RunRequest, String> {
        let w = self.0.iter().find(|w| w.id == workflow || w.name == workflow).cloned().ok_or_else(|| format!("workflow `{workflow}` not found"))?;
        let mut r = RunRequest::new(w, body); r.env = env.into(); r.headers = headers; Ok(r)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn subflow_calls_another_workflow() {
    let (e, _) = engine();
    let child = wf(json!({"id":"child","name":"Child","nodes":[{"id":"m","type":"data.map","config":{"mapping":{"double":"{{ body.n * 2 }}"}}}]}));
    let failing = wf(json!({"id":"bad","nodes":[{"id":"h","type":"test.fail"}]}));
    let recursive = wf(json!({"id":"rec","nodes":[{"id":"c","type":"flow.subflow","config":{"workflow":"rec"}}]}));
    e.set_loader(Arc::new(Loader(vec![child, failing, recursive])));
    let parent = wf(json!({"nodes":[{"id":"c","type":"flow.subflow","config":{"workflow":"Child"}}]}));
    let o = e.run(RunRequest::new(parent, json!({"n": 21}))).await;
    assert_eq!(o.status, ExecStatus::Succeeded, "{:?}", o.error);
    assert_eq!(o.output, json!({"double": 42}));
    let all = e.store.list_execs(|x| x.trigger.starts_with("subflow:"), 10);
    assert_eq!(all.len(), 1, "the child is an execution of its own");
    // async call returns the child id at once
    let o = e.run(RunRequest::new(wf(json!({"nodes":[{"id":"c","type":"flow.subflow","config":{"workflow":"child","wait":false}}]})), json!({"n": 1}))).await;
    assert!(o.output["execution_id"].as_str().unwrap().starts_with("exec"));
    // failures carry the child's error as the cause
    let o = e.run(RunRequest::new(wf(json!({"nodes":[{"id":"c","type":"flow.subflow","config":{"workflow":"bad"}}]})), json!({}))).await;
    let err = o.error.unwrap();
    assert_eq!((err.code.as_str(), err.cause[0].code.as_str()), ("SUBFLOW_FAILED", "HARD"));
    // unknown targets and endless recursion are stopped
    assert_eq!(e.run(RunRequest::new(wf(json!({"nodes":[{"id":"c","type":"flow.subflow","config":{"workflow":"nope"}}]})), json!({}))).await.error.unwrap().code, "SUBFLOW_NOT_FOUND");
    let o = e.run(RunRequest::new(wf(json!({"nodes":[{"id":"c","type":"flow.subflow","config":{"workflow":"rec"}}]})), json!({}))).await;
    let err = o.error.unwrap();
    assert_eq!(err.code, "SUBFLOW_FAILED");
    assert!(format!("{err:?}").contains("SUBFLOW"), "{err:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_execution_continues_from_its_checkpoint() {
    let (e, counter) = engine();
    let w = wf(json!({"id":"cp","nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"a","type":"test.flaky"},
        {"id":"p","type":"data.setprop","config":{"name":"seen","value":"${body.attempts}"}},
        {"id":"b","type":"data.script","config":{"script":"if (!vars.ok) throw new Error('not yet'); return { a: body.attempts, seen: props.seen }"}}],
        "edges":[["t","a"],["a","p"],["p","b"]]}));
    let first = e.run(RunRequest::new(w.clone(), json!({}))).await;
    assert_eq!(first.status, ExecStatus::Failed);
    let cp = e.store.checkpoint(&first.execution_id).expect("a failed execution keeps its checkpoint");
    assert_eq!(cp["next"], "b");
    // continue from the failed task: `a` is not run again, its output and the property it led to are restored
    let mut again = RunRequest::new(w.clone(), Value::Null);
    again.vars = json!({"ok": true});
    again.resume_from = Some(cp.clone());
    let second = e.run(again).await;
    assert_eq!(second.status, ExecStatus::Succeeded, "{:?}", second.error);
    assert_eq!(second.output, json!({"a": 1, "seen": 1}));
    assert_eq!(counter.load(Ordering::SeqCst), 1, "the completed task did not run twice");
    let ran: Vec<String> = e.store.tasks(&second.execution_id).into_iter().map(|t| t.node_id).collect();
    assert_eq!(ran, vec!["b"]);
    assert!(e.store.checkpoint(&second.execution_id).is_none(), "success drops the checkpoint");
    // crash recovery continues under the same execution id
    let mut r = RunRequest::new(w, Value::Null);
    r.vars = json!({"ok": true});
    r.resume_from = Some(cp);
    let o = e.resume(&first.execution_id, r).handle.await.unwrap();
    assert_eq!((o.execution_id.as_str(), o.status), (first.execution_id.as_str(), ExecStatus::Succeeded));
    assert_eq!(e.store.get_exec(&first.execution_id).unwrap().status, ExecStatus::Succeeded);
}
