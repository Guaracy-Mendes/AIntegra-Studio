//! Needs a database: set AINTEGRA_TEST_DATABASE_URL (e.g. postgres://aintegra:aintegra@localhost:55432/aintegra). Skipped otherwise.
use aintegra_api::{app, pg::{Crypto, Pg}, AppState};
use serde_json::{json, Value};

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
async fn state_survives_restart_and_secrets_are_encrypted_at_rest() {
    let Ok(url) = std::env::var("AINTEGRA_TEST_DATABASE_URL") else { eprintln!("skipped: no AINTEGRA_TEST_DATABASE_URL"); return };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    for t in ["task_event", "task_run", "execution", "deployment", "workflow_version", "workflow", "variable", "audit_log", "catalog_version"] {
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!("TRUNCATE {t} CASCADE"))).execute(&pool).await;
    }
    let c = reqwest::Client::new();

    // ---- first "process"
    let st = AppState::new();
    let pg = Pg::connect(&url, Crypto::from_secret("test-master-key")).await.unwrap();
    pg.attach(&st).await.unwrap();
    let base = serve(app(st)).await;
    let (_, v) = send(&c, reqwest::Method::POST, &format!("{base}/v1/variables"), json!({"id":"","name":"api_key","scope":"global","secure":true,"value":"TOP-SECRET-123"})).await;
    assert_eq!(v["value"], "••••••");
    let (_, w) = send(&c, reqwest::Method::POST, &format!("{base}/v1/workflows"), json!({"name":"durable","nodes":[
        {"id":"t","type":"trigger.manual"},{"id":"m","type":"data.map","config":{"mapping":{"k":"${secret.api_key}","n":"${body.n}"}}}],"edges":[["t","m"]]})).await;
    let id = w["summary"]["id"].as_str().unwrap().to_string();
    send(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/publish"), json!({})).await;
    send(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await;
    send(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/deploy"), json!({"version":1,"env":"dev"})).await; // supersedes the first
    let (_, run) = send(&c, reqwest::Method::POST, &format!("{base}/v1/workflows/{id}/run"), json!({"body":{"n":5}})).await;
    let ex = run["execution_id"].as_str().unwrap().to_string();
    let (_, cat) = send(&c, reqwest::Method::POST, &format!("{base}/v1/catalogs"), json!({"spec": r#"{"openapi":"3.0.0","info":{"title":"X","version":"1"},"paths":{"/a":{"get":{"operationId":"a","responses":{"200":{"description":"ok"}}}}}}"#})).await;
    assert_eq!(cat["version"], 1);
    pg.flush().await;

    // the secret is not stored in clear text
    let row: (Option<Value>, Option<Vec<u8>>) = sqlx::query_as("SELECT value, value_enc FROM variable WHERE name='api_key'").fetch_one(&pool).await.unwrap();
    assert!(row.0.is_none());
    assert!(!String::from_utf8_lossy(&row.1.unwrap()).contains("TOP-SECRET"));
    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM task_event WHERE data::text LIKE '%TOP-SECRET%'").fetch_one(&pool).await.unwrap();
    assert_eq!(leaked, 0);

    // ---- second "process": everything comes back
    let st2 = AppState::new();
    let pg2 = Pg::connect(&url, Crypto::from_secret("test-master-key")).await.unwrap();
    pg2.attach(&st2).await.unwrap();
    let base2 = serve(app(st2.clone())).await;
    let list: Value = c.get(format!("{base2}/v1/workflows")).send().await.unwrap().json().await.unwrap();
    assert_eq!(list["items"][0]["name"], "durable");
    assert_eq!(list["items"][0]["latest_version"], 1);
    let deps: Value = c.get(format!("{base2}/v1/deployments")).send().await.unwrap().json().await.unwrap();
    assert_eq!(deps["items"].as_array().unwrap().iter().filter(|d| d["status"] == "active").count(), 1);
    let tasks: Value = c.get(format!("{base2}/v1/executions/{ex}/tasks")).send().await.unwrap().json().await.unwrap();
    assert_eq!(tasks["items"].as_array().unwrap().len(), 2);
    let evs: Value = c.get(format!("{base2}/v1/executions/{ex}/events")).send().await.unwrap().json().await.unwrap();
    assert!(evs["items"].as_array().unwrap().len() >= 10);
    assert_eq!(c.get(format!("{base2}/v1/catalogs")).send().await.unwrap().json::<Value>().await.unwrap()["items"][0]["id"], "x");
    // the decrypted secret still works in a new run, and sequence numbers continue without clashing
    let (_, run2) = send(&c, reqwest::Method::POST, &format!("{base2}/v1/workflows/{id}/run"), json!({"body":{"n":6}})).await;
    assert_eq!(run2["status"], "succeeded", "{run2}");
    assert_eq!(run2["output"]["n"], 6);
    assert_eq!(run2["output"]["k"], "••••••");
    let (_, vars) = (0, c.get(format!("{base2}/v1/variables")).send().await.unwrap().json::<Value>().await.unwrap());
    assert_eq!(vars["items"][0]["value"], "••••••");

    // retention removes executions from memory and the database
    pg2.flush().await;
    assert!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM execution").fetch_one(&pool).await.unwrap() >= 2);
    assert!(st2.engine.purge_older_than(std::time::Duration::ZERO) >= 2);
    pg2.flush().await;
    for t in ["execution", "task_run", "task_event"] {
        assert_eq!(sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {t}"))).fetch_one(&pool).await.unwrap(), 0, "{t} not purged");
    }

    // a wrong master key cannot read the secret
    let st3 = AppState::new();
    Pg::connect(&url, Crypto::from_secret("another-key")).await.unwrap().attach(&st3).await.unwrap();
    assert!(st3.db.inner.read().unwrap().variables[0].value.is_null());
}
