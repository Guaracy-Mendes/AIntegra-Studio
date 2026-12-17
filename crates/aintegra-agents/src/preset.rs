//! REST connector presets: Elasticsearch, Stripe, Zendesk, ServiceNow, WhatsApp Cloud API. Each is the HTTP
//! agent core plus a fixed operation menu (method, path template, body encoding) and the vendor's auth scheme,
//! so a task is configured with an `operation` and `params` instead of hand-built URLs.
use crate::http::{call, client};
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, PartialEq)]
enum Body { None, Json, Form, Kafka, Raw }
#[derive(Clone, Copy)]
enum Auth { ApiKeyHeader, Bearer, Basic, ZendeskToken, Optional }

struct Op { name: &'static str, method: &'static str, path: &'static str, body: Body }
struct Preset { id: &'static str, label: &'static str, desc: &'static str, auth: Auth, default_base: &'static str, base_from: &'static str, ops: &'static [Op] }

const fn op(name: &'static str, method: &'static str, path: &'static str, body: Body) -> Op { Op { name, method, path, body } }

static PRESETS: &[Preset] = &[
    Preset { id: "elastic", label: "Elasticsearch", desc: "Index, get, search and delete documents", auth: Auth::ApiKeyHeader, default_base: "", base_from: "", ops: &[
        op("index", "PUT", "/{index}/_doc/{id}", Body::Json), op("index_auto_id", "POST", "/{index}/_doc", Body::Json), op("get", "GET", "/{index}/_doc/{id}", Body::None),
        op("search", "POST", "/{index}/_search", Body::Json), op("delete", "DELETE", "/{index}/_doc/{id}", Body::None)] },
    Preset { id: "stripe", label: "Stripe", desc: "Customers, payment intents and charges", auth: Auth::Bearer, default_base: "https://api.stripe.com", base_from: "", ops: &[
        op("create_customer", "POST", "/v1/customers", Body::Form), op("retrieve_customer", "GET", "/v1/customers/{id}", Body::None),
        op("create_payment_intent", "POST", "/v1/payment_intents", Body::Form), op("retrieve_payment_intent", "GET", "/v1/payment_intents/{id}", Body::None), op("list_charges", "GET", "/v1/charges", Body::None)] },
    Preset { id: "zendesk", label: "Zendesk", desc: "Create, read and search tickets", auth: Auth::ZendeskToken, default_base: "", base_from: "subdomain", ops: &[
        op("create_ticket", "POST", "/api/v2/tickets.json", Body::Json), op("get_ticket", "GET", "/api/v2/tickets/{id}.json", Body::None),
        op("update_ticket", "PUT", "/api/v2/tickets/{id}.json", Body::Json), op("search", "GET", "/api/v2/search.json", Body::None)] },
    Preset { id: "servicenow", label: "ServiceNow", desc: "Table API: create, read and query records", auth: Auth::Basic, default_base: "", base_from: "instance", ops: &[
        op("create_record", "POST", "/api/now/table/{table}", Body::Json), op("get_record", "GET", "/api/now/table/{table}/{sys_id}", Body::None),
        op("query", "GET", "/api/now/table/{table}", Body::None), op("update_record", "PATCH", "/api/now/table/{table}/{sys_id}", Body::Json)] },
    Preset { id: "whatsapp", label: "WhatsApp", desc: "Send messages with the WhatsApp Cloud API", auth: Auth::Bearer, default_base: "https://graph.facebook.com/v20.0", base_from: "", ops: &[
        op("send_message", "POST", "/{phone_number_id}/messages", Body::Json)] },
    Preset { id: "kafka", label: "Kafka (REST proxy)", desc: "Produce records through a Confluent-compatible REST proxy", auth: Auth::Optional, default_base: "", base_from: "", ops: &[
        op("produce", "POST", "/topics/{topic}", Body::Kafka)] },
    Preset { id: "keycloak", label: "Keycloak", desc: "Admin REST: users and tokens", auth: Auth::Optional, default_base: "", base_from: "", ops: &[
        op("get_token", "POST", "/realms/{realm}/protocol/openid-connect/token", Body::Form), op("list_users", "GET", "/admin/realms/{realm}/users", Body::None),
        op("get_user", "GET", "/admin/realms/{realm}/users/{id}", Body::None), op("create_user", "POST", "/admin/realms/{realm}/users", Body::Json),
        op("delete_user", "DELETE", "/admin/realms/{realm}/users/{id}", Body::None)] },
    Preset { id: "neo4j", label: "Neo4j", desc: "Run Cypher through the HTTP transactional endpoint", auth: Auth::Basic, default_base: "", base_from: "", ops: &[
        op("cypher", "POST", "/db/{database}/tx/commit", Body::Json)] },
    Preset { id: "gcp", label: "Google Cloud", desc: "Pub/Sub publish, Cloud Storage objects and BigQuery queries (OAuth token)", auth: Auth::Bearer, default_base: "", base_from: "", ops: &[
        op("pubsub_publish", "POST", "https://pubsub.googleapis.com/v1/projects/{project}/topics/{topic}:publish", Body::Json),
        op("storage_get", "GET", "https://storage.googleapis.com/storage/v1/b/{bucket}/o/{object}", Body::None),
        op("bigquery_query", "POST", "https://bigquery.googleapis.com/bigquery/v2/projects/{project}/queries", Body::Json)] },
    Preset { id: "azure", label: "Azure", desc: "Blob storage and Service Bus REST (SAS or bearer token)", auth: Auth::Optional, default_base: "", base_from: "", ops: &[
        op("blob_get", "GET", "/{container}/{blob}", Body::None), op("blob_put", "PUT", "/{container}/{blob}", Body::Raw),
        op("servicebus_send", "POST", "/{queue}/messages", Body::Json)] },
    Preset { id: "asterisk", label: "Asterisk (ARI)", desc: "Originate and control calls through the Asterisk REST Interface", auth: Auth::Basic, default_base: "", base_from: "", ops: &[
        op("originate", "POST", "/ari/channels", Body::Json), op("list_channels", "GET", "/ari/channels", Body::None),
        op("hangup", "DELETE", "/ari/channels/{channel_id}", Body::None), op("play", "POST", "/ari/channels/{channel_id}/play", Body::Json)] },
    Preset { id: "xdm", label: "X / Twitter DM", desc: "Send and read direct messages (X API v2, bearer token)", auth: Auth::Bearer, default_base: "https://api.x.com", base_from: "", ops: &[
        op("send_dm", "POST", "/2/dm_conversations/with/{participant_id}/messages", Body::Json), op("list_events", "GET", "/2/dm_events", Body::None)] },
];

pub fn register(r: &mut Registry) { for p in PRESETS { r.register(PresetAgent(p)); } }

/// Declarative plugins: every `*.json` file in `dir` defines one REST connector, with no code and no rebuild:
/// `{"id","label","description","base_url","auth":"bearer|basic|api_key|none","operations":[{"name","method","path","body":"json|form|raw|none"}]}`.
/// Returns what was loaded and what was rejected (with the reason). Definitions live for the whole process.
pub fn load_plugins(r: &mut Registry, dir: &std::path::Path) -> (Vec<String>, Vec<String>) {
    let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
    let (mut ok, mut bad) = (vec![], vec![]);
    let Ok(rd) = std::fs::read_dir(dir) else { return (ok, bad) };
    let mut files: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map(|x| x == "json").unwrap_or(false)).collect();
    files.sort();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let res = (|| -> Result<Preset, String> {
            let d: Value = serde_json::from_str(&std::fs::read_to_string(&f).map_err(|e| e.to_string())?).map_err(|e| format!("invalid JSON: {e}"))?;
            let id = d["id"].as_str().filter(|i| !i.is_empty() && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')).ok_or("`id` is required (letters, digits, . _ -)")?;
            if r.get(id).is_some() { return Err(format!("`{id}` is already an agent type")); }
            let auth = match d["auth"].as_str().unwrap_or("none") { "bearer" => Auth::Bearer, "basic" => Auth::Basic, "api_key" => Auth::ApiKeyHeader, "none" => Auth::Optional, o => return Err(format!("unknown auth `{o}`")) };
            let ops = d["operations"].as_array().filter(|a| !a.is_empty()).ok_or("`operations` must be a non-empty list")?.iter().map(|o| {
                let body = match o["body"].as_str().unwrap_or("none") { "json" => Body::Json, "form" => Body::Form, "raw" => Body::Raw, "none" => Body::None, b => return Err(format!("unknown body kind `{b}`")) };
                let method = o["method"].as_str().unwrap_or("GET").to_ascii_uppercase();
                if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method.as_str()) { return Err(format!("unsupported method `{method}`")); }
                Ok(Op { name: leak(o["name"].as_str().filter(|n| !n.is_empty()).ok_or("each operation needs a `name`")?), method: leak(&method), path: leak(o["path"].as_str().ok_or("each operation needs a `path`")?), body })
            }).collect::<Result<Vec<_>, String>>()?;
            Ok(Preset { id: leak(id), label: leak(d["label"].as_str().unwrap_or(id)), desc: leak(d["description"].as_str().unwrap_or("Declarative plugin")), auth, default_base: leak(d["base_url"].as_str().unwrap_or("")), base_from: "", ops: Box::leak(ops.into_boxed_slice()) })
        })();
        match res { Ok(p) => { ok.push(p.id.to_string()); r.register(PresetAgent(Box::leak(Box::new(p)))); } Err(e) => bad.push(format!("{name}: {e}")) }
    }
    (ok, bad)
}

pub struct PresetAgent(&'static Preset);

/// Stripe-style form encoding: nested objects become `a[b]=c`, arrays `a[0]=c`.
fn form(v: &Value, prefix: &str, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(m) => for (k, x) in m { form(x, &if prefix.is_empty() { k.clone() } else { format!("{prefix}[{k}]") }, out) },
        Value::Array(a) => for (i, x) in a.iter().enumerate() { form(x, &format!("{prefix}[{i}]"), out) },
        Value::Null => {}
        Value::String(s) => out.push((prefix.to_string(), s.clone())),
        o => out.push((prefix.to_string(), o.to_string())),
    }
}

fn fill(path: &str, params: &Map<String, Value>) -> Result<(String, Vec<String>), AgentError> {
    let (mut out, mut used, mut rest) = (String::new(), vec![], path);
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let j = rest[i..].find('}').map(|j| j + i).ok_or_else(|| AgentError::config("bad path template"))?;
        let name = &rest[i + 1..j];
        let v = params.get(name).ok_or_else(|| AgentError::config(format!("missing parameter `{name}`")))?;
        let s = match v { Value::String(s) => s.clone(), o => o.to_string() };
        out.push_str(&s.replace('/', "%2F"));
        used.push(name.to_string());
        rest = &rest[j + 1..];
    }
    out.push_str(rest);
    Ok((out, used))
}

#[async_trait]
impl Agent for PresetAgent {
    fn descriptor(&self) -> AgentDescriptor {
        let p = self.0;
        AgentDescriptor::new(p.id, p.label, "Connectors", p.desc).schema(json!({
            "type":"object","required":["operation"],"properties":{"operation":{"enum": p.ops.iter().map(|o| o.name).collect::<Vec<_>>()},
            "params":{"type":"object","description":"path and query parameters"},"body":{},"base_url":{"type":"string"},
            "api_key":{"type":"string"},"token":{"type":"string"},"username":{"type":"string"},"password":{"type":"string"},"email":{"type":"string"},"subdomain":{"type":"string"},"instance":{"type":"string"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        match c.get("operation").and_then(|o| o.as_str()) {
            Some(o) if self.0.ops.iter().any(|x| x.name == o) => Ok(()),
            Some(o) => Err(vec![format!("unknown operation `{o}`")]),
            None => Err(vec!["`operation` is required".into()]),
        }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let p = self.0;
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let op = p.ops.iter().find(|o| Some(o.name) == ctx.cfg_str("operation")).unwrap();
        let base = if let Some(b) = ctx.cfg_str("base_url") { b.trim_end_matches('/').to_string() }
            else if !p.default_base.is_empty() { p.default_base.to_string() }
            else if p.id == "gcp" { String::new() }
            else {
                let sub = ctx.cfg_str(p.base_from).ok_or_else(|| AgentError::config(if p.base_from.is_empty() { "`base_url` is required".to_string() } else { format!("`base_url` or `{}` is required", p.base_from) }))?;
                match p.id { "zendesk" => format!("https://{sub}.zendesk.com"), "servicenow" => format!("https://{sub}.service-now.com"), _ => return Err(AgentError::config("`base_url` is required")) }
            };
        let params = ctx.config.get("params").and_then(|v| v.as_object()).cloned().unwrap_or_default();
        let (path, used) = fill(op.path, &params)?;
        let query: Map<String, Value> = params.iter().filter(|(k, _)| !used.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut headers = Map::new();
        let s = |k: &str| ctx.cfg_str(k).map(String::from);
        let miss = |k: &str| AgentError::config(format!("`{k}` is required"));
        let b64 = |t: String| base64::engine::general_purpose::STANDARD.encode(t);
        match p.auth {
            Auth::ApiKeyHeader => match (s("api_key"), s("username"), s("password")) {
                (Some(k), _, _) => { headers.insert("authorization".into(), json!(format!("ApiKey {k}"))); }
                (None, Some(u), Some(pw)) => { headers.insert("authorization".into(), json!(format!("Basic {}", b64(format!("{u}:{pw}"))))); }
                _ => {}
            },
            Auth::Optional => { if let Some(t) = s("token").or_else(|| s("api_key")) { headers.insert("authorization".into(), json!(format!("Bearer {t}"))); } }
            Auth::Bearer => { headers.insert("authorization".into(), json!(format!("Bearer {}", s("api_key").or_else(|| s("token")).ok_or_else(|| miss("api_key"))?))); }
            Auth::Basic => { headers.insert("authorization".into(), json!(format!("Basic {}", b64(format!("{}:{}", s("username").ok_or_else(|| miss("username"))?, s("password").ok_or_else(|| miss("password"))?))))); }
            Auth::ZendeskToken => { headers.insert("authorization".into(), json!(format!("Basic {}", b64(format!("{}/token:{}", s("email").ok_or_else(|| miss("email"))?, s("api_key").ok_or_else(|| miss("api_key"))?))))); }
        }
        let body_cfg = ctx.config.get("body").cloned().unwrap_or_else(|| if op.body == Body::None { Value::Null } else { input.body.clone() });
        let body = match op.body {
            Body::None => None,
            Body::Json => { headers.insert("content-type".into(), json!("application/json")); Some(body_cfg) }
            Body::Kafka => { headers.insert("content-type".into(), json!("application/vnd.kafka.json.v2+json")); Some(body_cfg) }
            Body::Raw => { headers.insert("x-ms-blob-type".into(), json!("BlockBlob")); Some(match body_cfg { Value::String(t) => Value::String(t), Value::Null => Value::String(String::new()), o => Value::String(o.to_string()) }) }
            Body::Form => {
                headers.insert("content-type".into(), json!("application/x-www-form-urlencoded"));
                let mut pairs = vec![]; form(&body_cfg, "", &mut pairs);
                Some(Value::String(serde_urlencoded::to_string(&pairs).unwrap_or_default()))
            }
        };
        let url = if !path.starts_with("http") { format!("{base}{path}") }
            else if ctx.cfg_str("base_url").is_some() { format!("{base}/{}", path.splitn(4, '/').nth(3).unwrap_or("")) } // test / proxy override of a fixed host
            else { path.clone() };
        ctx.info(format!("{} {}{}", op.method, p.label, path));
        let out = call(&client(), op.method, &url, Some(&headers), Some(&query), body.as_ref(), 30_000).await?;
        let mut env = input.with_body(out["body"].clone());
        env.attributes.insert("http".into(), json!({"status": out["status"]}));
        Ok(env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Echo-less stub: records the raw request text and answers with a fixed JSON body.
    async fn stub(reply: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(vec![]));
        let s2 = seen.clone();
        tokio::spawn(async move { loop { if let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 65536]; let mut n = 0;
            loop {
                let k = s.read(&mut buf[n..]).await.unwrap_or(0); n += k;
                let t = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some(h) = t.find("\r\n\r\n") {
                    let len: usize = t[..h].to_lowercase().split("content-length:").nth(1).and_then(|x| x.lines().next()).and_then(|x| x.trim().parse().ok()).unwrap_or(0);
                    if n >= h + 4 + len || k == 0 { break; }
                } else if k == 0 { break; }
            }
            s2.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_string());
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len()).as_bytes()).await;
        } } });
        (format!("http://{addr}"), seen)
    }
    async fn run(id: &str, cfg: Value) -> Result<Envelope, AgentError> {
        let p = PRESETS.iter().find(|p| p.id == id).unwrap();
        PresetAgent(p).execute(&ctx(cfg), Envelope::new("e", json!(null))).await
    }

    #[tokio::test] async fn stripe_form_encoding_and_bearer() {
        let (u, seen) = stub(r#"{"id":"cus_1"}"#).await;
        let o = run("stripe", json!({"operation":"create_customer","base_url":u,"api_key":"sk_test_1","body":{"email":"a@b.c","metadata":{"order":"7"},"tags":["x","y"]}})).await.unwrap();
        assert_eq!(o.body["id"], "cus_1");
        let req = seen.lock().unwrap()[0].clone();
        assert!(req.starts_with("POST /v1/customers HTTP/1.1"), "{req}");
        assert!(req.to_lowercase().contains("authorization: bearer sk_test_1"));
        assert!(req.contains("metadata%5Border%5D=7") && req.contains("tags%5B1%5D=y") && req.contains("email=a%40b.c"), "{req}");
    }
    #[tokio::test] async fn zendesk_basic_auth_and_json_body() {
        let (u, seen) = stub(r#"{"ticket":{"id":5}}"#).await;
        run("zendesk", json!({"operation":"create_ticket","base_url":u,"email":"agent@x.io","api_key":"tok","body":{"ticket":{"subject":"Hi"}}})).await.unwrap();
        let req = seen.lock().unwrap()[0].clone();
        assert!(req.starts_with("POST /api/v2/tickets.json"), "{req}");
        let want = base64::engine::general_purpose::STANDARD.encode("agent@x.io/token:tok");
        assert!(req.contains(&format!("Basic {want}")), "{req}");
        assert!(req.contains(r#""subject":"Hi""#));
    }
    #[tokio::test] async fn elastic_path_params_and_leftover_query() {
        let (u, seen) = stub(r#"{"hits":{"hits":[]}}"#).await;
        run("elastic", json!({"operation":"search","base_url":u,"api_key":"k","params":{"index":"orders","size":5},"body":{"query":{"match_all":{}}}})).await.unwrap();
        let req = seen.lock().unwrap()[0].clone();
        assert!(req.starts_with("POST /orders/_search?size=5 HTTP/1.1"), "{req}");
        assert!(req.to_lowercase().contains("authorization: apikey k"));
    }
    #[tokio::test] async fn servicenow_and_whatsapp_shapes() {
        let (u, seen) = stub(r#"{"result":{}}"#).await;
        run("servicenow", json!({"operation":"get_record","base_url":u,"username":"u","password":"p","params":{"table":"incident","sys_id":"abc","sysparm_fields":"number"}})).await.unwrap();
        run("whatsapp", json!({"operation":"send_message","base_url":u,"token":"t","params":{"phone_number_id":"123"},"body":{"messaging_product":"whatsapp","to":"5511","type":"text","text":{"body":"hi"}}})).await.unwrap();
        let r = seen.lock().unwrap().clone();
        assert!(r[0].starts_with("GET /api/now/table/incident/abc?sysparm_fields=number"), "{}", r[0]);
        assert!(r[1].starts_with("POST /123/messages"), "{}", r[1]);
    }
    #[tokio::test] async fn kafka_neo4j_gcp_azure_keycloak_shapes() {
        let (u, seen) = stub(r#"{}"#).await;
        run("kafka", json!({"operation":"produce","base_url":u,"params":{"topic":"orders"},"body":{"records":[{"key":"1","value":{"a":1}}]}})).await.unwrap();
        run("neo4j", json!({"operation":"cypher","base_url":u,"username":"neo4j","password":"pw","params":{"database":"neo4j"},"body":{"statements":[{"statement":"RETURN 1"}]}})).await.unwrap();
        run("gcp", json!({"operation":"pubsub_publish","base_url":u,"token":"ya29","params":{"project":"p","topic":"t"},"body":{"messages":[{"data":"aGk="}]}})).await.unwrap();
        run("azure", json!({"operation":"blob_put","base_url":u,"params":{"container":"c","blob":"a.txt","sv":"2024"},"body":"hello"})).await.unwrap();
        run("keycloak", json!({"operation":"get_token","base_url":u,"params":{"realm":"r"},"body":{"grant_type":"client_credentials","client_id":"x","client_secret":"y"}})).await.unwrap();
        let r = seen.lock().unwrap().clone();
        assert!(r[0].starts_with("POST /topics/orders ") && r[0].to_lowercase().contains("content-type: application/vnd.kafka.json.v2+json"), "{}", r[0]);
        assert!(r[1].starts_with("POST /db/neo4j/tx/commit ") && r[1].contains("Basic "), "{}", r[1]);
        assert!(r[2].starts_with("POST /v1/projects/p/topics/t:publish ") && r[2].contains("Bearer ya29"), "{}", r[2]);
        assert!(r[3].starts_with("PUT /c/a.txt?sv=2024 ") && r[3].to_lowercase().contains("x-ms-blob-type: blockblob") && r[3].ends_with("hello"), "{}", r[3]);
        assert!(r[4].starts_with("POST /realms/r/protocol/openid-connect/token ") && r[4].contains("grant_type=client_credentials"), "{}", r[4]);
    }
    #[tokio::test] async fn asterisk_and_x_shapes() {
        let (u, seen) = stub(r#"{}"#).await;
        run("asterisk", json!({"operation":"originate","base_url":u,"username":"ari","password":"pw","params":{"api_key_unused":"x"},"body":{"endpoint":"PJSIP/100","app":"hello"}})).await.unwrap();
        run("xdm", json!({"operation":"send_dm","base_url":u,"token":"t","params":{"participant_id":"42"},"body":{"text":"hi"}})).await.unwrap();
        let r = seen.lock().unwrap().clone();
        assert!(r[0].starts_with("POST /ari/channels?api_key_unused=x ") && r[0].contains("Basic "), "{}", r[0]);
        assert!(r[1].starts_with("POST /2/dm_conversations/with/42/messages ") && r[1].contains("Bearer t"), "{}", r[1]);
    }
    #[tokio::test] async fn declarative_plugins_load_and_run() {
        let dir = std::env::temp_dir().join(format!("aintegra-plugins-{}", aintegra_core::new_id("p")));
        std::fs::create_dir_all(&dir).unwrap();
        let (u, seen) = stub(r#"{"ok":true}"#).await;
        std::fs::write(dir.join("crm.json"), json!({"id":"acme.crm","label":"Acme CRM","base_url":u,"auth":"bearer","operations":[{"name":"create_lead","method":"post","path":"/leads/{team}","body":"json"}]}).to_string()).unwrap();
        std::fs::write(dir.join("bad.json"), r#"{"id":"stripe","operations":[{"name":"x","path":"/"}]}"#).unwrap();
        std::fs::write(dir.join("broken.json"), "{nope").unwrap();
        let mut reg = Registry::new();
        register(&mut reg);
        let (ok, bad) = load_plugins(&mut reg, &dir);
        assert_eq!(ok, vec!["acme.crm"]);
        assert!(bad.iter().any(|b| b.contains("already an agent type")) && bad.iter().any(|b| b.contains("invalid JSON")), "{bad:?}");
        let agent = reg.get("acme.crm").unwrap();
        agent.execute(&ctx(json!({"operation":"create_lead","token":"t0k","params":{"team":"emea","src":"web"},"body":{"name":"Ana"}})), Envelope::new("e", json!(null))).await.unwrap();
        let r = seen.lock().unwrap()[0].clone();
        assert!(r.starts_with("POST /leads/emea?src=web ") && r.contains("Bearer t0k") && r.ends_with(r#"{"name":"Ana"}"#), "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test] async fn config_errors_are_clear() {
        assert!(run("stripe", json!({"operation":"nope","api_key":"k"})).await.unwrap_err().message.contains("unknown operation"));
        assert!(run("stripe", json!({"operation":"retrieve_customer","api_key":"k"})).await.unwrap_err().message.contains("missing parameter `id`"));
        assert!(run("zendesk", json!({"operation":"search","email":"a","api_key":"k"})).await.unwrap_err().message.contains("subdomain"));
        assert!(run("servicenow", json!({"operation":"query","instance":"dev1","params":{"table":"t"}})).await.unwrap_err().message.contains("username"));
    }
}
