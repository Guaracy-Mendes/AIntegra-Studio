use aintegra_api::{app, AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into())).init();
    let addr = std::env::var("AINTEGRA_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("AIntegra API listening on http://{addr}");
    let router = app(AppState::new()).layer(tower_http::cors::CorsLayer::permissive());
    axum::serve(listener, router).await?;
    Ok(())
}
