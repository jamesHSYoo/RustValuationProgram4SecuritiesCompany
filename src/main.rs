use pricing_server::{AppState, api, config::Config, engine::EngineRegistry};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tower_http=info".into()))
        .init();

    let config = Config::load()?;

    // 엔진 로드(DLL 로드, 워커 프로세스 기동)는 블로킹 작업
    let cfg = config.clone();
    let engines = tokio::task::spawn_blocking(move || EngineRegistry::from_config(&cfg)).await??;
    for (name, max, _) in engines.status() {
        tracing::info!(engine = %name, max_concurrency = max, "engine ready");
    }

    let app = api::router(AppState::new(engines, &config));

    let listener = tokio::net::TcpListener::bind(config.bind_addr()).await?;
    tracing::info!("listening on http://{}", listener.local_addr()?);

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutdown signal received");
        })
        .await?;
    // AppState drop → WorkerPool drop → 워커 프로세스 종료
    Ok(())
}
