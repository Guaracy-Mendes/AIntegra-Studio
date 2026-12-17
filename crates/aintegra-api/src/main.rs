use aintegra_api::{app, AppState};
use tower_http::services::{ServeDir, ServeFile};

/// `aintegra-api --healthcheck`: exit 0 when the local server answers /healthz (used by the container HEALTHCHECK).
async fn healthcheck() -> ! {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = std::env::var("AINTEGRA_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into()).replace("0.0.0.0", "127.0.0.1");
    let ok = async {
        let mut s = tokio::net::TcpStream::connect(&addr).await.ok()?;
        s.write_all(b"GET /healthz HTTP/1.0\r\n\r\n").await.ok()?;
        let mut b = String::new();
        s.read_to_string(&mut b).await.ok()?;
        b.starts_with("HTTP/1.0 200").then_some(()).or_else(|| b.starts_with("HTTP/1.1 200").then_some(()))
    };
    std::process::exit(if tokio::time::timeout(std::time::Duration::from_secs(3), ok).await.ok().flatten().is_some() { 0 } else { 1 });
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args().any(|a| a == "--healthcheck") { healthcheck().await; }
    tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into())).init();
    let addr = std::env::var("AINTEGRA_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let state = AppState::new();
    let mut pg_handles = vec![];
    // Additional tenants (`AINTEGRA_TENANTS=acme,globex`) run in this process with their own engine, data and credentials;
    // select one with `/t/<tenant>/…` or the `X-Aintegra-Tenant` header.
    let extra: Vec<AppState> = std::env::var("AINTEGRA_TENANTS").unwrap_or_default().split(',').map(str::trim).filter(|t| !t.is_empty() && *t != "default")
        .map(AppState::for_tenant).collect();
    // Durable mode when DATABASE_URL is set; otherwise everything lives in memory.
    if let Ok(url) = std::env::var("DATABASE_URL") {
        let crypto = std::sync::Arc::new(aintegra_api::pg::Crypto::from_env()?);
        let pg = aintegra_api::pg::Pg::connect_tenant(&url, crypto.clone(), aintegra_api::pg::default_tenant()).await?;
        pg.attach(&state).await?;
        pg_handles.push(pg);
        for st in &extra {
            let pg = aintegra_api::pg::Pg::connect_tenant(&url, crypto.clone(), &st.tenant).await?;
            pg.attach(st).await?;
            pg_handles.push(pg);
        }
        tracing::info!("persistence: PostgreSQL");
    } else {
        tracing::warn!("DATABASE_URL not set: running in memory, data is lost on restart");
    }
    for st in &extra {
        if st.api_token.is_none() && st.tokens.is_empty() && st.jwt.is_none() { tracing::warn!("tenant {}: no credentials configured, its management API will refuse every request", st.tenant); }
        aintegra_api::scheduler::spawn(st.clone());
        aintegra_api::alerts::spawn(st.clone(), std::env::var("AINTEGRA_ALERT_WEBHOOK").ok().filter(|v| !v.is_empty()));
        tracing::info!("tenant {} enabled", st.tenant);
    }
    aintegra_api::scheduler::spawn(state.clone());
    if let Some(a) = std::env::var("AINTEGRA_GRPC_ADDR").ok().filter(|v| !v.is_empty()) {
        let a: std::net::SocketAddr = a.parse().map_err(|e| anyhow::anyhow!("AINTEGRA_GRPC_ADDR: {e}"))?;
        tracing::info!("gRPC bridge listening on {a}");
        let tls = aintegra_api::grpc::Tls::from_env();
        if tls.is_none() { tracing::warn!("gRPC bridge without TLS (set AINTEGRA_GRPC_TLS_CERT and AINTEGRA_GRPC_TLS_KEY)"); }
        aintegra_api::grpc::spawn_tls(state.clone(), a, tls);
    }
    aintegra_api::alerts::spawn(state.clone(), std::env::var("AINTEGRA_ALERT_WEBHOOK").ok().filter(|v| !v.is_empty()));
    if let Some(ep) = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").ok().filter(|v| !v.is_empty()) { tracing::info!("exporting traces to {ep}"); aintegra_api::otel::spawn(state.clone(), ep); }
    // retention: finished executions older than AINTEGRA_RETENTION_DAYS (default 30; 0 = keep forever)
    let days: u64 = std::env::var("AINTEGRA_RETENTION_DAYS").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
    if days > 0 {
        let engine = state.engine.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(std::time::Duration::from_secs(3600));
            loop { t.tick().await; let n = engine.purge_older_than(std::time::Duration::from_secs(days * 86_400)); if n > 0 { tracing::info!("retention: removed {n} execution(s) older than {days} day(s)"); } }
        });
    }
    let mut router = app(state);
    // Serve the built web UI (no external assets) when present.
    let web = std::env::var("AINTEGRA_WEB_DIR").unwrap_or_else(|_| "web/dist".into());
    if std::path::Path::new(&web).join("index.html").exists() {
        tracing::info!("serving web UI from {web}");
        router = router.fallback_service(ServeDir::new(&web).fallback(ServeFile::new(format!("{web}/index.html"))));
    }
    if !extra.is_empty() { router = aintegra_api::app_multi(router, extra.into_iter().map(|st| (st.tenant.clone(), app(st))).collect()); }
    tracing::info!("AIntegra API listening on http://{addr}");
    // stop on Ctrl-C / SIGTERM, then let the background writer drain so no accepted change is lost
    let shutdown = async {
        let term = async { #[cfg(unix)] { if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) { s.recv().await; } } #[cfg(not(unix))] std::future::pending::<()>().await };
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term => {} }
        tracing::info!("shutting down");
    };
    axum::serve(listener, router.layer(tower_http::cors::CorsLayer::permissive())).with_graceful_shutdown(shutdown).await?;
    for pg in pg_handles { pg.flush().await; }
    Ok(())
}
