//! `db.mysql`: MySQL / MariaDB queries with bound parameters. Rows come back as JSON objects.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use sqlx::{mysql::{MySqlPool, MySqlPoolOptions, MySqlRow}, Column, Row, TypeInfo};
use std::{collections::HashMap, sync::Mutex, time::Duration};

pub fn register(r: &mut Registry) { r.register(MySql); }

static POOLS: Mutex<Option<HashMap<String, MySqlPool>>> = Mutex::new(None);

async fn pool(url: &str) -> Result<MySqlPool, AgentError> {
    if let Some(p) = POOLS.lock().unwrap().as_ref().and_then(|m| m.get(url)) { return Ok(p.clone()); }
    let p = MySqlPoolOptions::new().max_connections(5).acquire_timeout(Duration::from_secs(3)).connect(url).await
        .map_err(|e| AgentError::new("DB_CONNECT", format!("cannot connect: {}", e.to_string().replace(url, "<url>"))).retryable())?;
    POOLS.lock().unwrap().get_or_insert_with(HashMap::new).insert(url.to_string(), p.clone());
    Ok(p)
}

fn cell(row: &MySqlRow, i: usize) -> Value {
    let ty = row.column(i).type_info().name().to_ascii_uppercase();
    macro_rules! get { ($t:ty) => { row.try_get::<Option<$t>, _>(i).ok().flatten().map(|v| json!(v)).unwrap_or(Value::Null) } }
    match ty.as_str() {
        "BOOLEAN" => get!(bool),
        "TINYINT" => get!(i8), "SMALLINT" => get!(i16), "INT" | "MEDIUMINT" => get!(i32), "BIGINT" => get!(i64),
        "TINYINT UNSIGNED" => get!(u8), "SMALLINT UNSIGNED" => get!(u16), "INT UNSIGNED" | "MEDIUMINT UNSIGNED" => get!(u32), "BIGINT UNSIGNED" => get!(u64),
        "FLOAT" => get!(f32), "DOUBLE" => get!(f64),
        "DECIMAL" => row.try_get::<Option<rust_decimal::Decimal>, _>(i).ok().flatten().map(|d| json!(d.to_string())).unwrap_or(Value::Null),
        "JSON" => row.try_get::<Option<Value>, _>(i).ok().flatten().unwrap_or(Value::Null),
        "DATETIME" | "TIMESTAMP" => row.try_get::<Option<chrono::NaiveDateTime>, _>(i).ok().flatten().map(|d| json!(d.format("%Y-%m-%dT%H:%M:%S").to_string())).unwrap_or(Value::Null),
        "DATE" => row.try_get::<Option<chrono::NaiveDate>, _>(i).ok().flatten().map(|d| json!(d.to_string())).unwrap_or(Value::Null),
        "TIME" => row.try_get::<Option<chrono::NaiveTime>, _>(i).ok().flatten().map(|d| json!(d.to_string())).unwrap_or(Value::Null),
        _ => row.try_get::<Option<String>, _>(i).ok().flatten().map(Value::String)
            .or_else(|| row.try_get::<Option<Vec<u8>>, _>(i).ok().flatten().map(|b| Value::String(String::from_utf8_lossy(&b).to_string()))).unwrap_or(Value::Null),
    }
}

pub struct MySql;
#[async_trait]
impl Agent for MySql {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("db.mysql", "MySQL / MariaDB", "Connectors", "Run a SQL statement with bound parameters")
            .schema(json!({"type":"object","required":["url","query"],"properties":{"url":{"type":"string","description":"mysql://user:pass@host/db — use ${secret.name}"},"query":{"type":"string"},"params":{"type":"array"},"max_rows":{"type":"integer"}}}))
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
        let l = sql.to_ascii_lowercase();
        let is_select = ["select", "with", "show", "describe", "explain"].iter().any(|k| l.starts_with(k));
        let max = ctx.config.get("max_rows").and_then(|v| v.as_u64()).unwrap_or(10_000) as usize;
        let pool = pool(&url).await?;
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
        for p in &params { q = match p {
            Value::Null => q.bind(None::<String>), Value::Bool(b) => q.bind(*b),
            Value::Number(n) if n.is_i64() => q.bind(n.as_i64()), Value::Number(n) => q.bind(n.as_f64()),
            Value::String(s) => q.bind(s.clone()), o => q.bind(o.to_string()),
        }; }
        ctx.info(format!("{} ({} param(s))", sql.lines().next().unwrap_or("").chars().take(80).collect::<String>(), params.len()));
        let map = |err: sqlx::Error| {
            let retry = matches!(err, sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed);
            let ae = AgentError::new(if retry { "DB_UNAVAILABLE" } else { "DB_ERROR" }, err.to_string().replace(&url, "<url>"));
            if retry { ae.retryable() } else { ae }
        };
        if is_select {
            let rows = q.fetch_all(&pool).await.map_err(map)?;
            let out: Vec<Value> = rows.iter().take(max).map(|r| Value::Object((0..r.columns().len()).map(|i| (r.column(i).name().to_string(), cell(r, i))).collect::<Map<_, _>>())).collect();
            ctx.info(format!("{} row(s)", out.len()));
            Ok(input.with_body(Value::Array(out)))
        } else {
            let r = q.execute(&pool).await.map_err(map)?;
            Ok(input.with_body(json!({"rows_affected": r.rows_affected(), "last_insert_id": r.last_insert_id()})))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[tokio::test]
    async fn queries_against_real_mysql() {
        let Ok(url) = std::env::var("AINTEGRA_TEST_MYSQL_URL") else { eprintln!("skipped: no AINTEGRA_TEST_MYSQL_URL"); return };
        let run = |cfg: Value| { let mut c = json!({"url": url}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { MySql.execute(&c, Envelope::new("e", json!(null))).await } };
        run(json!({"query":"DROP TABLE IF EXISTS agent_test"})).await.unwrap();
        run(json!({"query":"CREATE TABLE agent_test(id INT PRIMARY KEY AUTO_INCREMENT, name VARCHAR(40), price DECIMAL(10,2), meta JSON, at DATETIME, ok BOOLEAN)"})).await.unwrap();
        let ins = run(json!({"query":"INSERT INTO agent_test(name, price, meta, at, ok) VALUES (?, ?, ?, '2026-01-02 03:04:05', 1)","params":["ana", 9.5, "{\"vip\":true}"]})).await.unwrap();
        assert_eq!(ins.body, json!({"rows_affected": 1, "last_insert_id": 1}));
        let sel = run(json!({"query":"SELECT id, name, price, meta, at, ok FROM agent_test WHERE name = ?","params":["ana"]})).await.unwrap();
        assert_eq!(sel.body, json!([{"id": 1, "name": "ana", "price": "9.50", "meta": {"vip": true}, "at": "2026-01-02T03:04:05", "ok": true}]), "{}", sel.body);
        assert_eq!(run(json!({"query":"SELECT * FROM agent_test WHERE id = 99"})).await.unwrap().body, json!([]));
        let bad = run(json!({"query":"SELECT nope FROM agent_test"})).await.unwrap_err();
        assert_eq!((bad.code.as_str(), bad.retryable), ("DB_ERROR", false));
        run(json!({"query":"DROP TABLE agent_test"})).await.unwrap();
    }

    #[tokio::test]
    async fn connection_error_is_retryable_and_hides_the_password() {
        let url = "mysql://u:hunter2@127.0.0.1:1/db";
        let e = MySql.execute(&ctx(json!({"url": url, "query": "select 1"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable && !e.message.contains("hunter2"), "{e:?}");
    }
}
