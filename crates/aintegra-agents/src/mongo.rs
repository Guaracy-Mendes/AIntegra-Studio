//! `mongo`: MongoDB find / insert / update / delete / count / aggregate. Documents are plain JSON in and out;
//! `_id` ObjectIds come back as `{"$oid": "…"}` (MongoDB extended JSON, relaxed).
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use mongodb::{bson::{self, Bson, Document}, options::ClientOptions, Client};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Mutex, OnceLock}};

pub fn register(r: &mut Registry) { r.register(Mongo); }

static CLIENTS: OnceLock<Mutex<HashMap<String, Client>>> = OnceLock::new();

async fn client(url: &str) -> Result<Client, AgentError> {
    if let Some(c) = CLIENTS.get_or_init(Default::default).lock().unwrap().get(url) { return Ok(c.clone()); }
    let mut o = ClientOptions::parse(url).await.map_err(|e| AgentError::config(redact(&e.to_string(), url)))?;
    o.server_selection_timeout = Some(std::time::Duration::from_secs(5));
    o.app_name = Some("aintegra".into());
    let c = Client::with_options(o).map_err(|e| AgentError::config(redact(&e.to_string(), url)))?;
    CLIENTS.get_or_init(Default::default).lock().unwrap().insert(url.to_string(), c.clone());
    Ok(c)
}
fn redact(m: &str, url: &str) -> String { m.replace(url, "<url>") }

fn doc(v: &Value, what: &str) -> Result<Document, AgentError> {
    match bson::to_bson(v) { Ok(Bson::Document(d)) => Ok(d), _ => Err(AgentError::config(format!("`{what}` must be a JSON object"))) }
}
fn to_json(d: Document) -> Value { Bson::Document(d).into_relaxed_extjson() }

pub struct Mongo;

#[async_trait]
impl Agent for Mongo {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("mongo", "MongoDB", "Connectors", "Query and modify MongoDB collections").schema(json!({
            "type":"object","required":["url","database","collection","operation"],"properties":{
            "url":{"type":"string"},"database":{"type":"string"},"collection":{"type":"string"},
            "operation":{"enum":["find","find_one","insert_one","insert_many","update_many","delete_many","count","aggregate"]},
            "filter":{"type":"object"},"document":{"type":"object"},"documents":{"type":"array"},"update":{"type":"object"},
            "pipeline":{"type":"array"},"sort":{"type":"object"},"limit":{"type":"integer"},"upsert":{"type":"boolean"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        for k in ["url", "database", "collection"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")); } }
        match c.get("operation").and_then(|v| v.as_str()) {
            Some("find" | "find_one" | "count" | "delete_many") => {}
            Some("insert_one") => if c.get("document").is_none() { e.push("`document` is required".into()) },
            Some("insert_many") => if c.get("documents").is_none() { e.push("`documents` is required".into()) },
            Some("update_many") => if c.get("update").is_none() { e.push("`update` is required".into()) },
            Some("aggregate") => if c.get("pipeline").is_none() { e.push("`pipeline` is required".into()) },
            _ => e.push("`operation` is not valid".into()),
        }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let url = ctx.require_str("url")?;
        let coll = client(url).await?.database(ctx.require_str("database")?).collection::<Document>(ctx.require_str("collection")?);
        let err = |e: mongodb::error::Error| {
            let retry = matches!(*e.kind, mongodb::error::ErrorKind::ServerSelection { .. } | mongodb::error::ErrorKind::Io(_) | mongodb::error::ErrorKind::ConnectionPoolCleared { .. });
            let a = AgentError::new(if retry { "DB_CONNECT" } else { "DB_ERROR" }, redact(&e.to_string(), url));
            if retry { a.retryable() } else { a }
        };
        let filter = ctx.config.get("filter").map(|f| doc(f, "filter")).transpose()?.unwrap_or_default();
        let limit = ctx.config.get("limit").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(100).clamp(1, 10_000);
        let body = match ctx.require_str("operation")? {
            "find" | "find_one" => {
                let one = ctx.require_str("operation")? == "find_one";
                let mut f = coll.find(filter).limit(if one { 1 } else { limit });
                if let Some(s) = ctx.config.get("sort") { f = f.sort(doc(s, "sort")?); }
                let docs: Vec<Document> = f.await.map_err(err)?.try_collect().await.map_err(err)?;
                let v: Vec<Value> = docs.into_iter().map(to_json).collect();
                if one { v.into_iter().next().unwrap_or(Value::Null) } else { Value::Array(v) }
            }
            "count" => json!({"count": coll.count_documents(filter).await.map_err(err)?}),
            "insert_one" => { let r = coll.insert_one(doc(&ctx.config["document"], "document")?).await.map_err(err)?; json!({"inserted_id": r.inserted_id.into_relaxed_extjson()}) }
            "insert_many" => {
                let docs = ctx.config["documents"].as_array().ok_or_else(|| AgentError::config("`documents` must be an array"))?.iter().map(|d| doc(d, "documents[]")).collect::<Result<Vec<_>, _>>()?;
                let r = coll.insert_many(docs).await.map_err(err)?; json!({"inserted": r.inserted_ids.len()})
            }
            "update_many" => {
                let r = coll.update_many(filter, doc(&ctx.config["update"], "update")?).upsert(ctx.config.get("upsert").and_then(|v| v.as_bool()).unwrap_or(false)).await.map_err(err)?;
                json!({"matched": r.matched_count, "modified": r.modified_count})
            }
            "delete_many" => {
                if filter.is_empty() && ctx.config.get("confirm_all").and_then(|v| v.as_bool()) != Some(true) { return Err(AgentError::config("an empty `filter` would delete every document; set `confirm_all: true` to allow it")); }
                json!({"deleted": coll.delete_many(filter).await.map_err(err)?.deleted_count})
            }
            _ => {
                let p = ctx.config["pipeline"].as_array().ok_or_else(|| AgentError::config("`pipeline` must be an array"))?.iter().map(|s| doc(s, "pipeline[]")).collect::<Result<Vec<_>, _>>()?;
                let docs: Vec<Document> = coll.aggregate(p).await.map_err(err)?.try_collect().await.map_err(err)?;
                Value::Array(docs.into_iter().map(to_json).collect())
            }
        };
        Ok(input.with_body(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[tokio::test]
    async fn crud_against_real_mongodb() {
        let Ok(url) = std::env::var("AINTEGRA_TEST_MONGO_URL") else { eprintln!("skipped: no AINTEGRA_TEST_MONGO_URL"); return };
        let run = |cfg: Value| { let mut c = json!({"url": url, "database": "aintegra_test", "collection": "people"}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { Mongo.execute(&c, Envelope::new("e", json!(null))).await } };
        run(json!({"operation":"delete_many","confirm_all":true})).await.unwrap();
        assert_eq!(run(json!({"operation":"insert_many","documents":[{"name":"ana","age":30},{"name":"bob","age":25},{"name":"cy","age":41}]})).await.unwrap().body["inserted"], 3);
        let r = run(json!({"operation":"find","filter":{"age":{"$gt":26}},"sort":{"age":1}})).await.unwrap().body;
        assert_eq!(r.as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap()).collect::<Vec<_>>(), ["ana", "cy"]);
        assert!(r[0]["_id"]["$oid"].is_string());
        assert_eq!(run(json!({"operation":"update_many","filter":{"name":"bob"},"update":{"$set":{"age":26}}})).await.unwrap().body["modified"], 1);
        assert_eq!(run(json!({"operation":"find_one","filter":{"name":"bob"}})).await.unwrap().body["age"], 26);
        assert_eq!(run(json!({"operation":"aggregate","pipeline":[{"$group":{"_id":null,"total":{"$sum":"$age"}}}]})).await.unwrap().body[0]["total"], 97);
        assert_eq!(run(json!({"operation":"count"})).await.unwrap().body["count"], 3);
        assert!(run(json!({"operation":"delete_many"})).await.unwrap_err().message.contains("confirm_all"));
        assert_eq!(run(json!({"operation":"delete_many","filter":{"name":"cy"}})).await.unwrap().body["deleted"], 1);
        run(json!({"operation":"delete_many","confirm_all":true})).await.unwrap();
    }

    #[tokio::test]
    async fn unreachable_server_is_retryable_without_leaking_credentials() {
        let url = "mongodb://u:hunter2@127.0.0.1:1/?serverSelectionTimeoutMS=300&directConnection=true";
        let e = Mongo.execute(&ctx(json!({"url": url, "database":"d","collection":"c","operation":"count"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable && !e.message.contains("hunter2"), "{e:?}");
    }
}
