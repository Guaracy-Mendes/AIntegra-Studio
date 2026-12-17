//! `db.jdbc`: run SQL given a JDBC-style URL. `jdbc:postgresql://`, `jdbc:mysql://`, `jdbc:mariadb://` are routed to the
//! PostgreSQL and MySQL agents (credentials may be in the URL query as `user=` / `password=`); `jdbc:sqlite:<path>` or
//! `jdbc:sqlite::memory:` runs on an embedded SQLite file. Other engines need a JDBC driver and are rejected with a clear error.
use crate::{db::PgQuery, mysql::MySql};
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use sqlx::{sqlite::{SqlitePool, SqlitePoolOptions, SqliteRow}, Column, Row, TypeInfo, ValueRef};
use std::{collections::HashMap, sync::Mutex, time::Duration};

pub fn register(r: &mut Registry) { r.register(Jdbc); }

/// Native URL for a JDBC URL: (`kind`, url). Credentials in the query string move into the authority.
pub fn translate(jdbc: &str) -> Result<(&'static str, String), AgentError> {
    let rest = jdbc.strip_prefix("jdbc:").ok_or_else(|| AgentError::config("`url` must start with `jdbc:`"))?;
    if let Some(p) = rest.strip_prefix("sqlite:") { return Ok(("sqlite", format!("sqlite:{}", p.trim_start_matches("//")))); }
    let (kind, scheme, tail) = if let Some(t) = rest.strip_prefix("postgresql://") { ("postgres", "postgres", t) }
        else if let Some(t) = rest.strip_prefix("mysql://") { ("mysql", "mysql", t) }
        else if let Some(t) = rest.strip_prefix("mariadb://") { ("mysql", "mysql", t) }
        else { return Err(AgentError::config(format!("unsupported JDBC engine in `{}`: this server runs postgresql, mysql, mariadb and sqlite; other engines run in the Camel runtime, which bundles Oracle and SQL Server drivers and loads more from AINTEGRA_JDBC_DRIVERS", rest.split(':').next().unwrap_or("")))) };
    let (hostdb, query) = tail.split_once('?').unwrap_or((tail, ""));
    let (mut user, mut pass, mut keep) = (None, None, vec![]);
    for kv in query.split('&').filter(|x| !x.is_empty()) {
        match kv.split_once('=') { Some(("user", v)) => user = Some(v.to_string()), Some(("password", v)) => pass = Some(v.to_string()), _ => keep.push(kv) }
    }
    let auth = match (user, pass) { (Some(u), Some(p)) => format!("{u}:{p}@"), (Some(u), None) => format!("{u}@"), _ => String::new() };
    let q = if keep.is_empty() { String::new() } else { format!("?{}", keep.join("&")) };
    Ok((kind, format!("{scheme}://{auth}{hostdb}{q}")))
}

static POOLS: Mutex<Option<HashMap<String, SqlitePool>>> = Mutex::new(None);
async fn pool(url: &str) -> Result<SqlitePool, AgentError> {
    if let Some(p) = POOLS.lock().unwrap().as_ref().and_then(|m| m.get(url)) { return Ok(p.clone()); }
    let opts: sqlx::sqlite::SqliteConnectOptions = url.parse::<sqlx::sqlite::SqliteConnectOptions>().map_err(|e| AgentError::config(e.to_string()))?.create_if_missing(true);
    // an in-memory database exists per connection, so keep it to one
    let max = if url.contains(":memory:") { 1 } else { 4 };
    let p = SqlitePoolOptions::new().max_connections(max).acquire_timeout(Duration::from_secs(10)).connect_with(opts).await
        .map_err(|e| AgentError::new("DB_ERROR", e.to_string()))?;
    POOLS.lock().unwrap().get_or_insert_with(HashMap::new).insert(url.to_string(), p.clone());
    Ok(p)
}

fn cell(r: &SqliteRow, i: usize) -> Value {
    if r.try_get_raw(i).map(|v| v.is_null()).unwrap_or(true) { return Value::Null; }
    match r.column(i).type_info().name() {
        "INTEGER" | "BIGINT" | "INT8" => r.try_get::<i64, _>(i).map(Value::from).unwrap_or(Value::Null),
        "BOOLEAN" => r.try_get::<bool, _>(i).map(Value::from).unwrap_or(Value::Null),
        "REAL" | "FLOAT" | "DOUBLE" | "NUMERIC" => r.try_get::<f64, _>(i).map(Value::from).unwrap_or(Value::Null),
        "BLOB" => r.try_get::<Vec<u8>, _>(i).map(|b| { use base64::Engine; Value::from(base64::engine::general_purpose::STANDARD.encode(b)) }).unwrap_or(Value::Null),
        _ => r.try_get::<String, _>(i).map(Value::from)
            .or_else(|_| r.try_get::<i64, _>(i).map(Value::from)).or_else(|_| r.try_get::<f64, _>(i).map(Value::from)).unwrap_or(Value::Null),
    }
}

pub struct Jdbc;
#[async_trait]
impl Agent for Jdbc {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("db.jdbc", "JDBC", "Connectors", "Run a SQL statement through a JDBC-style URL (PostgreSQL, MySQL, MariaDB, SQLite)")
            .schema(json!({"type":"object","required":["url","query"],"properties":{"url":{"type":"string","description":"jdbc:postgresql://host/db?user=u&password=p, jdbc:mysql://…, jdbc:sqlite:/path/file.db — use ${secret.name}"},"query":{"type":"string"},"params":{"type":"array"},"max_rows":{"type":"integer"}}}))
            .raw(&["query"])
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        match c.get("url").and_then(|v| v.as_str()) { None | Some("") => e.push("`url` is required".to_string()), Some(u) => if !u.contains("${") && !u.starts_with("jdbc:") { e.push("`url` must start with `jdbc:`".into()) } } // other engines run in the Camel runtime
        if c.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() { e.push("`query` is required".to_string()); }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let (kind, url) = translate(ctx.require_str("url")?)?;
        let mut inner = ctx.clone();
        inner.config["url"] = json!(url);
        match kind {
            "postgres" => PgQuery.execute(&inner, input).await,
            "mysql" => MySql.execute(&inner, input).await,
            _ => {
                let sql = ctx.require_str("query")?.trim().trim_end_matches(';').to_string();
                let params = ctx.config.get("params").and_then(|p| p.as_array()).cloned().unwrap_or_default();
                let l = sql.to_ascii_lowercase();
                let is_select = ["select", "with", "pragma", "explain"].iter().any(|k| l.starts_with(k));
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
                    let ae = AgentError::new(if retry { "DB_UNAVAILABLE" } else { "DB_ERROR" }, err.to_string());
                    if retry { ae.retryable() } else { ae }
                };
                if is_select {
                    let rows = q.fetch_all(&pool).await.map_err(map)?;
                    let out: Vec<Value> = rows.iter().take(max).map(|r| Value::Object((0..r.columns().len()).map(|i| (r.column(i).name().to_string(), cell(r, i))).collect::<Map<_, _>>())).collect();
                    ctx.info(format!("{} row(s)", out.len()));
                    Ok(input.with_body(Value::Array(out)))
                } else {
                    let r = q.execute(&pool).await.map_err(map)?;
                    Ok(input.with_body(json!({"rows_affected": r.rows_affected()})))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[test]
    fn urls_are_translated() {
        assert_eq!(translate("jdbc:postgresql://h:5432/d?user=u&password=p&sslmode=disable").unwrap(), ("postgres", "postgres://u:p@h:5432/d?sslmode=disable".into()));
        assert_eq!(translate("jdbc:mariadb://h/d?user=u").unwrap(), ("mysql", "mysql://u@h/d".into()));
        assert_eq!(translate("jdbc:sqlite::memory:").unwrap().0, "sqlite");
        assert!(translate("jdbc:oracle:thin:@h:1521:x").unwrap_err().message.contains("oracle"));
        assert!(translate("postgres://x").is_err());
    }

    #[test]
    fn validation_accepts_engines_that_run_in_the_camel_runtime() {
        assert!(Jdbc.validate(&json!({"url": "jdbc:oracle:thin:@h:1521/x", "query": "select 1 from dual"})).is_ok());
        assert!(Jdbc.validate(&json!({"url": "${secret.dburl}", "query": "select 1"})).is_ok());
        assert!(Jdbc.validate(&json!({"url": "postgres://x", "query": "select 1"})).is_err());
    }

    #[tokio::test]
    async fn sqlite_end_to_end() {
        let path = std::env::temp_dir().join(format!("{}.db", aintegra_core::new_id("j")));
        let url = format!("jdbc:sqlite:{}", path.display());
        let run = |sql: &str, params: Value| { let c = ctx(json!({"url": url, "query": sql, "params": params})); async move { Jdbc.execute(&c, Envelope::new("e", json!(null))).await } };
        run("create table t (id integer primary key, name text, score real, ok boolean)", json!([])).await.unwrap();
        assert_eq!(run("insert into t (name, score, ok) values (?, ?, ?)", json!(["ana", 1.5, true])).await.unwrap().body["rows_affected"], 1);
        run("insert into t (name, score, ok) values (?, ?, ?)", json!(["bob", null, false])).await.unwrap();
        let r = run("select id, name, score, ok from t order by id", json!([])).await.unwrap().body;
        assert_eq!(r[0], json!({"id": 1, "name": "ana", "score": 1.5, "ok": true}));
        assert_eq!(r[1]["score"], Value::Null);
        assert_eq!(run("select count(*) as n from t where name = ?", json!(["bob"])).await.unwrap().body[0]["n"], 1);
        assert_eq!(run("select * from nope", json!([])).await.unwrap_err().code, "DB_ERROR");
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn routes_to_postgres_and_mysql_agents() {
        if let Ok(pg) = std::env::var("AINTEGRA_TEST_DATABASE_URL") {
            let url = pg.replace("postgres://", "jdbc:postgresql://");
            let c = ctx(json!({"url": url, "query": "select 1 as one"}));
            assert_eq!(Jdbc.execute(&c, Envelope::new("e", json!(null))).await.unwrap().body[0]["one"], 1);
        }
    }
}
