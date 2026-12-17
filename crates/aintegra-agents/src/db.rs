//! `db.postgres`: run a parameterised SQL statement. SELECT/WITH queries return the rows as a JSON array
//! (converted by PostgreSQL itself, so every column type maps correctly); other statements return the
//! affected row count. Parameters are bound by JSON type — cast in SQL when needed (`$1::int`).
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{collections::HashMap, sync::Mutex, time::Duration};

pub fn register(r: &mut Registry) { r.register(PgQuery); }

static POOLS: Mutex<Option<HashMap<String, PgPool>>> = Mutex::new(None);

async fn pool(url: &str) -> Result<PgPool, AgentError> {
    if let Some(p) = POOLS.lock().unwrap().as_ref().and_then(|m| m.get(url)) { return Ok(p.clone()); }
    let p = PgPoolOptions::new().max_connections(5).acquire_timeout(Duration::from_secs(3)).connect(url).await
        .map_err(|e| AgentError::new("DB_CONNECT", format!("cannot connect: {}", sanitize(&e.to_string(), url))).retryable())?;
    POOLS.lock().unwrap().get_or_insert_with(HashMap::new).insert(url.to_string(), p.clone());
    Ok(p)
}

/// Never echo the connection string (it contains the password) in errors.
fn sanitize(msg: &str, url: &str) -> String { msg.replace(url, "<url>") }

pub struct PgQuery;
#[async_trait]
impl Agent for PgQuery {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("db.postgres", "PostgreSQL", "Connectors", "Run a SQL statement with bound parameters")
            .schema(json!({"type":"object","required":["url","query"],"properties":{"url":{"type":"string","description":"postgres://user:pass@host/db — use ${secret.name}"},"query":{"type":"string"},"params":{"type":"array"}}}))
            .raw(&["query"])
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        if c.get("url").and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push("`url` is required".to_string()); }
        if c.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() { e.push("`query` is required".to_string()); }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let url = ctx.require_str("url")?.to_string();
        let sql = ctx.require_str("query")?.trim().trim_end_matches(';').to_string();
        let params = ctx.config.get("params").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        let is_select = { let l = sql.to_ascii_lowercase(); l.starts_with("select") || l.starts_with("with") };
        let pool = pool(&url).await?;
        let stmt = if is_select { format!("SELECT coalesce(json_agg(t), '[]'::json) FROM ({sql}) t") } else { sql.clone() };
        let mut q = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(sqlx::AssertSqlSafe(stmt.clone()));
        let mut e = sqlx::query(sqlx::AssertSqlSafe(stmt));
        macro_rules! bind { ($p:expr) => { match $p { Value::Null => { q = q.bind(None::<String>); e = e.bind(None::<String>); }
            Value::Bool(b) => { q = q.bind(*b); e = e.bind(*b); }
            Value::Number(n) if n.is_i64() => { q = q.bind(n.as_i64()); e = e.bind(n.as_i64()); }
            Value::Number(n) => { q = q.bind(n.as_f64()); e = e.bind(n.as_f64()); }
            Value::String(s) => { q = q.bind(s.clone()); e = e.bind(s.clone()); }
            o => { q = q.bind(sqlx::types::Json(o.clone())); e = e.bind(sqlx::types::Json(o.clone())); } } } }
        for p in &params { bind!(p); }
        ctx.info(format!("{} ({} param(s))", sql.lines().next().unwrap_or("").chars().take(80).collect::<String>(), params.len()));
        let map = |err: sqlx::Error| {
            let retry = matches!(err, sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed);
            let ae = AgentError::new(if retry { "DB_UNAVAILABLE" } else { "DB_ERROR" }, sanitize(&err.to_string(), &url));
            if retry { ae.retryable() } else { ae }
        };
        if is_select {
            let rows = q.fetch_one(&pool).await.map_err(map)?.0;
            ctx.info(format!("{} row(s)", rows.as_array().map(|a| a.len()).unwrap_or(0)));
            Ok(input.with_body(rows))
        } else {
            let r = e.execute(&pool).await.map_err(map)?;
            Ok(input.with_body(json!({"rows_affected": r.rows_affected()})))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[tokio::test]
    async fn select_and_dml_against_real_postgres() {
        let Ok(url) = std::env::var("AINTEGRA_TEST_DATABASE_URL") else { eprintln!("skipped: no AINTEGRA_TEST_DATABASE_URL"); return };
        let run = |cfg: Value| { let c = ctx(cfg); async move { PgQuery.execute(&c, Envelope::new("e", json!(null))).await } };
        run(json!({"url": url, "query": "DROP TABLE IF EXISTS agent_test"})).await.unwrap();
        run(json!({"url": url, "query": "CREATE TABLE agent_test(id int, name text, meta jsonb)"})).await.unwrap();
        let ins = run(json!({"url": url, "query": "INSERT INTO agent_test VALUES ($1::int, $2, $3)", "params": [1, "ana", {"vip": true}]})).await.unwrap();
        assert_eq!(ins.body, json!({"rows_affected": 1}));
        let sel = run(json!({"url": url, "query": "SELECT id, name, meta FROM agent_test WHERE name = $1", "params": ["ana"]})).await.unwrap();
        assert_eq!(sel.body, json!([{"id": 1, "name": "ana", "meta": {"vip": true}}]));
        let none = run(json!({"url": url, "query": "select * from agent_test where id = 99"})).await.unwrap();
        assert_eq!(none.body, json!([]));
        let bad = run(json!({"url": url, "query": "SELECT nope FROM agent_test"})).await.unwrap_err();
        assert_eq!((bad.code.as_str(), bad.retryable), ("DB_ERROR", false));
        run(json!({"url": url, "query": "DROP TABLE agent_test"})).await.unwrap();
    }

    #[tokio::test]
    async fn connection_error_is_retryable_and_hides_the_password() {
        let url = "postgres://u:hunter2@127.0.0.1:1/db";
        let e = PgQuery.execute(&ctx(json!({"url": url, "query": "select 1"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable && !e.message.contains("hunter2"), "{}", e.message);
    }
}
