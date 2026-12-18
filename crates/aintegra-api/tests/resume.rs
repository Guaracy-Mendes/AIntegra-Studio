//! Crash recovery and connections at rest. Needs AINTEGRA_TEST_DATABASE_URL; uses its own tenant so it never touches other tests' rows.
use aintegra_api::{app, pg::{Crypto, Pg}, AppState};
use serde_json::{json, Value};
use std::time::Duration;

const TENANT: &str = "resume-test";

async fn serve(router: axum::Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    format!("http://{a}")
}
async fn send(c: &reqwest::Client, m: reqwest::Method, u: &str, b: Value) -> (u16, Value) {
    let r = c.request(m, u).header("content-type", "application/json").body(b.to_string()).send().await.unwrap();
    (r.status().as_u16(), serde_json::from_str(&r.text().await.unwrap()).unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_server_continues_running_executions_from_their_checkpoint() {
    let Ok(url) = std::env::var("AINTEGRA_TEST_DATABASE_URL") else { eprintln!("skipped: no AINTEGRA_TEST_DATABASE_URL"); return };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    sqlx::query("INSERT INTO tenant VALUES ($1,$1) ON CONFLICT DO NOTHING").bind(TENANT).execute(&pool).await.ok();
    for t in ["execution", "deployment", "workflow", "variable", "audit_log", "connection"] {
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {t} WHERE tenant_id = $1"))).bind(TENANT).execute(&pool).await;
    }
    let crypto = std::sync::Arc::new(Crypto::from_secret("resume-key"));
    let c = reqwest::Client::new();

    // ---- first process: the execution is in the middle of a long delay when the "crash" happens
    let st = AppState::new();
    let pg = Pg::connect_tenant(&url, crypto.clone(), TENANT).await.unwrap();
    pg.attach(&st).await.unwrap();
    let base = serve(app(st.clone())).await;
    let (_, v) = send(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"name":"wait","value":60000})).await;
    let (_, w) = send(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"long","mode":"async","nodes":[
        {"id":"t","type":"trigger.manual"},
        {"id":"m","type":"data.map","config":{"mapping":{"n":"${body.n}"}}},
        {"id":"d","type":"flow.delay","config":{"ms":"${global.wait}"}},
        {"id":"r","type":"data.map","config":{"mapping":{"n":"${body.n}","first":"${task.m.output.n}","after":"resumed"}}}],
        "edges":[["t","m"],["m","d"],["d","r"]]})).await;
    let wf = w["summary"]["id"].as_str().unwrap().to_string();
    // connections are stored with their secrets encrypted
    let (st_code, conn) = send(&c, reqwest::Method::POST, &format!("{base}/v1/connections"), json!({"name":"main-db","kind":"postgres","secrets":{"url": url}})).await;
    assert_eq!(st_code, 201, "{conn}");
    let (_, run) = send(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{wf}/run"), json!({"body":{"n":5}})).await;
    let ex = run["execution_id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(400)).await;
    // the restarted server will find a short wait
    send(&c, reqwest::Method::PUT, &format!("{base}/v1/variables/{}", v["id"].as_str().unwrap()), json!({"value":10})).await;
    pg.flush().await;
    let row: (String, bool) = sqlx::query_as("SELECT e.status, c.data_enc IS NOT NULL FROM execution e JOIN checkpoint c ON c.execution_id = e.id WHERE e.id = $1").bind(&ex).fetch_one(&pool).await.unwrap();
    assert_eq!(row, ("running".into(), true));
    let enc: Vec<u8> = sqlx::query_scalar("SELECT secrets_enc FROM connection WHERE name='main-db' AND tenant_id=$1").bind(TENANT).fetch_one(&pool).await.unwrap();
    assert!(!String::from_utf8_lossy(&enc).contains("aintegra"), "connection secrets are encrypted at rest");

    // ---- second process on the same database
    let st2 = AppState::new();
    Pg::connect_tenant(&url, crypto.clone(), TENANT).await.unwrap().attach(&st2).await.unwrap();
    let mut status = String::new();
    for _ in 0..100 {
        if let Some(e) = st2.engine.store.get_exec(&ex) { status = serde_json::to_value(e.status).unwrap().as_str().unwrap().to_string(); if status != "running" { break; } }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(status, "succeeded");
    let e = st2.engine.store.get_exec(&ex).unwrap();
    assert_eq!(e.output, Some(json!({"n": 5, "first": 5, "after": "resumed"})), "the restored task output is available after the restart");
    let tasks: Vec<(String, String)> = st2.engine.store.tasks(&ex).into_iter().map(|t| (t.node_id, serde_json::to_value(t.status).unwrap().as_str().unwrap().to_string())).collect();
    assert_eq!(tasks.iter().filter(|(n, _)| n == "m").count(), 1, "the completed task did not run again: {tasks:?}");
    assert!(tasks.contains(&("d".into(), "failed".into())) && tasks.contains(&("d".into(), "succeeded".into())), "{tasks:?}");
    // the second process reads the connection back and can use it
    let base2 = serve(app(st2.clone())).await;
    let (_, list) = send(&c, reqwest::Method::GET, &format!("{base2}/v1/connections"), Value::Null).await;
    assert_eq!(list["items"][0]["secrets"]["url"], "••••••");
    let (_, t) = send(&c, reqwest::Method::POST, &format!("{base2}/v1/connections/{}/test", conn["id"].as_str().unwrap()), json!({})).await;
    assert_eq!(t["ok"], true, "{t}");
}
