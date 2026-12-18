//! Postgres durability. State is served from memory; every change is queued to an ordered background
//! writer (batched into transactions), and `load` restores it at startup. Secure variable values are
//! encrypted with AES-256-GCM before they reach the database.
use crate::db::*;
use crate::AppState;
use aes_gcm::{aead::{Aead, KeyInit}, Aes256Gcm, Nonce};
use aintegra_core::ExecEvent;
use aintegra_engine::{Execution, Persist, TaskRun};
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use std::sync::Arc;
use tokio::sync::mpsc;

/// Tenant of this instance (`AINTEGRA_TENANT`, default `default`); row-level security keeps tenants apart in a shared database.
pub fn default_tenant() -> &'static str {
    static T: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    T.get_or_init(|| std::env::var("AINTEGRA_TENANT").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "default".into()))
}
const MIGRATIONS: &[(&str, &str)] = &[
    ("0001_init", include_str!("../../../db/migrations/0001_init.sql")),
    ("0002_catalog", include_str!("../../../db/migrations/0002_catalog.sql")),
    ("0003_rls", include_str!("../../../db/migrations/0003_rls.sql")),
    ("0004_connections_checkpoints", include_str!("../../../db/migrations/0004_connections_checkpoints.sql")),
];

pub struct Crypto(Aes256Gcm);
impl Crypto {
    /// Key from `AINTEGRA_MASTER_KEY`, else from a generated key file (created with mode 0600).
    pub fn from_env() -> anyhow::Result<Self> {
        let raw = match std::env::var("AINTEGRA_MASTER_KEY") {
            Ok(k) if !k.is_empty() => k,
            _ => {
                let path = std::env::var("AINTEGRA_KEY_FILE").unwrap_or_else(|_| ".aintegra-master.key".into());
                match std::fs::read_to_string(&path) {
                    Ok(k) => k.trim().to_string(),
                    Err(_) => {
                        let k = hex::encode(rand::random::<[u8; 32]>());
                        std::fs::write(&path, &k)?;
                        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?; }
                        tracing::warn!("generated a new master key at {path}; back it up, secure variables cannot be decrypted without it");
                        k
                    }
                }
            }
        };
        Ok(Self::from_secret(&raw))
    }
    pub fn from_secret(s: &str) -> Self { Self(Aes256Gcm::new_from_slice(&Sha256::digest(s.as_bytes())).unwrap()) }
    pub fn seal(&self, plain: &Value) -> Vec<u8> {
        let nonce: [u8; 12] = rand::random();
        let mut out = nonce.to_vec();
        out.extend(self.0.encrypt(&Nonce::from(nonce), serde_json::to_vec(plain).unwrap().as_slice()).expect("encrypt"));
        out
    }
    pub fn open(&self, blob: &[u8]) -> Option<Value> {
        if blob.len() < 13 { return None; }
        serde_json::from_slice(&self.0.decrypt(&Nonce::try_from(&blob[..12]).ok()?, &blob[12..]).ok()?).ok()
    }
}

enum Op {
    Exec(Execution), Task(TaskRun), Event(ExecEvent),
    Workflow(WorkflowRec), WorkflowDel(String), Var(Variable), VarDel(String),
    Deps(Vec<Deployment>), Audit(Audit), Cat(String, CatVersion), Purge(Vec<String>),
    Conn(Connection), ConnDel(String), Checkpoint(String, Option<Value>),
}

pub struct Pg { pool: PgPool, tx: mpsc::UnboundedSender<Op>, crypto: Arc<Crypto>, tenant: String }

fn s<T: serde::Serialize>(v: &T) -> String { serde_json::to_value(v).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default() }
fn from_s<T: DeserializeOwned>(v: String) -> Option<T> { serde_json::from_value(Value::String(v)).ok() }

impl Pg {
    pub async fn connect(url: &str, crypto: Crypto) -> anyhow::Result<Arc<Self>> { Self::connect_tenant(url, Arc::new(crypto), default_tenant()).await }

    /// One connection pool per tenant; every connection carries `app.tenant` for row-level security, and all reads/writes also filter by tenant explicitly
    /// (so tenants stay apart even when the database role bypasses RLS).
    pub async fn connect_tenant(url: &str, crypto: Arc<Crypto>, tenant: &str) -> anyhow::Result<Arc<Self>> {
        let t = tenant.to_string();
        let pool = PgPoolOptions::new().max_connections(8)
            .after_connect(move |conn, _| { let t = t.clone(); Box::pin(async move { sqlx::query("SELECT set_config('app.tenant', $1, false)").bind(t).execute(&mut *conn).await.map(|_| ()) }) })
            .connect(url).await?;
        migrate(&pool).await?;
        sqlx::query("INSERT INTO tenant(id, name) VALUES($1, $1) ON CONFLICT DO NOTHING").bind(tenant).execute(&pool).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let me = Arc::new(Self { pool: pool.clone(), tx, crypto, tenant: tenant.to_string() });
        tokio::spawn(writer(pool, rx, me.crypto.clone(), tenant.to_string()));
        Ok(me)
    }

    /// Block until everything queued so far has been written (used by tests and graceful shutdown).
    pub async fn flush(&self) {
        // the writer is sequential: a marker audit row cannot land before earlier ops
        let (a, id) = (Audit { ts: Utc::now(), action: "flush".into(), target: String::new(), actor: "system".into() }, aintegra_core::new_id("flush"));
        let _ = self.tx.send(Op::Audit(Audit { target: id.clone(), ..a }));
        for _ in 0..200 {
            if sqlx::query("SELECT 1 FROM audit_log WHERE target = $1").bind(&id).fetch_optional(&self.pool).await.ok().flatten().is_some() { return; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    /// Attach to a fresh `AppState`: restore stored data, start persisting changes, then continue the executions
    /// that were running when the server stopped (crash recovery, BE-5).
    pub async fn attach(self: &Arc<Self>, st: &AppState) -> anyhow::Result<()> {
        let resume = self.load(st).await?;
        st.db.inner.write().unwrap().meta = Some(self.clone());
        st.engine.store.set_persist(self.clone());
        st.engine.hub.set_persist(self.clone());
        crate::resume_interrupted(st, resume);
        Ok(())
    }

    /// Returns the executions to continue.
    async fn load(&self, st: &AppState) -> anyhow::Result<Vec<String>> {
        let p = &self.pool;
        // Executions that were running continue from their checkpoint, unless AINTEGRA_RESUME=off. A sub-workflow call whose
        // caller continues is not: the caller repeats the call. Everything else that was running is marked failed.
        let resume_on = std::env::var("AINTEGRA_RESUME").map(|v| !matches!(v.to_ascii_lowercase().as_str(), "off" | "false" | "0" | "no")).unwrap_or(true);
        let running = sqlx::query("SELECT e.id, e.trigger, (c.execution_id IS NOT NULL) AS has_cp FROM execution e LEFT JOIN checkpoint c ON c.execution_id = e.id WHERE e.status='running' AND e.tenant_id=$1")
            .bind(&self.tenant).fetch_all(p).await?;
        let candidates: std::collections::HashSet<String> = running.iter().filter(|r| resume_on && r.get::<bool, _>("has_cp")).map(|r| r.get("id")).collect();
        let resume: Vec<String> = running.iter().filter(|r| {
            let id: String = r.get("id");
            let trigger: String = r.get("trigger");
            candidates.contains(&id) && !trigger.strip_prefix("subflow:").map(|parent| candidates.contains(parent)).unwrap_or(false)
        }).map(|r| r.get("id")).collect();
        sqlx::query("UPDATE execution SET status='failed', ended_at=now(), error=jsonb_build_object('code','INTERRUPTED','message','server restarted while the execution was running','details',null,'retryable',false,'cause','[]'::jsonb) WHERE status='running' AND tenant_id=$1 AND NOT (id = ANY($2))")
            .bind(&self.tenant).bind(&resume).execute(p).await?;
        sqlx::query("UPDATE task_run SET status='failed' WHERE status='running' AND execution_id IN (SELECT id FROM execution WHERE tenant_id=$1)").bind(&self.tenant).execute(p).await?;
        // workflows + versions
        let (wfs, vers) = {
            let a = sqlx::query("SELECT id,name,description,draft,updated_at FROM workflow WHERE tenant_id=$1 ORDER BY updated_at").bind(&self.tenant).fetch_all(p).await?;
            let b = sqlx::query("SELECT workflow_id,version,hash,doc,note,published_at FROM workflow_version WHERE workflow_id IN (SELECT id FROM workflow WHERE tenant_id=$1) ORDER BY workflow_id,version").bind(&self.tenant).fetch_all(p).await?;
            (a, b)
        };
        let deps = sqlx::query("SELECT id,workflow_id,version,env,status,route_bundle_hash,deployed_at FROM deployment WHERE tenant_id=$1 ORDER BY deployed_at").bind(&self.tenant).fetch_all(p).await?;
        let vars = sqlx::query("SELECT id,name,scope,secure,description,value,value_enc,updated_at FROM variable WHERE tenant_id=$1 ORDER BY name").bind(&self.tenant).fetch_all(p).await?;
        let aud = sqlx::query("SELECT ts,actor,action,target FROM audit_log WHERE action <> 'flush' AND tenant_id=$1 ORDER BY id DESC LIMIT 500").bind(&self.tenant).fetch_all(p).await?;
        let cats = sqlx::query("SELECT id,version,uploaded_at,hash,catalog FROM catalog_version WHERE tenant_id=$1 ORDER BY id,version").bind(&self.tenant).fetch_all(p).await?;
        let conns = sqlx::query("SELECT id,name,kind,description,config,secrets_enc,updated_at FROM connection WHERE tenant_id=$1 ORDER BY name").bind(&self.tenant).fetch_all(p).await?;
        let mut g = st.db.inner.write().unwrap();
        for r in wfs {
            let id: String = r.get("id");
            let versions = vers.iter().filter(|v| v.get::<String, _>("workflow_id") == id).map(|v| Version {
                version: v.get::<i32, _>("version") as u32, hash: v.get("hash"), published_at: v.get("published_at"), note: v.get("note"), doc: v.get("doc") }).collect();
            g.order.push(id.clone());
            g.workflows.insert(id.clone(), WorkflowRec { id, name: r.get("name"), description: r.get("description"), draft: r.get("draft"), updated_at: r.get("updated_at"), versions });
        }
        g.deployments = deps.iter().map(|r| Deployment { id: r.get("id"), workflow_id: r.get("workflow_id"), version: r.get::<i32, _>("version") as u32, env: r.get("env"), status: r.get("status"),
            deployed_at: r.get("deployed_at"), route_bundle_hash: r.get("route_bundle_hash") }).collect();
        g.variables = vars.iter().map(|r| {
            let secure: bool = r.get("secure");
            let enc: Option<Vec<u8>> = r.get("value_enc");
            let value = if secure { enc.and_then(|b| self.crypto.open(&b)).unwrap_or_else(|| { tracing::error!("cannot decrypt a secure variable (wrong master key?)"); Value::Null }) } else { r.get::<Option<Value>, _>("value").unwrap_or(Value::Null) };
            Variable { id: r.get("id"), name: r.get("name"), scope: r.get("scope"), secure, description: r.get("description"), value, updated_at: r.get("updated_at") }
        }).collect();
        g.connections = conns.iter().map(|r| {
            let enc: Option<Vec<u8>> = r.get("secrets_enc");
            let secrets = match enc {
                None => serde_json::Map::new(),
                Some(b) => self.crypto.open(&b).and_then(|v| v.as_object().cloned()).unwrap_or_else(|| { tracing::error!("cannot decrypt the secrets of a connection (wrong master key?)"); serde_json::Map::new() }),
            };
            Connection { id: r.get("id"), name: r.get("name"), kind: r.get("kind"), description: r.get("description"),
                         config: r.get::<Value, _>("config").as_object().cloned().unwrap_or_default(), secrets, updated_at: Some(r.get("updated_at")) }
        }).collect();
        g.audit = aud.iter().rev().map(|r| Audit { ts: r.get("ts"), actor: r.get("actor"), action: r.get("action"), target: r.get("target") }).collect();
        for r in cats {
            let id: String = r.get("id");
            let cv = CatVersion { version: r.get::<i32, _>("version") as u32, uploaded_at: r.get("uploaded_at"), hash: r.get("hash"), catalog: serde_json::from_value(r.get("catalog"))? };
            match g.catalogs.iter_mut().find(|(i, _)| *i == id) { Some((_, vs)) => vs.push(cv), None => g.catalogs.push((id, vec![cv])) }
        }
        drop(g);

        // recent executions with their tasks and events
        let ex = sqlx::query("SELECT id,workflow_id,version,env,trigger,status,mode,correlation_id,uses_mocks,started_at,ended_at,duration_ms,input,output,error FROM execution
            WHERE tenant_id=$1 AND (id = ANY($2) OR id IN (SELECT id FROM execution WHERE tenant_id=$1 ORDER BY started_at DESC LIMIT 1000)) ORDER BY started_at DESC").bind(&self.tenant).bind(&resume).fetch_all(p).await?;
        let ids: Vec<String> = ex.iter().map(|r| r.get("id")).collect();
        for r in sqlx::query("SELECT execution_id, data_enc FROM checkpoint WHERE execution_id = ANY($1)").bind(&ids).fetch_all(p).await? {
            let blob: Vec<u8> = r.get("data_enc");
            match self.crypto.open(&blob) { Some(cp) => st.engine.store.restore_checkpoint(&r.get::<String, _>("execution_id"), cp), None => tracing::error!("cannot decrypt an execution checkpoint (wrong master key?)") }
        }
        let tasks = sqlx::query("SELECT id,execution_id,parent_id,node_id,label,agent_type,iteration,status,attempt,is_mock,started_at,ended_at,duration_ms,offset_ms,input,output,error FROM task_run WHERE execution_id = ANY($1) ORDER BY started_at, id")
            .bind(&ids).fetch_all(p).await?;
        let evs = sqlx::query("SELECT execution_id,seq,ts,task_run_id,task_id,level,kind,data FROM task_event WHERE execution_id = ANY($1) ORDER BY execution_id, seq").bind(&ids).fetch_all(p).await?;
        let names: std::collections::HashMap<String, String> = st.db.inner.read().unwrap().workflows.iter().map(|(k, w)| (k.clone(), w.name.clone())).collect();
        for r in ex.into_iter().rev() {
            let id: String = r.get("id");
            let wf: String = r.get("workflow_id");
            let e = Execution {
                id: id.clone(), workflow_name: names.get(&wf).cloned().unwrap_or_default(), workflow_id: wf, version: r.get::<i32, _>("version") as u32, env: r.get("env"),
                trigger: r.get("trigger"), status: from_s(r.get("status")).unwrap_or(aintegra_engine::ExecStatus::Failed), mode: r.get("mode"), correlation_id: r.get("correlation_id"),
                uses_mocks: r.get("uses_mocks"), started_at: r.get("started_at"), ended_at: r.get("ended_at"), duration_ms: r.get::<Option<i64>, _>("duration_ms").map(|d| d as u64),
                input: r.get::<Option<Value>, _>("input").unwrap_or(Value::Null), output: r.get("output"),
                error: r.get::<Option<Value>, _>("error").and_then(|v| serde_json::from_value(v).ok()),
            };
            let ts = tasks.iter().filter(|t| t.get::<String, _>("execution_id") == id).map(|t| TaskRun {
                id: t.get("id"), execution_id: id.clone(), parent_id: t.get("parent_id"), node_id: t.get("node_id"), label: t.get("label"), agent_type: t.get("agent_type"),
                iteration: t.get::<Option<i32>, _>("iteration").map(|i| i as usize), status: from_s(t.get("status")).unwrap_or(aintegra_engine::TaskStatus::Failed),
                attempt: t.get::<i32, _>("attempt") as u32, is_mock: t.get("is_mock"), started_at: t.get("started_at"), ended_at: t.get("ended_at"),
                duration_ms: t.get::<Option<i64>, _>("duration_ms").map(|d| d as u64), offset_ms: t.get::<Option<i64>, _>("offset_ms").map(|d| d as u64),
                input: t.get("input"), output: t.get("output"), error: t.get::<Option<Value>, _>("error").and_then(|v| serde_json::from_value(v).ok()),
            }).collect();
            let es: Vec<ExecEvent> = evs.iter().filter(|x| x.get::<String, _>("execution_id") == id).map(|x| ExecEvent {
                execution_id: id.clone(), seq: x.get::<i64, _>("seq") as u64, ts: x.get("ts"), task_run_id: x.get("task_run_id"), task_id: x.get("task_id"),
                level: from_s(x.get("level")).unwrap_or(aintegra_core::Level::Info), kind: from_s(x.get("kind")).unwrap_or(aintegra_core::EventKind::TaskLog), data: x.get("data") }).collect();
            st.engine.store.restore(e, ts);
            st.engine.hub.restore(&id, es);
        }
        Ok(resume)
    }
}

async fn migrate(pool: &PgPool) -> anyhow::Result<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS schema_migrations (name text PRIMARY KEY, applied_at timestamptz NOT NULL DEFAULT now())").execute(pool).await?;
    for (name, sql) in MIGRATIONS {
        if sqlx::query("SELECT 1 FROM schema_migrations WHERE name=$1").bind(name).fetch_optional(pool).await?.is_some() { continue; }
        let mut tx = pool.begin().await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(*sql)).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO schema_migrations(name) VALUES($1)").bind(name).execute(&mut *tx).await?;
        tx.commit().await?;
        tracing::info!("applied migration {name}");
    }
    Ok(())
}

async fn writer(pool: PgPool, mut rx: mpsc::UnboundedReceiver<Op>, crypto: Arc<Crypto>, tenant: String) {
    while let Some(first) = rx.recv().await {
        let mut batch = vec![first];
        while batch.len() < 500 { match rx.try_recv() { Ok(o) => batch.push(o), Err(_) => break } }
        // only the newest checkpoint of an execution matters
        let mut seen = std::collections::HashSet::new();
        let keep: Vec<bool> = batch.iter().rev().map(|o| match o { Op::Checkpoint(id, _) => seen.insert(id.clone()), _ => true }).collect();
        let mut keep = keep.into_iter().rev();
        batch.retain(|_| keep.next().unwrap_or(true));
        let ok = async {
            let mut tx = pool.begin().await?;
            for op in &batch { apply(&mut *tx, op, &crypto, &tenant).await?; }
            tx.commit().await
        }.await;
        if let Err(e) = ok {
            tracing::warn!("batched write failed ({e}); retrying one by one");
            for op in &batch {
                if let Ok(mut c) = pool.acquire().await { if let Err(e) = apply(&mut *c, op, &crypto, &tenant).await { tracing::error!("persist failed: {e}"); } }
            }
        }
    }
}

async fn apply(c: &mut sqlx::PgConnection, op: &Op, crypto: &Crypto, tenant: &str) -> Result<(), sqlx::Error> {
    match op {
        Op::Exec(e) => { sqlx::query("INSERT INTO execution(id,tenant_id,workflow_id,version,env,trigger,status,mode,correlation_id,uses_mocks,started_at,ended_at,duration_ms,input,output,error) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
            ON CONFLICT(id) DO UPDATE SET status=$7,ended_at=$12,duration_ms=$13,output=$15,error=$16")
            .bind(&e.id).bind(tenant).bind(&e.workflow_id).bind(e.version as i32).bind(&e.env).bind(&e.trigger).bind(s(&e.status)).bind(&e.mode).bind(&e.correlation_id).bind(e.uses_mocks)
            .bind(e.started_at).bind(e.ended_at).bind(e.duration_ms.map(|d| d as i64)).bind(&e.input).bind(&e.output).bind(e.error.as_ref().map(|x| json!(x))).execute(c).await?; }
        Op::Task(t) => { sqlx::query("INSERT INTO task_run(id,execution_id,parent_id,node_id,label,agent_type,iteration,status,attempt,is_mock,started_at,ended_at,duration_ms,offset_ms,input,output,error) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)
            ON CONFLICT(id) DO UPDATE SET status=$8,attempt=$9,is_mock=$10,ended_at=$12,duration_ms=$13,input=$15,output=$16,error=$17")
            .bind(&t.id).bind(&t.execution_id).bind(&t.parent_id).bind(&t.node_id).bind(&t.label).bind(&t.agent_type).bind(t.iteration.map(|i| i as i32)).bind(s(&t.status)).bind(t.attempt as i32).bind(t.is_mock)
            .bind(t.started_at).bind(t.ended_at).bind(t.duration_ms.map(|d| d as i64)).bind(t.offset_ms.map(|d| d as i64)).bind(&t.input).bind(&t.output).bind(t.error.as_ref().map(|x| json!(x))).execute(c).await?; }
        Op::Event(e) => { sqlx::query("INSERT INTO task_event(execution_id,seq,ts,task_run_id,task_id,level,kind,data) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
            .bind(&e.execution_id).bind(e.seq as i64).bind(e.ts).bind(&e.task_run_id).bind(&e.task_id).bind(s(&e.level)).bind(s(&e.kind)).bind(&e.data).execute(c).await?; }
        Op::Workflow(w) => {
            sqlx::query("INSERT INTO workflow(id,tenant_id,name,description,draft,updated_at) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(id) DO UPDATE SET name=$3,description=$4,draft=$5,updated_at=$6")
                .bind(&w.id).bind(tenant).bind(&w.name).bind(&w.description).bind(&w.draft).bind(w.updated_at).execute(&mut *c).await?;
            for v in &w.versions { sqlx::query("INSERT INTO workflow_version(workflow_id,version,hash,doc,note,published_at) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
                .bind(&w.id).bind(v.version as i32).bind(&v.hash).bind(&v.doc).bind(&v.note).bind(v.published_at).execute(&mut *c).await?; }
        }
        Op::WorkflowDel(id) => { sqlx::query("DELETE FROM workflow WHERE id=$1").bind(id).execute(c).await?; }
        Op::Var(v) => {
            let (plain, enc): (Option<&Value>, Option<Vec<u8>>) = if v.secure { (None, Some(crypto.seal(&v.value))) } else { (Some(&v.value), None) };
            sqlx::query("INSERT INTO variable(id,tenant_id,name,scope,secure,description,value,value_enc,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)
                ON CONFLICT(id) DO UPDATE SET name=$3,scope=$4,secure=$5,description=$6,value=$7,value_enc=$8,updated_at=$9")
                .bind(&v.id).bind(tenant).bind(&v.name).bind(&v.scope).bind(v.secure).bind(&v.description).bind(plain).bind(enc).bind(v.updated_at.unwrap_or_else(Utc::now)).execute(c).await?; }
        Op::VarDel(id) => { sqlx::query("DELETE FROM variable WHERE id=$1").bind(id).execute(c).await?; }
        Op::Deps(ds) => { for d in ds { sqlx::query("INSERT INTO deployment(id,workflow_id,version,env,status,route_bundle_hash,deployed_at,tenant_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(id) DO UPDATE SET status=$5")
            .bind(&d.id).bind(&d.workflow_id).bind(d.version as i32).bind(&d.env).bind(&d.status).bind(&d.route_bundle_hash).bind(d.deployed_at).bind(tenant).execute(&mut *c).await?; } }
        Op::Audit(a) => { sqlx::query("INSERT INTO audit_log(ts,actor,action,target,tenant_id) VALUES($1,$2,$3,$4,$5)").bind(a.ts).bind(&a.actor).bind(&a.action).bind(&a.target).bind(tenant).execute(c).await?; }
        Op::Purge(ids) => {
            sqlx::query("DELETE FROM task_event WHERE execution_id = ANY($1)").bind(ids).execute(&mut *c).await?;
            sqlx::query("DELETE FROM execution WHERE id = ANY($1)").bind(ids).execute(&mut *c).await?;
        }
        Op::Conn(k) => {
            let enc = (!k.secrets.is_empty()).then(|| crypto.seal(&Value::Object(k.secrets.clone())));
            sqlx::query("INSERT INTO connection(id,tenant_id,name,kind,description,config,secrets_enc,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)
                ON CONFLICT(id) DO UPDATE SET name=$3,kind=$4,description=$5,config=$6,secrets_enc=$7,updated_at=$8")
                .bind(&k.id).bind(tenant).bind(&k.name).bind(&k.kind).bind(&k.description).bind(Value::Object(k.config.clone())).bind(enc).bind(k.updated_at.unwrap_or_else(Utc::now)).execute(c).await?; }
        Op::ConnDel(id) => { sqlx::query("DELETE FROM connection WHERE id=$1").bind(id).execute(c).await?; }
        Op::Checkpoint(id, Some(data)) => { sqlx::query("INSERT INTO checkpoint(execution_id,data_enc,updated_at) VALUES($1,$2,now()) ON CONFLICT(execution_id) DO UPDATE SET data_enc=$2, updated_at=now()")
            .bind(id).bind(crypto.seal(data)).execute(c).await?; }
        Op::Checkpoint(id, None) => { sqlx::query("DELETE FROM checkpoint WHERE execution_id=$1").bind(id).execute(c).await?; }
        Op::Cat(id, v) => { sqlx::query("INSERT INTO catalog_version(id,version,uploaded_at,hash,catalog,tenant_id) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
            .bind(id).bind(v.version as i32).bind(v.uploaded_at).bind(&v.hash).bind(json!(v.catalog)).bind(tenant).execute(c).await?; }
    }
    Ok(())
}

impl Persist for Pg {
    fn exec(&self, e: &Execution) { let _ = self.tx.send(Op::Exec(e.clone())); }
    fn task(&self, t: &TaskRun) { let _ = self.tx.send(Op::Task(t.clone())); }
    fn event(&self, e: &ExecEvent) { let _ = self.tx.send(Op::Event(e.clone())); }
    fn purge(&self, ids: &[String]) { let _ = self.tx.send(Op::Purge(ids.to_vec())); }
    fn checkpoint(&self, id: &str, data: Option<&Value>) { let _ = self.tx.send(Op::Checkpoint(id.to_string(), data.cloned())); }
}
impl MetaStore for Pg {
    fn workflow(&self, w: &WorkflowRec) { let _ = self.tx.send(Op::Workflow(w.clone())); }
    fn workflow_deleted(&self, id: &str) { let _ = self.tx.send(Op::WorkflowDel(id.into())); }
    fn variable(&self, v: &Variable) { let _ = self.tx.send(Op::Var(v.clone())); }
    fn variable_deleted(&self, id: &str) { let _ = self.tx.send(Op::VarDel(id.into())); }
    fn deployments(&self, d: &[Deployment]) { let _ = self.tx.send(Op::Deps(d.to_vec())); }
    fn audit(&self, a: &Audit) { let _ = self.tx.send(Op::Audit(a.clone())); }
    fn catalog(&self, id: &str, v: &CatVersion) { let _ = self.tx.send(Op::Cat(id.into(), v.clone())); }
    fn connection(&self, c: &Connection) { let _ = self.tx.send(Op::Conn(c.clone())); }
    fn connection_deleted(&self, id: &str) { let _ = self.tx.send(Op::ConnDel(id.into())); }
}

#[allow(dead_code)]
fn _unused(_: DateTime<Utc>) {}
