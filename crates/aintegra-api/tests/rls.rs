//! Row-level security between tenants. Needs AINTEGRA_TEST_DATABASE_URL (a superuser/owner); uses `SET ROLE` to act as an ordinary role.
use aintegra_api::pg::{Crypto, Pg};
use sqlx::{Connection, Row};

#[tokio::test(flavor = "multi_thread")]
async fn tenants_cannot_see_or_change_each_others_rows() {
    let Ok(url) = std::env::var("AINTEGRA_TEST_DATABASE_URL") else { eprintln!("skipped: no AINTEGRA_TEST_DATABASE_URL"); return };
    let _ = Pg::connect(&url, Crypto::from_env().unwrap()).await.unwrap(); // applies the migrations
    let mut c = sqlx::PgConnection::connect(&url).await.unwrap();
    for q in ["DROP ROLE IF EXISTS rls_app", "CREATE ROLE rls_app NOLOGIN", "GRANT ALL ON ALL TABLES IN SCHEMA public TO rls_app", "GRANT ALL ON ALL SEQUENCES IN SCHEMA public TO rls_app",
              "INSERT INTO tenant VALUES ('rls-a','A'),('rls-b','B') ON CONFLICT DO NOTHING"] {
        // the role may be owned by an earlier run's grants; ignore the drop failure only
        let r = sqlx::query(sqlx::AssertSqlSafe(q.to_string())).execute(&mut c).await;
        if !q.starts_with("DROP") { r.unwrap(); }
    }
    let as_tenant = |t: &'static str| format!("SELECT set_config('app.tenant','{t}',false)");
    sqlx::query("SET ROLE rls_app").execute(&mut c).await.unwrap();
    for (t, wf, exec) in [("rls-a", "rls_wf_a", "rls_ex_a"), ("rls-b", "rls_wf_b", "rls_ex_b")] {
        sqlx::query(sqlx::AssertSqlSafe(as_tenant(t))).execute(&mut c).await.unwrap();
        sqlx::query("INSERT INTO workflow(id,tenant_id,name,draft) VALUES($1,$2,'n','{}')").bind(wf).bind(t).execute(&mut c).await.unwrap();
        sqlx::query("INSERT INTO workflow_version(workflow_id,version,hash,doc) VALUES($1,1,'h','{}')").bind(wf).execute(&mut c).await.unwrap();
        sqlx::query("INSERT INTO execution(id,tenant_id,workflow_id,version,env,trigger,status,mode,correlation_id,started_at) VALUES($1,$2,$3,1,'dev','manual','succeeded','sync','c',now())").bind(exec).bind(t).bind(wf).execute(&mut c).await.unwrap();
        sqlx::query("INSERT INTO audit_log(actor,action,target) VALUES('x','rls.test',$1)").bind(t).execute(&mut c).await.unwrap();
    }
    // tenant a sees only its own rows, in the parent and the child tables
    sqlx::query(sqlx::AssertSqlSafe(as_tenant("rls-a"))).execute(&mut c).await.unwrap();
    let ids: Vec<String> = sqlx::query("SELECT id FROM workflow WHERE id LIKE 'rls_wf_%'").fetch_all(&mut c).await.unwrap().iter().map(|r| r.get(0)).collect();
    assert_eq!(ids, vec!["rls_wf_a"]);
    assert_eq!(sqlx::query("SELECT 1 FROM workflow_version WHERE workflow_id LIKE 'rls_wf_%'").fetch_all(&mut c).await.unwrap().len(), 1);
    assert_eq!(sqlx::query("SELECT 1 FROM execution WHERE id LIKE 'rls_ex_%'").fetch_all(&mut c).await.unwrap().len(), 1);
    assert_eq!(sqlx::query("SELECT 1 FROM audit_log WHERE action='rls.test'").fetch_all(&mut c).await.unwrap().len(), 1);
    // cannot write into, change or delete another tenant's data
    assert!(sqlx::query("INSERT INTO workflow(id,tenant_id,name,draft) VALUES('rls_wf_x','rls-b','n','{}')").execute(&mut c).await.is_err());
    assert_eq!(sqlx::query("UPDATE workflow SET name='hacked' WHERE id='rls_wf_b'").execute(&mut c).await.unwrap().rows_affected(), 0);
    assert_eq!(sqlx::query("DELETE FROM workflow WHERE id='rls_wf_b'").execute(&mut c).await.unwrap().rows_affected(), 0);
    // without a tenant nothing is visible
    sqlx::query("SELECT set_config('app.tenant','',false)").execute(&mut c).await.unwrap();
    assert_eq!(sqlx::query("SELECT 1 FROM workflow WHERE id LIKE 'rls_wf_%'").fetch_all(&mut c).await.unwrap().len(), 0);
    // clean up as the owner
    sqlx::query("RESET ROLE").execute(&mut c).await.unwrap();
    for q in ["DELETE FROM execution WHERE id LIKE 'rls_ex_%'", "DELETE FROM workflow_version WHERE workflow_id LIKE 'rls_wf_%'", "DELETE FROM workflow WHERE id LIKE 'rls_wf_%'", "DELETE FROM audit_log WHERE action='rls.test'",
              "DELETE FROM tenant WHERE id IN ('rls-a','rls-b')"] { sqlx::query(sqlx::AssertSqlSafe(q.to_string())).execute(&mut c).await.unwrap(); }
    let _ = sqlx::query("REVOKE ALL ON ALL TABLES IN SCHEMA public FROM rls_app").execute(&mut c).await;
    let _ = sqlx::query("REVOKE ALL ON ALL SEQUENCES IN SCHEMA public FROM rls_app").execute(&mut c).await;
    let _ = sqlx::query("DROP ROLE rls_app").execute(&mut c).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_tenants_in_one_database_load_only_their_own_data() {
    use aintegra_api::{pg::Pg, AppState};
    let Ok(url) = std::env::var("AINTEGRA_TEST_DATABASE_URL") else { return };
    let crypto = std::sync::Arc::new(Crypto::from_secret("k"));
    let (ta, tb) = ("mt-a", "mt-b");
    let mut states = vec![];
    for t in [ta, tb] {
        let st = AppState::for_tenant(t);
        let pg = Pg::connect_tenant(&url, crypto.clone(), t).await.unwrap();
        pg.attach(&st).await.unwrap();
        states.push((t, pg, st));
    }
    // create through the state's db handle (non-default tenants need credentials on the HTTP API)
    for (t, pg, st) in &states {
        let name = if *t == ta { "mt-alpha" } else { "mt-beta" };
        { let mut g = st.db.inner.write().unwrap();
          let rec = aintegra_api::db::WorkflowRec { id: format!("wf_{name}"), name: name.into(), description: String::new(), draft: serde_json::json!({"id": format!("wf_{name}"), "name": name, "nodes": []}), updated_at: chrono::Utc::now(), versions: vec![] };
          if let Some(m) = &g.meta { m.workflow(&rec); }
          g.order.push(rec.id.clone()); g.workflows.insert(rec.id.clone(), rec); }
        pg.flush().await;
    }
    // "restart": fresh states load from the database
    for (t, want) in [(ta, "mt-alpha"), (tb, "mt-beta")] {
        let st = AppState::for_tenant(t);
        Pg::connect_tenant(&url, crypto.clone(), t).await.unwrap().attach(&st).await.unwrap();
        let names: Vec<String> = st.db.inner.read().unwrap().workflows.values().map(|w| w.name.clone()).collect();
        assert_eq!(names, vec![want.to_string()], "tenant {t}");
    }
    let mut c = sqlx::PgConnection::connect(&url).await.unwrap();
    for q in ["DELETE FROM workflow WHERE tenant_id IN ('mt-a','mt-b')", "DELETE FROM audit_log WHERE tenant_id IN ('mt-a','mt-b')", "DELETE FROM tenant WHERE id IN ('mt-a','mt-b')"] { sqlx::query(sqlx::AssertSqlSafe(q.to_string())).execute(&mut c).await.unwrap(); }
}
