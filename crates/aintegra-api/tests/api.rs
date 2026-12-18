use aintegra_api::{app, AppState};
use serde_json::{json, Value};

async fn serve(router: axum::Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    format!("http://{addr}")
}
async fn jget(c: &reqwest::Client, url: &str) -> Value { serde_json::from_str(&c.get(url).send().await.unwrap().text().await.unwrap()).unwrap() }
async fn jsend(c: &reqwest::Client, m: reqwest::Method, url: &str, body: Value) -> (u16, Value) {
    let r = c.request(m, url).header("content-type", "application/json").body(body.to_string()).send().await.unwrap();
    let st = r.status().as_u16();
    (st, serde_json::from_str(&r.text().await.unwrap()).unwrap_or(Value::Null))
}

fn order_workflow(upstream: &str) -> Value {
    json!({
        "name": "Order intake", "mode": "sync",
        "nodes": [
            {"id": "t", "type": "trigger.webhook", "config": {"path": "/orders", "method": "POST"}},
            {"id": "f", "type": "data.format", "config": {"direction": "to_json", "format": "xml"}},
            {"id": "h", "type": "http.request", "config": {"method": "POST", "url": format!("{upstream}/echo"),
                "headers": {"x-api-key": "${secret.erp_key}"}, "body": "${body}"}, "retry": {"max_attempts": 2, "backoff_ms": 1}},
            {"id": "r", "type": "flow.respond", "config": {"status": 201, "body": {"upstream": "${body}"}}}
        ],
        "edges": [["t", "f"], ["f", "h"], ["h", "r"]]
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn end_to_end_webhook_xml_http_respond_with_masked_secret() {
    // stub upstream that echoes the request body and the api key header it received
    let up = serve(axum::Router::new().route("/echo", axum::routing::post(|h: axum::http::HeaderMap, b: String| async move {
        axum::Json(json!({"key_ok": h.get("x-api-key").unwrap().to_str().unwrap() == "k-12345-secret", "got": serde_json::from_str::<Value>(&b).unwrap()}))
    }))).await;
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();

    // secure variable is masked in listings
    let (st, v) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"erp_key","scope":"global","secure":true,"value":"k-12345-secret"})).await;
    assert_eq!(st, 201); assert_eq!(v["value"], "••••••");

    let (st, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), order_workflow(&up)).await;
    assert_eq!(st, 201, "{w}");
    let id = w["summary"]["id"].as_str().unwrap().to_string();
    let (_, val) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/validate"), json!({})).await;
    assert_eq!(val["valid"], true, "{val}");

    // not deployed yet → 404
    let r = c.post(format!("{base}/hooks/orders")).body("<o/>").send().await.unwrap();
    assert_eq!(r.status(), 404);

    let (st, p) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({"note":"first"})).await;
    assert_eq!(st, 201); assert_eq!(p["version"], 1);
    // publishing the same content again is a no-op
    let (st, p2) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    assert_eq!((st, p2["unchanged"].clone()), (200, json!(true)));
    let (st, _) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    assert_eq!(st, 201);

    let r = c.post(format!("{base}/hooks/orders")).header("content-type", "application/xml")
        .body(r#"<order id="7"><sku>A1</sku><qty>2</qty></order>"#).send().await.unwrap();
    assert_eq!(r.status(), 201);
    let exec_id = r.headers()["x-execution-id"].to_str().unwrap().to_string();
    let out: Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
    assert_eq!(out["upstream"]["got"]["order"]["@id"], "7", "{out}");
    assert_eq!(out["upstream"]["key_ok"], true); // the real value reached the upstream

    // consolidated per-task logs never contain the secret
    let tasks = jget(&c, &format!("{base}/v1/executions/{exec_id}/tasks")).await;
    assert_eq!(tasks["items"].as_array().unwrap().len(), 4);
    let ev = jget(&c, &format!("{base}/v1/executions/{exec_id}/events")).await;
    let dump = format!("{tasks}{ev}{}", jget(&c, &format!("{base}/v1/executions/{exec_id}")).await);
    assert!(!dump.contains("k-12345-secret"), "secret leaked");
    assert!(dump.contains("••••••"));

    // reveal is audited
    let vars = jget(&c, &format!("{base}/v1/variables")).await;
    let vid = vars["items"][0]["id"].as_str().unwrap();
    let (_, rv) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables/{vid}/reveal"), json!({})).await;
    assert_eq!(rv["value"], "k-12345-secret");
    assert!(jget(&c, &format!("{base}/v1/audit")).await.to_string().contains("variable.reveal"));
}

#[tokio::test(flavor = "multi_thread")]
async fn sse_replays_from_cursor_and_ends_on_finish() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"s","nodes":[
        {"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"a":1}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    let (st, run) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{}})).await;
    assert_eq!(st, 200, "{run}");
    let ex = run["execution_id"].as_str().unwrap();
    let all = c.get(format!("{base}/v1/executions/{ex}/stream")).send().await.unwrap().text().await.unwrap();
    assert!(all.contains("id: 1\n") && all.contains("execution.finished"), "{all}");
    let tail = c.get(format!("{base}/v1/executions/{ex}/stream")).header("last-event-id", "3").send().await.unwrap().text().await.unwrap();
    assert!(!tail.contains("id: 3\n") && tail.contains("id: 4\n") && tail.contains("execution.finished"), "{tail}");
}

#[tokio::test(flavor = "multi_thread")]
async fn versions_diff_and_validation_gate() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"v","nodes":[{"id":"t","type":"trigger.manual"}]})).await;
    let id = w["summary"]["id"].as_str().unwrap().to_string();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/workflows/{id}"), json!({"name":"v","nodes":[{"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{}}],"edges":[["t","m"]]})).await;
    let (st, p) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    assert_eq!((st, p["version"].clone()), (201, json!(2)));
    let d = jget(&c, &format!("{base}/v1/workflows/{id}/diff?from=1&to=2")).await;
    assert_eq!(d["nodes"]["added"], json!(["m"]));
    // unknown agent blocks publishing
    jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/workflows/{id}"), json!({"name":"v","nodes":[{"id":"x","type":"does.not.exist"}]})).await;
    let (st, _) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    assert_eq!(st, 422);
    let agents = jget(&c, &format!("{base}/v1/agents")).await;
    assert!(agents["items"].as_array().unwrap().iter().any(|a| a["type_id"] == "flow.loop"));
}

const SPEC: &str = r##"{"openapi":"3.0.0","info":{"title":"Pet Store","version":"1"},"servers":[{"url":"http://x"}],
 "paths":{"/pets":{"post":{"operationId":"createPet","requestBody":{"content":{"application/json":{"schema":{"type":"object","required":["name"],"properties":{"name":{"type":"string"}}}}}},
 "responses":{"201":{"description":"ok","content":{"application/json":{"schema":{"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string"}}}}}}}}}}}"##;

#[tokio::test(flavor = "multi_thread")]
async fn catalog_upload_versions_diff_mock_and_agent() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (st, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/catalogs"), json!({"spec": SPEC})).await;
    assert_eq!((st, r["id"].clone(), r["version"].clone()), (201, json!("pet-store"), json!(1)));
    let (st, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/catalogs"), json!({"spec": SPEC})).await;
    assert_eq!((st, r["unchanged"].clone()), (200, json!(true)));
    let v2 = SPEC.replace(r#""required":["name"]"#, r#""required":["name","tag"]"#).replace(r#""properties":{"name":{"type":"string"}}"#, r#""properties":{"name":{"type":"string"},"tag":{"type":"string"}}"#);
    let (st, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/catalogs"), json!({"spec": v2})).await;
    assert_eq!(st, 201, "{r}");
    assert!(r["diff"]["breaking"][0].as_str().unwrap().contains("`tag` is now required"), "{r}");
    let (st, _) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/catalogs"), json!({"spec": "swagger: '2.0'"})).await;
    assert_eq!(st, 422);
    let m = jget(&c, &format!("{base}/v1/catalogs/pet-store/operations/createPet/mock")).await;
    assert_eq!(m["response"], json!({"id": 1, "name": "string"}));
    // a workflow using the api.catalog agent in mock mode
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"cat","nodes":[
        {"id":"t","type":"trigger.manual"},{"id":"a","type":"api.catalog","config":{"catalog":"pet-store","operation":"createPet","mock":true}}],"edges":[["t","a"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    let (st, run) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{}})).await;
    assert_eq!(st, 200, "{run}");
    assert_eq!(run["status"], "succeeded", "{run}");
    assert_eq!(run["output"]["id"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn deployment_bundle_is_a_camel_route() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"Bundle me","nodes":[{"id":"t","type":"trigger.webhook","config":{"path":"/b"}},{"id":"m","type":"data.map","config":{}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    let (_, d) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"prod"})).await;
    let b = jget(&c, &format!("{base}/v1/deployments/{}/bundle", d["id"].as_str().unwrap())).await;
    assert_eq!(b["hash"], d["route_bundle_hash"]);
    assert!(b["files"][0]["content"].as_str().unwrap().contains("platform-http:/b"));
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_workflow_fires_repeatedly() {
    let st = AppState::new();
    aintegra_api::scheduler::spawn(st.clone());
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"tick","mode":"async","nodes":[
        {"id":"t","type":"trigger.schedule","config":{"interval_ms":150}},{"id":"m","type":"data.map","config":{}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    let ex = jget(&c, &format!("{base}/v1/executions?workflow_id={id}")).await;
    let items = ex["items"].as_array().unwrap();
    assert!(items.len() >= 3, "only {} runs", items.len());
    assert!(items.iter().all(|e| e["trigger"] == "schedule"));
}

#[tokio::test(flavor = "multi_thread")]
async fn api_token_protects_management_api_but_not_health() {
    let mut st = AppState::new();
    st.api_token = Some(std::sync::Arc::new("s3cret-token".into()));
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    assert_eq!(c.get(format!("{base}/healthz")).send().await.unwrap().status(), 200);
    assert_eq!(c.get(format!("{base}/v1/workflows")).send().await.unwrap().status(), 401);
    assert_eq!(c.get(format!("{base}/v1/workflows")).header("authorization", "Bearer nope").send().await.unwrap().status(), 401);
    assert_eq!(c.get(format!("{base}/v1/workflows")).header("authorization", "Bearer s3cret-token").send().await.unwrap().status(), 200);
    assert_eq!(c.get(format!("{base}/v1/workflows?token=s3cret-token")).send().await.unwrap().status(), 200);
    assert_eq!(c.post(format!("{base}/hooks/none")).send().await.unwrap().status(), 404); // ingress is not behind the token
}

#[tokio::test(flavor = "multi_thread")]
async fn roles_limit_what_a_token_can_do() {
    let mut st = AppState::new();
    st.tokens = std::sync::Arc::new(vec![("v".into(), aintegra_api::Role::Viewer, "tv".into()), ("e".into(), aintegra_api::Role::Editor, "te".into()), ("a".into(), aintegra_api::Role::Admin, "ta".into())]);
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let call = |m: reqwest::Method, path: &str, tok: &str| { let r = c.request(m, format!("{base}{path}")).header("authorization", format!("Bearer {tok}")).header("content-type", "application/json").body("{}"); async move { r.send().await.unwrap().status().as_u16() } };
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", "tv").await, 200);
    assert_eq!(call(reqwest::Method::POST, "/v1/workflows", "tv").await, 403);
    assert_eq!(call(reqwest::Method::POST, "/v1/workflows", "te").await, 400); // allowed: fails on the empty body, not on the role
    assert_eq!(call(reqwest::Method::POST, "/v1/variables/x/reveal", "te").await, 403);
    assert_eq!(call(reqwest::Method::POST, "/v1/variables/x/reveal", "ta").await, 404);
    assert_eq!(call(reqwest::Method::GET, "/v1/audit", "te").await, 403);
    assert_eq!(call(reqwest::Method::GET, "/v1/audit", "ta").await, 200);
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", "bad").await, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn metrics_endpoint_exposes_execution_counts() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"Metered \"wf\"","nodes":[{"id":"t","type":"trigger.manual"}]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    for _ in 0..2 { jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{}})).await; }
    let m = c.get(format!("{base}/metrics")).send().await.unwrap().text().await.unwrap();
    assert!(m.contains(r#"aintegra_executions_total{workflow="Metered \"wf\"",status="succeeded"} 2"#), "{m}");
    assert!(m.contains("aintegra_workflows 1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rabbit_trigger_starts_one_execution_per_message() {
    let Ok(amqp) = std::env::var("AINTEGRA_TEST_AMQP_URL") else { eprintln!("skipped: no AINTEGRA_TEST_AMQP_URL"); return };
    use aintegra_agent_sdk::{Agent, AgentCtx, NullSink};
    let queue = format!("trig-{}", aintegra_core::new_id("q"));
    let ctx = |cfg: Value| AgentCtx { task_id: "t".into(), attempt: 1, config: cfg, vars: json!({}), props: json!({}), scope: json!({}), log: std::sync::Arc::new(NullSink), script: std::sync::Arc::new(aintegra_script::QuickJs::default()), tools: None };
    for n in 1..=3 {
        aintegra_agents::rabbit::Publish.execute(&ctx(json!({"url": amqp, "routing_key": queue, "declare_queue": true, "message": {"n": n}})), aintegra_core::Envelope::new("e", json!(null))).await.unwrap();
    }
    let st = AppState::new();
    aintegra_api::scheduler::spawn(st.clone());
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"consumer","mode":"async","nodes":[
        {"id":"t","type":"trigger.rabbit","config":{"url": amqp, "queue": queue, "poll_ms": 100}},{"id":"m","type":"data.map","config":{"mapping":{"got":"${body.n}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let ex = jget(&c, &format!("{base}/v1/executions?workflow_id={id}")).await;
    let mut got: Vec<i64> = ex["items"].as_array().unwrap().iter().map(|e| e["input"]["n"].as_i64().unwrap()).collect();
    got.sort();
    assert_eq!(got, vec![1, 2, 3]);
    assert!(ex["items"].as_array().unwrap().iter().all(|e| e["trigger"] == "rabbitmq"));
}

#[tokio::test(flavor = "multi_thread")]
async fn webhook_secret_accepts_header_or_hmac_signature_only() {
    use hmac::{Hmac, KeyInit, Mac};
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"hook_key","scope":"global","secure":true,"value":"whsec-1"})).await;
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"signed","nodes":[
        {"id":"t","type":"trigger.webhook","config":{"path":"/signed","secret":"${secret.hook_key}"}},{"id":"r","type":"flow.respond","config":{"body":{"ok":true}}}],"edges":[["t","r"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    let url = format!("{base}/hooks/signed");
    let body = r#"{"a":1}"#;
    assert_eq!(c.post(&url).body(body).send().await.unwrap().status(), 401);
    assert_eq!(c.post(&url).header("x-webhook-secret", "wrong").body(body).send().await.unwrap().status(), 401);
    assert_eq!(c.post(&url).header("x-webhook-secret", "whsec-1").body(body).send().await.unwrap().status(), 200);
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(b"whsec-1").unwrap(); mac.update(body.as_bytes());
    let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    assert_eq!(c.post(&url).header("x-hub-signature-256", &sig).body(body).send().await.unwrap().status(), 200);
    assert_eq!(c.post(&url).header("x-hub-signature-256", &sig).body(r#"{"a":2}"#).send().await.unwrap().status(), 401); // body tampered
}

#[tokio::test(flavor = "multi_thread")]
async fn audit_records_who_did_it() {
    let mut st = AppState::new();
    st.tokens = std::sync::Arc::new(vec![("alice".into(), aintegra_api::Role::Admin, "ta".into())]);
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let h = |b: reqwest::RequestBuilder| b.header("authorization", "Bearer ta").header("content-type", "application/json");
    h(c.post(format!("{base}/v1/variables"))).body(r#"{"id":"","name":"x","scope":"global","secure":false,"value":1}"#).send().await.unwrap();
    let a: Value = h(c.get(format!("{base}/v1/audit"))).send().await.unwrap().json().await.unwrap();
    assert_eq!((a["items"][0]["action"].clone(), a["items"][0]["actor"].clone()), (json!("variable.create"), json!("alice")));
}

#[tokio::test(flavor = "multi_thread")]
async fn jwt_bearer_tokens_map_claims_to_roles() {
    use jsonwebtoken::{encode, EncodingKey, Header};
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let tok = |secret: &str, claims: serde_json::Value| encode(&Header::default(), &claims, &EncodingKey::from_secret(secret.as_bytes()).unwrap()).unwrap();
    let mut st = AppState::new();
    st.jwt = Some(std::sync::Arc::new(aintegra_api::jwt::Jwt::new(Some(b"jwt-secret".to_vec()), None, Some("https://idp.test".into()), Some("aintegra".into()))));
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let call = |m: reqwest::Method, path: &str, tok: String| { let r = c.request(m, format!("{base}{path}")).header("authorization", format!("Bearer {tok}")).header("content-type", "application/json").body("{}"); async move { r.send().await.unwrap().status().as_u16() } };
    let ok = |extra: serde_json::Value| { let mut b = json!({"iss":"https://idp.test","aud":"aintegra","exp":now+600,"preferred_username":"maria"}); for (k, v) in extra.as_object().unwrap() { b[k] = v.clone(); } b };
    let viewer = tok("jwt-secret", ok(json!({})));
    let editor = tok("jwt-secret", ok(json!({"realm_access": {"roles": ["offline_access", "editor"]}})));
    let admin = tok("jwt-secret", ok(json!({"roles": ["viewer", "admin"]})));
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", viewer.clone()).await, 200);
    assert_eq!(call(reqwest::Method::POST, "/v1/workflows", viewer).await, 403); // default role is viewer
    assert_eq!(call(reqwest::Method::POST, "/v1/workflows", editor).await, 400); // Keycloak realm role editor may write
    assert_eq!(call(reqwest::Method::GET, "/v1/audit", admin).await, 200);
    // rejected: wrong signature, expired, wrong issuer, wrong audience, garbage
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", tok("other", ok(json!({})))).await, 401);
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", tok("jwt-secret", ok(json!({"exp": now - 3600})))).await, 401);
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", tok("jwt-secret", ok(json!({"iss": "https://evil"})))).await, 401);
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", tok("jwt-secret", ok(json!({"aud": "other"})))).await, 401);
    assert_eq!(call(reqwest::Method::GET, "/v1/workflows", "a.b.c".into()).await, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_executions_are_exported_as_otlp_traces() {
    let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let g2 = got.clone();
    let collector = serve(axum::Router::new().route("/v1/traces", axum::routing::post(move |axum::Json(b): axum::Json<Value>| { let g = g2.clone(); async move { g.lock().unwrap().push(b); } }))).await;
    let st = AppState::new();
    aintegra_api::otel::spawn(st.clone(), collector);
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"Traced","nodes":[{"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"a":1}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{}})).await;
    for _ in 0..40 { if !got.lock().unwrap().is_empty() { break; } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
    let b = got.lock().unwrap()[0].clone();
    let spans = b["resourceSpans"][0]["scopeSpans"][0]["spans"].as_array().unwrap().clone();
    assert_eq!(spans.len(), 3, "root + 2 tasks: {spans:?}");
    let root = &spans[0];
    assert_eq!(root["name"], "execution Traced");
    assert!(spans[1..].iter().all(|s| s["traceId"] == root["traceId"] && s["parentSpanId"] == root["spanId"]));
    assert_eq!(root["traceId"].as_str().unwrap().len(), 32);
}

#[tokio::test(flavor = "multi_thread")]
async fn file_trigger_runs_once_per_matching_file() {
    let dir = std::env::temp_dir().join(format!("aintegra-file-{}", aintegra_core::new_id("t")));
    std::fs::create_dir_all(&dir).unwrap();
    let st = AppState::new();
    aintegra_api::scheduler::spawn(st.clone());
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"files","mode":"async","nodes":[
        {"id":"t","type":"trigger.file","config":{"dir": dir.to_string_lossy(), "pattern":"*.csv","poll_ms":100}},{"id":"m","type":"data.map","config":{"mapping":{"n":"${body.name}","c":"${body.content}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    std::fs::write(dir.join("a.csv"), "x,y\n1,2").unwrap();
    std::fs::write(dir.join("b.csv"), "x,y\n3,4").unwrap();
    std::fs::write(dir.join("skip.txt"), "no").unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let ex = jget(&c, &format!("{base}/v1/executions?workflow_id={id}")).await;
    assert_eq!(ex["items"].as_array().unwrap().len(), 2, "{ex}");
    assert!(dir.join("skip.txt").exists() && !dir.join("a.csv").exists()); // only matching files are claimed, and each only once
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn bridge_executes_a_single_agent_with_resolved_secrets() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"tok","scope":"global","secure":true,"value":"hunter2"})).await;
    let url = format!("{base}/v1/agents/data.map/execute");
    let (st, out) = jsend(&c, reqwest::Method::POST, &url, json!({"config":{"mapping":{"who":"${body.name}","k":"${secret.tok}"}},"body":{"name":"ana"}})).await;
    assert_eq!(st, 200, "{out}");
    assert_eq!(out["body"], json!({"who":"ana","k":"••••••"})); // resolved, then masked
    // decisions and loops are evaluated for Camel routes; other control types run only in the engine
    let (st, d) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/agents/flow.decision/execute"), json!({"config":{"condition":"${body.go}"},"body":{"go":true}})).await;
    assert_eq!((st, d["decision"].clone()), (200, json!(true)), "{d}");
    assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{base}/v1/agents/flow.try/execute"), json!({})).await.0, 400);
    assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{base}/v1/agents/nope/execute"), json!({})).await.0, 404);
    let (st, e) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/agents/data.map/execute"), json!({"config":{}})).await;
    assert_eq!(st, 422, "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn kafka_trigger_runs_once_per_record() {
    let Ok(brokers) = std::env::var("AINTEGRA_TEST_KAFKA") else { eprintln!("skipped: no AINTEGRA_TEST_KAFKA"); return };
    use aintegra_agent_sdk::{Agent, AgentCtx, NullSink};
    let topic = format!("trig-{}", aintegra_core::new_id("k"));
    let ctx = |cfg: Value| AgentCtx { task_id: "t".into(), attempt: 1, config: cfg, vars: json!({}), props: json!({}), scope: json!({}), log: std::sync::Arc::new(NullSink), script: std::sync::Arc::new(aintegra_script::QuickJs::default()), tools: None };
    aintegra_agents::kafka::Produce.execute(&ctx(json!({"brokers": brokers, "topic": topic, "value": {"n": 0}})), aintegra_core::Envelope::new("e", json!(null))).await.unwrap(); // before deploy: skipped (starts at the end)
    let st = AppState::new();
    aintegra_api::scheduler::spawn(st.clone());
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"kc","mode":"async","nodes":[
        {"id":"t","type":"trigger.kafka","config":{"brokers": brokers, "topic": topic, "poll_ms": 200}},{"id":"m","type":"data.map","config":{"mapping":{"got":"${body.n}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await; // first poll records the end offset
    for n in 1..=3 { aintegra_agents::kafka::Produce.execute(&ctx(json!({"brokers": brokers, "topic": topic, "value": {"n": n}})), aintegra_core::Envelope::new("e", json!(null))).await.unwrap(); }
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let ex = jget(&c, &format!("{base}/v1/executions?workflow_id={id}")).await;
    assert_eq!(ex["items"].as_array().unwrap().len(), 3, "{ex}");
}

/// Throwaway RSA key used only by this test.
const TEST_RSA_PEM: &str = "-----BEGIN RSA PRIVATE KEY-----\nMIIEogIBAAKCAQEArs14AOW7Qs/TeAo1yacrpx+IOvvnWZfLEcdPwc8YIVRHOLQ4\neGWIhy3WiFTAFYbnf4OixdeBSOptch+QHZl6sk5oEbDk6SYmvd/TZgDG1GNJdPuI\nzWif4igdW5HsBjhF+jOBixJLqGE2oij7HKSRoMUmR4Pw4zTJTCjn+z55vFlY6RSj\nPudCB+970iCds6veV/RkBYySJwjWQqv4c98vpc7+UuM3cuS72nMeWlDKnjm3rSnb\n7rjBd2SUeNird2BWJndGnmNOfvYn5p3DJOkUXmM4TsCYKAS7JKi3kMxSVL6WvfJu\n084/HBjdXD5Iu/bSJZcdMYtfZltmOOo5cdXATQIDAQABAoIBAFK+i0wtcw+kzg7Y\nEm8CtXy2RefZ30D/RA6F4OC2tc7tFIuob8S6Fz8Z+R/uskBebA3l03LAWQAZjDZF\n75O7V6O4zrV1HV6qAxPFNE3oFzZpS1fXS4IkQO6um3sBn46wK5vMrskUn4C0h8aK\nDJgZ5J+MQ1r9/1Sl45WsFWfOQpTfkjH8i5t5a4HNUVZ+OsV0f2lhKftSm23koSo9\nIgr/lvg8L3x/YGABxF3j4bseeY/gX86xu9KxMERrhAgCKJpnk4oxYMMgU3DPx3v4\nxUQvfoMdkqJEN/FjblsucTuPFvCyzB0QwyV76jv7GSNq5xe9AIcBkIfDhLyODW61\n7R2qd2cCgYEA8t0pOsoUzBuk3oJ3rbOM91s2lbI9Ue9fVkmweIT2pH1uisiNEjBN\ntyhNKE6rTu/pDymt3YeFLMnfiE4q5fV6FNpmYzKYqxuY/JxlbNJw5q/yjY368gVg\n35WZnTBLeANLASyahUpI1+ZGSr/gBjFgPoc2c5078vdW/nTkc/UG+McCgYEAuEHj\n6QYEY9Uncna9vjB9/fdYDP70xNYmpn+c0TYB1RO+y6Rjsk44VLkk3NKxagTBjrif\njUN/sKOaPk5eEWOL/G96/WLcsXcNNDy63daMzYkbZXDn08wbEKsShBcU+0/Mk4Bx\nteseLibyCGJhapARGN1m7OnfGbbZYQ36kyYsMksCgYB2v0RlhmFc2zdlxI0X1W7b\nkzHBSAFLiqsm2aj7hKfEDcB7A0xW1F9rar0vNCf21L8ztsFYS+cF2z78upunDLvA\nbnkZj6euIjRPb3j4GH0zjlwecol8xLx1FgSiIvcDmziVPmXfPk8XoXRFIEQ9Qu84\nI4ywQvUI+38Bs83wFKJwCQKBgFE/5OMlXxwyqxFjYOoT8griXfZlGsQNdr+muBzd\nBtPRwCmGVNwUd+yMM8AYPFl2vW9U5C5jnFPk4Kgm4H4kel8XPZGsXYr351+og/I8\noJwloGoL7n5Lm4evGBwdHYhwONK2Ke5BPm61h7bAwxo9avye7Lr9qf5pzdNpWZw3\nkfefAoGAS0fIO4BhItyz9v1UcT1Kwj7wle2s0K9vApvTj1wmEME06n9ob7bLGSzN\n7NIHBzhcJk/ttIShsBv8OekcHlMhlSu7CvGL3hCLL5HhxvzULOJ5wUCvYBfCerVK\nStKtKvXXMv5A6HVvbFienH1tGvaxmE9uHv6cjJeQ4CpM+7zyk5c=\n-----END RSA PRIVATE KEY-----";
const TEST_RSA_N: &str = "rs14AOW7Qs_TeAo1yacrpx-IOvvnWZfLEcdPwc8YIVRHOLQ4eGWIhy3WiFTAFYbnf4OixdeBSOptch-QHZl6sk5oEbDk6SYmvd_TZgDG1GNJdPuIzWif4igdW5HsBjhF-jOBixJLqGE2oij7HKSRoMUmR4Pw4zTJTCjn-z55vFlY6RSjPudCB-970iCds6veV_RkBYySJwjWQqv4c98vpc7-UuM3cuS72nMeWlDKnjm3rSnb7rjBd2SUeNird2BWJndGnmNOfvYn5p3DJOkUXmM4TsCYKAS7JKi3kMxSVL6WvfJu084_HBjdXD5Iu_bSJZcdMYtfZltmOOo5cdXATQ";

#[tokio::test(flavor = "multi_thread")]
async fn jwt_rs256_tokens_verify_against_a_jwks_endpoint() {
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let jwks = json!({"keys":[{"kty":"RSA","kid":"k1","use":"sig","alg":"RS256","n":TEST_RSA_N,"e":"AQAB"}]});
    let idp = serve(axum::Router::new().route("/jwks", axum::routing::get(move || { let j = jwks.clone(); async move { axum::Json(j) } }))).await;
    let mut st = AppState::new();
    st.jwt = Some(std::sync::Arc::new(aintegra_api::jwt::Jwt::new(None, Some(format!("{idp}/jwks")), None, None)));
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let sign = |kid: &str, claims: Value| { let mut h = Header::new(Algorithm::RS256); h.kid = Some(kid.into()); encode(&h, &claims, &EncodingKey::from_rsa_pem(TEST_RSA_PEM.as_bytes()).unwrap()).unwrap() };
    let status = |tok: String| { let r = c.get(format!("{base}/v1/workflows")).header("authorization", format!("Bearer {tok}")); async move { r.send().await.unwrap().status().as_u16() } };
    assert_eq!(status(sign("k1", json!({"sub":"u1","exp":now+600}))).await, 200);
    assert_eq!(status(sign("k1", json!({"sub":"u1","exp":now-600}))).await, 401); // expired
    assert_eq!(status(sign("unknown", json!({"sub":"u1","exp":now+600}))).await, 401); // key id the IdP does not publish
}

#[tokio::test(flavor = "multi_thread")]
async fn rerun_repeats_an_execution_with_its_input() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"R","mode":"sync","nodes":[{"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"x":"${body.n}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    let (_, r1) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{"n":7}})).await;
    let first = r1["execution_id"].as_str().unwrap();
    let (st, r2) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/executions/{first}/rerun"), json!({})).await;
    assert_eq!((st, r2["rerun_of"].as_str()), (202, Some(first)), "{r2}");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let ex = jget(&c, &format!("{base}/v1/executions?workflow_id={id}")).await;
    assert_eq!(ex["items"].as_array().unwrap().len(), 2);
    let second = jget(&c, &format!("{base}/v1/executions/{}", r2["execution_id"].as_str().unwrap())).await;
    assert_eq!(second["input"], json!({"n": 7}), "{second}");
    assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{base}/v1/executions/nope/rerun"), json!({})).await.0, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_executions_post_alerts_to_the_workflow_webhook() {
    let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let g2 = got.clone();
    let hook = serve(axum::Router::new().route("/alert", axum::routing::post(move |axum::Json(b): axum::Json<Value>| { let g = g2.clone(); async move { g.lock().unwrap().push(b); } }))).await;
    let st = AppState::new();
    aintegra_api::alerts::spawn(st.clone(), None);
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"Fragile","mode":"sync","properties":{"alert_webhook": format!("{hook}/alert")},
        "nodes":[{"id":"t","type":"trigger.manual"},{"id":"h","type":"http.request","config":{"url":"http://127.0.0.1:1/x"}}],"edges":[["t","h"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{}})).await;
    let ok = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"Fine","nodes":[{"id":"t","type":"trigger.manual"}]})).await.1;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{}/run", ok["summary"]["id"].as_str().unwrap()), json!({"body":{}})).await;
    for _ in 0..40 { if !got.lock().unwrap().is_empty() { break; } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let a = got.lock().unwrap().clone();
    assert_eq!(a.len(), 1, "only the failing run alerts: {a:?}");
    assert!(a[0]["text"].as_str().unwrap().contains("\"Fragile\"") && a[0]["text"].as_str().unwrap().contains("failed"), "{a:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn webhook_jwt_auth_requires_a_valid_token_and_exposes_the_user() {
    use jsonwebtoken::{encode, EncodingKey, Header};
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let tok = |secret: &str| encode(&Header::default(), &json!({"exp": now + 600, "preferred_username": "maria", "roles": ["admin"]}), &EncodingKey::from_secret(secret.as_bytes()).unwrap()).unwrap();
    let mut st = AppState::new();
    st.jwt = Some(std::sync::Arc::new(aintegra_api::jwt::Jwt::new(Some(b"s".to_vec()), None, None, None)));
    let base = serve(app(st)).await;
    let mut h = reqwest::header::HeaderMap::new();
    h.insert("authorization", format!("Bearer {}", tok("s")).parse().unwrap());
    let admin = reqwest::Client::builder().default_headers(h).build().unwrap();
    let c = reqwest::Client::new();
    let (_, w) = jsend(&admin, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"jwt hook","mode":"sync","nodes":[
        {"id":"t","type":"trigger.webhook","config":{"path":"/secure","method":"POST","auth":"jwt"}},
        {"id":"r","type":"flow.respond","config":{"status":200,"body":{"user":"${header.x-aintegra-user}"}}}],"edges":[["t","r"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&admin, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&admin, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    let post = |t: Option<String>| { let mut r = c.post(format!("{base}/hooks/secure")).header("x-aintegra-user", "spoofed").body("{}"); if let Some(t) = t { r = r.header("authorization", format!("Bearer {t}")); } async move { let r = r.send().await.unwrap(); (r.status().as_u16(), r.text().await.unwrap()) } };
    assert_eq!(post(None).await.0, 401);
    assert_eq!(post(Some(tok("wrong"))).await.0, 401);
    let (st, body) = post(Some(tok("s"))).await;
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("maria"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn variables_export_omits_secrets_and_import_upserts() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"url","scope":"global","secure":false,"value":"https://a"})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"key","scope":"global","secure":true,"value":"hunter2"})).await;
    let ex = jget(&c, &format!("{base}/v1/variables-export")).await;
    assert!(!ex.to_string().contains("hunter2"), "{ex}");
    let other = serve(app(AppState::new())).await;
    let (st, r) = jsend(&c, reqwest::Method::POST, &format!("{other}/v1/variables-import"), ex.clone()).await;
    assert_eq!((st, r["created"].clone(), r["skipped"].as_array().unwrap().len()), (200, json!(1), 1), "{r}");
    let (_, r2) = jsend(&c, reqwest::Method::POST, &format!("{other}/v1/variables-import"), json!({"variables":[{"name":"url","value":"https://b"}]})).await;
    assert_eq!((r2["created"].clone(), r2["updated"].clone()), (json!(0), json!(1)));
    let list = jget(&c, &format!("{other}/v1/variables")).await;
    assert_eq!(list["items"][0]["value"], "https://b");
}

#[tokio::test(flavor = "multi_thread")]
async fn db_trigger_runs_once_per_new_row() {
    let Ok(url) = std::env::var("AINTEGRA_TEST_DATABASE_URL") else { eprintln!("skipped: no AINTEGRA_TEST_DATABASE_URL"); return };
    use aintegra_agent_sdk::{Agent, AgentCtx, NullSink};
    let ctx = |cfg: Value| AgentCtx { task_id: "t".into(), attempt: 1, config: cfg, vars: json!({}), props: json!({}), scope: json!({}), log: std::sync::Arc::new(NullSink), script: std::sync::Arc::new(aintegra_script::QuickJs::default()), tools: None };
    let sql = |q: &str| { let c = ctx(json!({"url": url, "query": q})); async move { aintegra_agents::db::PgQuery.execute(&c, aintegra_core::Envelope::new("e", json!(null))).await.unwrap(); } };
    sql("DROP TABLE IF EXISTS trig_orders").await;
    sql("CREATE TABLE trig_orders(id serial primary key, item text)").await;
    sql("INSERT INTO trig_orders(item) VALUES ('old')").await;
    let st = AppState::new();
    aintegra_api::scheduler::spawn(st.clone());
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    // the database URL comes from a connection, as the designer's connection picker sets it up
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/connections"), json!({"name":"trig-db","kind":"postgres","config":{},"secrets":{"url": url}})).await;
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"dbp","mode":"async","nodes":[
        {"id":"t","type":"trigger.db","config":{"connection":"trig-db","query":"SELECT id, item FROM trig_orders WHERE ($1::int IS NULL OR id > $1::int) ORDER BY id","cursor_column":"id","from":"now","poll_ms":200}},
        {"id":"m","type":"data.map","config":{"mapping":{"got":"${body.item}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await; // first poll records the mark and skips 'old'
    sql("INSERT INTO trig_orders(item) VALUES ('a'), ('b')").await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    sql("INSERT INTO trig_orders(item) VALUES ('c')").await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let ex = jget(&c, &format!("{base}/v1/executions?workflow_id={id}")).await;
    assert_eq!(ex["items"].as_array().unwrap().len(), 3, "{ex}");
    sql("DROP TABLE trig_orders").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn environment_variables_override_globals() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    for (scope, v) in [("global", "dev-host"), ("env:prod", "prod-host")] { jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"host","scope":scope,"secure":false,"value":v})).await; }
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"envs","mode":"sync","nodes":[
        {"id":"t","type":"trigger.webhook","config":{"path":"/envs","method":"POST"}},{"id":"r","type":"flow.respond","config":{"status":200,"body":{"host":"${global.host}"}}}],"edges":[["t","r"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    let (_, manual) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{}})).await;
    assert_eq!(manual["output"]["host"], "dev-host", "{manual}"); // manual runs use env dev: no env layer, the global applies
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"prod"})).await;
    let r = c.post(format!("{base}/hooks/envs")).body("{}").send().await.unwrap().text().await.unwrap();
    assert!(r.contains("prod-host"), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn webhooks_get_429_when_too_many_executions_are_running() {
    let mut st = AppState::new();
    st.max_running = Some(1);
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"slow","mode":"sync","nodes":[
        {"id":"t","type":"trigger.webhook","config":{"path":"/slow","method":"POST"}},{"id":"d","type":"flow.delay","config":{"ms":800}},{"id":"r","type":"flow.respond","config":{"status":200,"body":"done"}}],"edges":[["t","d"],["d","r"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    let first = { let (c, b) = (c.clone(), base.clone()); tokio::spawn(async move { c.post(format!("{b}/hooks/slow")).body("{}").send().await.unwrap().status().as_u16() }) };
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let r = c.post(format!("{base}/hooks/slow")).body("{}").send().await.unwrap();
    assert_eq!((r.status().as_u16(), r.headers().get("retry-after").map(|v| v.to_str().unwrap().to_string())), (429, Some("1".into())));
    assert_eq!(first.await.unwrap(), 200);
    assert_eq!(c.post(format!("{base}/hooks/slow")).body("{}").send().await.unwrap().status().as_u16(), 200); // capacity is free again
    assert!(c.get(format!("{base}/metrics")).send().await.unwrap().text().await.unwrap().contains("aintegra_running_executions 0"));
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_runs_can_pick_the_environment() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    for (scope, v) in [("global", "g"), ("env:test", "t")] { jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"x","scope":scope,"secure":false,"value":v})).await; }
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"pick","mode":"sync","nodes":[{"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"x":"${global.x}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap();
    let run = |env: Option<&str>| { let (c, u) = (c.clone(), format!("{base}/v1/workflows/{id}/run")); let b = match env { Some(e) => json!({"body":{},"env":e}), None => json!({"body":{}}) }; async move { jsend(&c, reqwest::Method::POST, &u, b).await.1 } };
    assert_eq!(run(None).await["output"]["x"], "g");
    assert_eq!(run(Some("test")).await["output"]["x"], "t");
}

#[tokio::test(flavor = "multi_thread")]
async fn erasing_an_execution_removes_it_and_needs_admin() {
    let mut st = AppState::new();
    st.tokens = std::sync::Arc::new(vec![("e".into(), aintegra_api::Role::Editor, "te".into()), ("a".into(), aintegra_api::Role::Admin, "ta".into())]);
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let with = |t: &str| { let mut h = reqwest::header::HeaderMap::new(); h.insert("authorization", format!("Bearer {t}").parse().unwrap()); reqwest::Client::builder().default_headers(h).build().unwrap() };
    let (ed, ad) = (with("te"), with("ta"));
    let (_, w) = jsend(&ed, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"pii","nodes":[{"id":"t","type":"trigger.manual"}]})).await;
    let wid = w["summary"]["id"].as_str().unwrap();
    let (_, r) = jsend(&ed, reqwest::Method::POST, &format!("{base}/v1/workflows/{wid}/run"), json!({"body":{"ssn":"123"}})).await;
    let eid = r["execution_id"].as_str().unwrap();
    assert_eq!(ed.delete(format!("{base}/v1/executions/{eid}")).send().await.unwrap().status().as_u16(), 403);
    assert_eq!(ad.delete(format!("{base}/v1/executions/{eid}")).send().await.unwrap().status().as_u16(), 204);
    assert_eq!(ad.get(format!("{base}/v1/executions/{eid}")).send().await.unwrap().status().as_u16(), 404);
    assert_eq!(ad.delete(format!("{base}/v1/executions/{eid}")).send().await.unwrap().status().as_u16(), 404);
    assert!(jget(&ad, &format!("{base}/v1/audit")).await.to_string().contains("execution.erase"));
    let _ = c;
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_executions_are_emailed_when_smtp_is_configured() {
    let (Ok(smtp), Ok(api)) = (std::env::var("AINTEGRA_TEST_SMTP"), std::env::var("AINTEGRA_TEST_MAILPIT_API")) else { eprintln!("skipped: no AINTEGRA_TEST_SMTP"); return };
    std::env::set_var("AINTEGRA_ALERT_SMTP", &smtp);
    std::env::set_var("AINTEGRA_ALERT_EMAIL_TO", "ops@example.org");
    let st = AppState::new();
    aintegra_api::alerts::spawn(st.clone(), None);
    let base = serve(app(st)).await;
    let c = reqwest::Client::new();
    let name = format!("MailFragile{}", std::process::id());
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name": name, "mode":"sync",
        "nodes":[{"id":"t","type":"trigger.manual"},{"id":"h","type":"http.request","config":{"url":"http://127.0.0.1:1/x"}}],"edges":[["t","h"]]})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{}/run", w["summary"]["id"].as_str().unwrap()), json!({"body":{}})).await;
    let mut n = 0;
    for _ in 0..60 {
        let l: Value = c.get(format!("http://{api}/api/v1/search?query=subject:{name}")).send().await.unwrap().json().await.unwrap();
        n = l["messages_count"].as_i64().unwrap_or(0);
        if n > 0 { break; }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(n, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn gitops_snapshot_round_trips_between_servers() {
    let (a, b) = (serve(app(AppState::new())).await, serve(app(AppState::new())).await);
    let c = reqwest::Client::new();
    jsend(&c, reqwest::Method::POST, &format!("{a}/v1/workflows"), json!({"name":"one","nodes":[{"id":"t","type":"trigger.manual"}]})).await;
    jsend(&c, reqwest::Method::POST, &format!("{a}/v1/variables"), json!({"id":"","name":"region","scope":"global","value":"eu"})).await;
    jsend(&c, reqwest::Method::POST, &format!("{a}/v1/variables"), json!({"id":"","name":"pw","scope":"global","secure":true,"value":"s3"})).await;
    let snap = jget(&c, &format!("{a}/v1/gitops/export")).await;
    assert!(!snap.to_string().contains("s3"), "secure values must not be exported");
    let (st, r) = jsend(&c, reqwest::Method::POST, &format!("{b}/v1/gitops/import"), snap.clone()).await;
    assert_eq!((st, r["workflows"]["created"].clone()), (200, json!(1)), "{r}");
    let (_, r2) = jsend(&c, reqwest::Method::POST, &format!("{b}/v1/gitops/import"), snap).await;
    assert_eq!((r2["workflows"]["created"].clone(), r2["workflows"]["updated"].clone()), (json!(0), json!(1)), "{r2}");
    assert_eq!(jget(&c, &format!("{b}/v1/workflows")).await["items"].as_array().unwrap().len(), 1);
    assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{b}/v1/gitops/import"), json!({"workflows":[{"id":"x"}]})).await.0, 400);
}

async fn grpc_call(addr: std::net::SocketAddr, token: Option<&str>, agent: &str, req: Value) -> Result<aintegra_api::grpc::ExecuteResponse, tonic::Status> {
    let ch = tonic::transport::Endpoint::from_shared(format!("http://{addr}")).unwrap().connect().await.unwrap();
    let mut g = tonic::client::Grpc::new(ch);
    g.ready().await.unwrap();
    let mut r = tonic::Request::new(aintegra_api::grpc::ExecuteRequest { agent_type: agent.into(), request_json: req.to_string() });
    if let Some(t) = token { r.metadata_mut().insert("authorization", format!("Bearer {t}").parse().unwrap()); }
    let codec = tonic_prost::ProstCodec::<aintegra_api::grpc::ExecuteRequest, aintegra_api::grpc::ExecuteResponse>::default();
    g.unary(r, "/aintegra.Bridge/Execute".parse().unwrap(), codec).await.map(|r| r.into_inner())
}

#[tokio::test(flavor = "multi_thread")]
async fn grpc_bridge_executes_agents_and_checks_tokens() {
    let mut st = AppState::new();
    st.tokens = std::sync::Arc::new(vec![("v".into(), aintegra_api::Role::Viewer, "tv".into()), ("e".into(), aintegra_api::Role::Editor, "te".into())]);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap(); drop(l);
    aintegra_api::grpc::spawn(st, addr);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let ok = grpc_call(addr, Some("te"), "data.transform", json!({"body": {"a": 1}, "config": {"expression": "{\"b\": a + 1}"}})).await.unwrap();
    assert_eq!(ok.error_code, "", "{ok:?}");
    assert!(ok.body_json.contains("\"b\":2") || ok.body_json.contains("\"b\": 2"), "{}", ok.body_json);
    let bad = grpc_call(addr, Some("te"), "nope.agent", json!({})).await.unwrap();
    assert_eq!(bad.error_code, "NOT_FOUND");
    assert_eq!(grpc_call(addr, None, "data.transform", json!({})).await.unwrap_err().code(), tonic::Code::Unauthenticated);
    assert_eq!(grpc_call(addr, Some("tv"), "data.transform", json!({})).await.unwrap_err().code(), tonic::Code::PermissionDenied);
}

#[tokio::test(flavor = "multi_thread")]
async fn grpc_bridge_serves_tls() {
    use tonic::transport::{Certificate, ClientTlsConfig, Endpoint};
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap(); drop(l);
    aintegra_api::grpc::spawn_tls(AppState::new(), addr, Some(aintegra_api::grpc::Tls { cert: format!("{dir}/grpc-test.crt"), key: format!("{dir}/grpc-test.key"), client_ca: None }));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let ca = Certificate::from_pem(std::fs::read(format!("{dir}/grpc-test.crt")).unwrap());
    let ch = Endpoint::from_shared(format!("https://localhost:{}", addr.port())).unwrap().tls_config(ClientTlsConfig::new().ca_certificate(ca).domain_name("localhost")).unwrap().connect().await.unwrap();
    let mut g = tonic::client::Grpc::new(ch);
    g.ready().await.unwrap();
    let codec = tonic_prost::ProstCodec::<aintegra_api::grpc::ExecuteRequest, aintegra_api::grpc::ExecuteResponse>::default();
    let r = g.unary(tonic::Request::new(aintegra_api::grpc::ExecuteRequest { agent_type: "data.transform".into(), request_json: json!({"body": {"a": 1}, "config": {"expression": "a + 1"}}).to_string() }), "/aintegra.Bridge/Execute".parse().unwrap(), codec).await.unwrap().into_inner();
    assert_eq!(r.error_code, "", "{r:?}");
    // a plaintext client cannot talk to the TLS port
    let plain = Endpoint::from_shared(format!("http://{addr}")).unwrap().connect().await;
    if let Ok(ch) = plain { let mut g = tonic::client::Grpc::new(ch); assert!(g.ready().await.is_err() || {
        let codec = tonic_prost::ProstCodec::<aintegra_api::grpc::ExecuteRequest, aintegra_api::grpc::ExecuteResponse>::default();
        g.unary(tonic::Request::new(aintegra_api::grpc::ExecuteRequest::default()), "/aintegra.Bridge/Execute".parse().unwrap(), codec).await.is_err() }); }
}

#[tokio::test(flavor = "multi_thread")]
async fn grpc_bridge_requires_a_client_certificate_when_configured() {
    use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap(); drop(l);
    aintegra_api::grpc::spawn_tls(AppState::new(), addr, Some(aintegra_api::grpc::Tls { cert: format!("{dir}/grpc-test.crt"), key: format!("{dir}/grpc-test.key"), client_ca: Some(format!("{dir}/mtls-ca.crt")) }));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let rd = |f: &str| std::fs::read(format!("{dir}/{f}")).unwrap();
    let call = |tls: ClientTlsConfig| async move {
        let ch = Endpoint::from_shared(format!("https://localhost:{}", addr.port())).unwrap().tls_config(tls).unwrap().connect().await.map_err(|e| e.to_string())?;
        let mut g = tonic::client::Grpc::new(ch);
        g.ready().await.map_err(|e| e.to_string())?;
        let codec = tonic_prost::ProstCodec::<aintegra_api::grpc::ExecuteRequest, aintegra_api::grpc::ExecuteResponse>::default();
        g.unary(tonic::Request::new(aintegra_api::grpc::ExecuteRequest { agent_type: "data.transform".into(), request_json: json!({"body": 1, "config": {"expression": "$"}}).to_string() }), "/aintegra.Bridge/Execute".parse().unwrap(), codec).await.map(|r| r.into_inner()).map_err(|e| e.to_string())
    };
    let base = || ClientTlsConfig::new().ca_certificate(Certificate::from_pem(rd("grpc-test.crt"))).domain_name("localhost");
    let ok = call(base().identity(Identity::from_pem(rd("mtls-client.crt"), rd("mtls-client.key")))).await.unwrap();
    assert_eq!(ok.error_code, "", "{ok:?}");
    assert!(call(base()).await.is_err(), "a client without a certificate must be refused");
}

#[tokio::test(flavor = "multi_thread")]
async fn tenants_have_separate_data_and_credentials() {
    let mut acme = AppState::new();
    acme.tenant = "acme".into();
    acme.tokens = std::sync::Arc::new(vec![("a".into(), aintegra_api::Role::Admin, "acme-token".into())]);
    let mut other = AppState::new();
    other.tenant = "globex".into(); // no credentials: must refuse management calls
    let mut def = AppState::new();
    def.tokens = std::sync::Arc::new(vec![("d".into(), aintegra_api::Role::Admin, "default-token".into())]);
    let base = serve(aintegra_api::app_multi(app(def), vec![("acme".into(), app(acme)), ("globex".into(), app(other))])).await;
    let with = |t: &str| { let mut h = reqwest::header::HeaderMap::new(); h.insert("authorization", format!("Bearer {t}").parse().unwrap()); reqwest::Client::builder().default_headers(h).build().unwrap() };
    let (d, a) = (with("default-token"), with("acme-token"));
    let wf = json!({"name":"only-acme","nodes":[{"id":"t","type":"trigger.manual"}]});
    assert_eq!(jsend(&a, reqwest::Method::POST, &format!("{base}/t/acme/v1/workflows"), wf.clone()).await.0, 201);
    // the header form reaches the same tenant
    let r = a.get(format!("{base}/v1/workflows")).header("x-aintegra-tenant", "acme").send().await.unwrap();
    assert_eq!(r.json::<Value>().await.unwrap()["items"].as_array().unwrap().len(), 1);
    // the default tenant does not see it
    assert_eq!(jget(&d, &format!("{base}/v1/workflows")).await["items"].as_array().unwrap().len(), 0);
    // credentials do not cross tenants
    assert_eq!(d.get(format!("{base}/t/acme/v1/workflows")).send().await.unwrap().status().as_u16(), 401);
    assert_eq!(a.get(format!("{base}/v1/workflows")).send().await.unwrap().status().as_u16(), 401);
    // a tenant without credentials is closed, and unknown tenants do not exist
    assert_eq!(reqwest::get(format!("{base}/t/globex/v1/workflows")).await.unwrap().status().as_u16(), 401);
    assert_eq!(reqwest::get(format!("{base}/t/nope/v1/workflows")).await.unwrap().status().as_u16(), 404);
    // query strings survive the prefix
    assert_eq!(a.get(format!("{base}/t/acme/v1/executions?limit=1")).send().await.unwrap().status().as_u16(), 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn deploy_checks_validation_mocks_and_supports_undeploy_and_restore() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"dep","mode":"sync","nodes":[
        {"id":"t","type":"trigger.webhook","config":{"path":"/dep-xml","method":"POST"}},
        {"id":"m","type":"data.map","config":{"mapping":{"name":"${body.order.name}","orig":"${header.content-type-original}"}},"mock":{"enabled":true,"data":{"x":1}}},
        {"id":"r","type":"flow.respond","config":{"body":"${body}"}}],"edges":[["t","m"],["m","r"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap().to_string();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    // mocks are refused in prod, for deployments and for manual runs
    let (st, e) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"prod"})).await;
    assert_eq!((st, e["error"]["code"].as_str()), (422, Some("MOCKS_IN_PROD")), "{e}");
    assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"mocks":true,"env":"prod"})).await.0, 422);
    let (st, d) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    assert_eq!(st, 201, "{d}");
    // an XML webhook body reaches the tasks as JSON
    let r = c.post(format!("{base}/hooks/dep-xml")).header("content-type", "application/xml").body("<order><name>ana</name></order>").send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.json::<Value>().await.unwrap(), json!({"name":"ana","orig":"xml"}));
    let r = c.post(format!("{base}/hooks/dep-xml")).header("content-type", "application/xml").body("<order><name>").send().await.unwrap();
    assert_eq!(r.status(), 400);
    // undeploy removes the route
    let (st, u) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/deployments/{}/undeploy", d["id"].as_str().unwrap()), json!({})).await;
    assert_eq!((st, u["status"].as_str()), (200, Some("undeployed")));
    assert_eq!(c.post(format!("{base}/hooks/dep-xml")).body("{}").send().await.unwrap().status(), 404);
    assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{base}/v1/deployments/{}/undeploy", d["id"].as_str().unwrap()), json!({})).await.0, 409);
    // an invalid version cannot be deployed
    jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/workflows/{id}"), json!({"name":"dep","nodes":[{"id":"x","type":"no.such.agent"}]})).await;
    let (_, p) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    let v2 = p["version"].as_u64().unwrap_or(0);
    if v2 == 2 { assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":2,"env":"dev"})).await.0, 422); }
    // the draft can be restored from version 1, and compared with it
    let (st, rs) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/versions/1/restore"), json!({})).await;
    assert_eq!(st, 200, "{rs}");
    assert_eq!(rs["draft"]["nodes"].as_array().unwrap().len(), 3);
    let d = jget(&c, &format!("{base}/v1/workflows/{id}/diff?from=1&to=0")).await;
    assert!(d["nodes"]["added"].as_array().unwrap().is_empty() && d["nodes"]["removed"].as_array().unwrap().is_empty(), "{d}");
}

#[tokio::test(flavor = "multi_thread")]
async fn script_test_pane_runs_js_and_jsonata() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/scripts/test"), json!({"code":"log.info('n is', body.n); return body.n * 2","body":{"n":4}})).await;
    assert_eq!((r["ok"].as_bool(), r["value"].clone()), (Some(true), json!(8)), "{r}");
    assert_eq!(r["logs"][0]["message"], "n is 4");
    let (_, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/scripts/test"), json!({"language":"jsonata","code":"$sum(items.qty)","body":{"items":[{"qty":2},{"qty":3}]}})).await;
    assert_eq!(r["value"], 5, "{r}");
    let (_, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/scripts/test"), json!({"code":"throw new Error('bad')"})).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("bad"));
}

#[tokio::test(flavor = "multi_thread")]
async fn executions_page_and_search_and_subflows_run_through_the_server() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, child) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"Pricing","nodes":[{"id":"m","type":"data.map","config":{"mapping":{"total":"{{ body.qty * 10 }}","region":"${global.region}"}}}]})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"region","scope":"global","value":"eu"})).await;
    let (_, parent) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"Order","mode":"sync","nodes":[{"id":"t","type":"trigger.manual"},{"id":"c","type":"flow.subflow","config":{"workflow":"Pricing"}}],"edges":[["t","c"]]})).await;
    let (st, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{}/run", parent["summary"]["id"].as_str().unwrap()), json!({"body":{"qty":3}})).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["output"], json!({"total": 30, "region": "eu"}), "{r}");
    let _ = child;
    let l = jget(&c, &format!("{base}/v1/executions?q=pric")).await;
    assert_eq!(l["total"], 1, "{l}");
    assert!(l["items"][0]["trigger"].as_str().unwrap().starts_with("subflow:"));
    let p = jget(&c, &format!("{base}/v1/executions?limit=1&offset=1")).await;
    assert_eq!((p["total"].as_u64(), p["items"].as_array().unwrap().len()), (Some(2), 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn validate_checks_an_unsaved_design_and_flags_unknown_references() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"name":"region","value":"eu"})).await;
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"refs","nodes":[{"id":"t","type":"trigger.manual"}]})).await;
    let id = w["summary"]["id"].as_str().unwrap().to_string();
    // the posted design is checked, not the saved draft
    let doc = json!({"nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"m","type":"data.map","config":{"mapping":{"a":"${global.region}","b":"${var.nope}","c":"${task.ghost.x}","d":"${var.nope | 'x'}","e":"${task.t.out}"}}}],
        "edges":[["t","m"]]});
    let (st, v) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/validate"), doc).await;
    assert_eq!(st, 200, "{v}");
    let warns: Vec<String> = v["issues"].as_array().unwrap().iter().filter(|i| i["node"] == "m").map(|i| i["message"].as_str().unwrap().to_string()).collect();
    assert_eq!(warns.len(), 2, "{v}");
    assert!(warns.iter().any(|w| w.contains("var.nope")) && warns.iter().any(|w| w.contains("task.ghost")), "{warns:?}");
    // an empty body validates the saved draft, which has no references
    let (_, v) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/validate"), json!({})).await;
    assert!(v["issues"].as_array().unwrap().iter().all(|i| i["node"] != "m"), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_fill_task_settings_keep_secrets_masked_and_can_be_tested() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let port = base.rsplit(':').next().unwrap().to_string();
    let (st, conn) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/connections"), json!({"name":"crm","kind":"generic","config":{"host":"127.0.0.1","port":port,"mapping":{"region":"eu"}},"secrets":{"mapping.token":"S3CRET-T0K"}})).await;
    assert_eq!(st, 201, "{conn}");
    assert_eq!(conn["secrets"]["mapping.token"], "••••••");
    let id = conn["id"].as_str().unwrap().to_string();
    // a task that names the connection gets its settings; the secret resolves at run time and is masked in the output
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"uses-crm","mode":"sync","nodes":[
        {"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"connection":"crm","mapping":{"n":"${body.n}"}}}],"edges":[["t","m"]]})).await;
    let wf = w["summary"]["id"].as_str().unwrap().to_string();
    let (_, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/run"), json!({"body":{"n":1}})).await;
    assert_eq!(r["output"], json!({"n": 1, "region": "eu", "token": "••••••"}), "{r}");
    // the bridge (Camel runtime) applies connections too
    let (_, b) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/agents/data.map/execute"), json!({"body":{"n":2},"config":{"connection":"crm","mapping":{"n":"${body.n}"}}})).await;
    assert_eq!(b["body"]["token"], "••••••", "{b}");
    // listing shows who uses it; it cannot be deleted while in use
    let l = jget(&c, &format!("{base}/v1/connections")).await;
    assert_eq!(l["items"][0]["used_by"][0]["name"], "uses-crm");
    assert_eq!(c.delete(format!("{base}/v1/connections/{id}")).send().await.unwrap().status().as_u16(), 409);
    // an update that sends the mask keeps the stored secret
    jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/connections/{id}"), json!({"description":"CRM","secrets":{"mapping.token":"••••••"}})).await;
    let (_, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/run"), json!({"body":{"n":3}})).await;
    assert_eq!(r["output"]["token"], "••••••");
    // test connection: TCP reachability for generic connections
    let (_, t) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/connections/{id}/test"), json!({})).await;
    assert_eq!(t["ok"], true, "{t}");
    jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/connections/{id}"), json!({"config":{"host":"127.0.0.1","port":1}})).await;
    let (_, t) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/connections/{id}/test"), json!({})).await;
    assert_eq!(t["ok"], false, "{t}");
    // unknown connections are validation errors and block deploys
    let (_, v) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/validate"), json!({"nodes":[{"id":"m","type":"data.map","config":{"connection":"nope"}}]})).await;
    assert_eq!(v["valid"], false, "{v}");
    // GitOps carries connections without their secret values
    let snap = jget(&c, &format!("{base}/v1/gitops/export")).await;
    assert_eq!(snap["connections"][0]["secrets"]["mapping.token"], Value::Null);
    assert!(!snap.to_string().contains("S3CRET"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_execution_runs_again_from_the_failed_task() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"flaky","mode":"sync","nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"a","type":"data.map","config":{"mapping":{"n":"${body.n}"}}},
        {"id":"b","type":"data.map","config":{"mapping":{"n":"${body.n}","ok":"${global.ready}"}}}],
        "edges":[["t","a"],["a","b"]]})).await;
    let wf = w["summary"]["id"].as_str().unwrap().to_string();
    let (_, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/run"), json!({"body":{"n":7}})).await;
    let ex = r["execution_id"].as_str().unwrap().to_string();
    let e = jget(&c, &format!("{base}/v1/executions/{ex}")).await;
    assert_eq!((e["status"].as_str(), e["resumable"].as_bool(), e["resumed_at"].as_str()), (Some("failed"), Some(true), Some("b")), "{e}");
    let _ = r;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"name":"ready","value":true})).await;
    let (st, x) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/executions/{ex}/resume"), json!({})).await;
    assert_eq!((st, x["from_task"].as_str()), (202, Some("b")), "{x}");
    let id2 = x["execution_id"].as_str().unwrap().to_string();
    let mut done = Value::Null;
    for _ in 0..50 { done = jget(&c, &format!("{base}/v1/executions/{id2}")).await; if done["status"] != "running" { break; } tokio::time::sleep(std::time::Duration::from_millis(30)).await; }
    assert_eq!(done["status"], "succeeded", "{done}");
    assert_eq!(done["output"], json!({"n": 7, "ok": true}));
    assert_eq!(done["trigger"], format!("resume:{ex}"));
    let tasks = jget(&c, &format!("{base}/v1/executions/{id2}/tasks")).await;
    assert_eq!(tasks["items"].as_array().unwrap().len(), 1, "only the failed task ran: {tasks}");
    // a succeeded execution has nothing to continue
    assert_eq!(jsend(&c, reqwest::Method::POST, &format!("{base}/v1/executions/{id2}/resume"), json!({})).await.0, 409);
}

#[tokio::test(flavor = "multi_thread")]
async fn websocket_stream_etags_and_idempotency_keys() {
    use futures::StreamExt;
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"ws","mode":"sync","nodes":[
        {"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"n":"${body.n}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap().to_string();
    let (_, r) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{"n":1}})).await;
    let ex = r["execution_id"].as_str().unwrap();
    // WebSocket: replays the finished execution, then closes
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}/v1/executions/{ex}/ws", base.replace("http://", "ws://"))).await.unwrap();
    let mut kinds = vec![];
    while let Some(Ok(m)) = ws.next().await {
        if let tokio_tungstenite::tungstenite::Message::Text(t) = m { kinds.push(serde_json::from_str::<Value>(&t).unwrap()["kind"].as_str().unwrap().to_string()); }
    }
    assert_eq!(kinds.first().map(String::as_str), Some("execution.started"));
    assert_eq!(kinds.last().map(String::as_str), Some("execution.finished"));
    // level filter
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}/v1/executions/{ex}/ws?level=error", base.replace("http://", "ws://"))).await.unwrap();
    let mut n = 0; while let Some(Ok(m)) = ws.next().await { if m.is_text() { n += 1; } }
    assert_eq!(n, 0, "a successful run has no error events");

    // ETag / If-None-Match / If-Match
    let g = c.get(format!("{base}/v1/workflows/{id}")).send().await.unwrap();
    let tag = g.headers()["etag"].to_str().unwrap().to_string();
    assert_eq!(c.get(format!("{base}/v1/workflows/{id}")).header("if-none-match", &tag).send().await.unwrap().status().as_u16(), 304);
    let doc = json!({"name":"ws","nodes":[{"id":"t","type":"trigger.manual"}]});
    let ok = c.put(format!("{base}/v1/workflows/{id}")).header("if-match", &tag).json(&doc).send().await.unwrap();
    assert_eq!(ok.status().as_u16(), 200);
    let stale = c.put(format!("{base}/v1/workflows/{id}")).header("if-match", &tag).json(&doc).send().await.unwrap();
    assert_eq!(stale.status().as_u16(), 412, "a save based on an old version is refused");

    // Idempotency-Key: the same key returns the first answer instead of a second execution
    let run = |k: &str| c.post(format!("{base}/v1/workflows/{id}/run")).header("idempotency-key", k).json(&json!({"body":{}})).send();
    let a: Value = run("k-1").await.unwrap().json().await.unwrap();
    let b: Value = run("k-1").await.unwrap().json().await.unwrap();
    let other: Value = run("k-2").await.unwrap().json().await.unwrap();
    assert_eq!(a["execution_id"], b["execution_id"]);
    assert_ne!(a["execution_id"], other["execution_id"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn mapper_samples_and_expression_preview() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"name":"api_key","secure":true,"value":"K3Y-VALUE"})).await;
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"name":"region","value":"eu"})).await;
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"mapper","mode":"sync","nodes":[
        {"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"sku":"${body.items[0].sku}"}}}],"edges":[["t","m"]]})).await;
    let wf = w["summary"]["id"].as_str().unwrap().to_string();
    jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/run"), json!({"body":{"items":[{"sku":"A-1","qty":"3"}]}})).await;
    // the last run gives each task's input body and output, for the mapper's source tree
    let s = jget(&c, &format!("{base}/v1/workflows/{wf}/samples")).await;
    assert_eq!(s["nodes"]["m"]["input"]["items"][0]["sku"], "A-1", "{s}");
    assert_eq!(s["nodes"]["m"]["output"], json!({"sku": "A-1"}), "{s}");
    // preview: references, defaults, scripts and task outputs resolve against the sample; secrets stay masked
    let (st, p) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/expressions/preview"), json!({"workflow_id": wf, "body": {"items":[{"sku":"A-1","qty":"3"}]},
        "tasks": {"m": {"sku": "A-1"}}, "values": {"sku": "${body.items[0].sku}", "qty": "{{ Number(body.items[0].qty) }}", "missing": "${body.nope | 'n/a'}",
        "region": "${global.region}", "key": "${secret.api_key}", "prev": "${task.m.output.sku}", "bad": "${body.nope}"}})).await;
    assert_eq!(st, 200, "{p}");
    let v = &p["values"];
    assert_eq!((v["sku"]["value"].clone(), v["qty"]["value"].clone(), v["missing"]["value"].clone()), (json!("A-1"), json!(3), json!("n/a")), "{p}");
    assert_eq!((v["region"]["value"].clone(), v["key"]["value"].clone(), v["prev"]["value"].clone()), (json!("eu"), json!("••••••"), json!("A-1")), "{p}");
    assert!(v["bad"]["error"].is_string(), "{p}");
    assert!(!p.to_string().contains("K3Y-VALUE"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_in_use_cannot_be_renamed() {
    let base = serve(app(AppState::new())).await;
    let c = reqwest::Client::new();
    let (_, conn) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/connections"), json!({"name":"db","kind":"postgres","config":{},"secrets":{"url":"postgres://x"}})).await;
    let id = conn["id"].as_str().unwrap().to_string();
    let (st, _) = jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/connections/{id}"), json!({"name":"db2"})).await;
    assert_eq!(st, 200, "unused connections can be renamed");
    let (_, w) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"q","mode":"sync","nodes":[
        {"id":"t","type":"trigger.manual"},{"id":"q","type":"db.postgres","config":{"connection":"db2","query":"select 1"}}],"edges":[["t","q"]]})).await;
    // the connection provides the required `url`: the task is valid and can be published
    let wf = w["summary"]["id"].as_str().unwrap().to_string();
    let (_, v) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/validate"), json!({})).await;
    assert_eq!(v["valid"], true, "{v}");
    let (st, p) = jsend(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/publish"), json!({})).await;
    assert_eq!(st, 201, "{p}");
    let (st, e) = jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/connections/{id}"), json!({"name":"db3"})).await;
    assert_eq!((st, e["error"]["code"].as_str()), (409, Some("IN_USE")), "{e}");
    let (st, _) = jsend(&c, reqwest::Method::PUT, &format!("{base}/v1/connections/{id}"), json!({"name":"db2","description":"same name is fine"})).await;
    assert_eq!(st, 200);
}
