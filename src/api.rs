use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, post},
};
use serde_json::{Value, json};
use tower_http::trace::TraceLayer;

use crate::{
    AppState,
    engine::{PriceRequest, PriceResponse},
    error::AppError,
};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/engines", get(list_engines))
        .route("/v1/engines/{engine}/price", post(price))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

/// 엔진 목록 + 병렬 처리 현황
async fn list_engines(State(state): State<AppState>) -> Json<Value> {
    let detail: Vec<Value> = state
        .engines
        .status()
        .into_iter()
        .map(|(name, max, available)| json!({ "name": name, "max_concurrency": max, "busy": max - available.min(max) }))
        .collect();
    Json(json!({ "engines": state.engines.names(), "detail": detail }))
}

/// `POST /v1/engines/{engine}/price`
///
/// 1. 엔진 슬롯(세마포어) 확보 — 모두 사용 중이면 `queue_timeout` 까지 대기, 초과 시 503
/// 2. 블로킹 계산을 `spawn_blocking` 으로 실행 — tokio 워커 스레드를 막지 않음
///
/// 요청마다 독립적으로 처리되므로 여러 사용자의 요청은 엔진 슬롯 수만큼 동시에 계산된다.
async fn price(
    State(state): State<AppState>,
    Path(engine): Path<String>,
    Json(req): Json<PriceRequest>,
) -> Result<Json<PriceResponse>, AppError> {
    let slot = state
        .engines
        .get(&engine)
        .ok_or_else(|| AppError::NotFound(format!("engine '{engine}'")))?;

    let queued = std::time::Instant::now();
    let permit = tokio::time::timeout(state.queue_timeout, slot.permits.clone().acquire_owned())
        .await
        .map_err(|_| {
            AppError::Busy(format!("engine '{engine}' is busy (waited {} ms)", state.queue_timeout.as_millis()))
        })?
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let waited = queued.elapsed();

    let started = std::time::Instant::now();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit; // 계산이 끝날 때 슬롯 반환 (클라이언트가 끊어도 계산 완료 후 반환)
        slot.engine.price(&req)
    })
    .await
    .map_err(|e| AppError::Internal(format!("worker join error: {e}")))??;

    tracing::debug!(
        engine,
        queued_ms = waited.as_millis() as u64,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "priced"
    );
    Ok(Json(result))
}
