use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pricing_server::{
    AppState, api,
    config::Config,
    engine::{EngineRegistry, PriceRequest, PriceResponse, PricingEngine},
    error::AppError,
};
use serde_json::{Value, json};
use tower::ServiceExt;

/// 지정 시간 동안 블로킹하는 테스트 엔진
struct SlowEngine {
    delay: Duration,
    concurrency: usize,
}

impl PricingEngine for SlowEngine {
    fn name(&self) -> &str {
        "slow"
    }
    fn price(&self, req: &PriceRequest) -> Result<PriceResponse, AppError> {
        std::thread::sleep(self.delay);
        Ok(PriceResponse { engine: "slow".into(), product: req.product.clone(), result: json!({}) })
    }
    fn max_concurrency(&self) -> usize {
        self.concurrency
    }
}

fn app_with(slow: Option<SlowEngine>, queue_timeout_ms: u64) -> axum::Router {
    let mut config = Config::default();
    config.pool.queue_timeout_ms = queue_timeout_ms;
    let mut engines = EngineRegistry::from_config(&config).unwrap();
    if let Some(slow) = slow {
        engines.register(Arc::new(slow));
    }
    api::router(AppState::new(engines, &config))
}

fn app() -> axum::Router {
    app_with(None, 1000)
}

async fn call_on(app: axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn call(req: Request<Body>) -> (StatusCode, Value) {
    call_on(app(), req).await
}

fn post(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn health_ok() {
    let (status, body) = call(Request::get("/health").body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn price_european_call() {
    let (status, body) = call(post(
        "/v1/engines/reference/price",
        json!({
            "product": "european_option",
            "params": { "option_type": "call", "spot": 100, "strike": 100,
                        "maturity": 1, "rate": 0.05, "volatility": 0.2 }
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    let price = body["result"]["price"].as_f64().unwrap();
    assert!((price - 10.450_583_572).abs() < 1e-6);
}

#[tokio::test]
async fn unknown_engine_is_404() {
    let (status, body) = call(post("/v1/engines/nope/price", json!({ "product": "x" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "NOT_FOUND");
}

#[tokio::test]
async fn invalid_params_is_400() {
    let (status, _) = call(post(
        "/v1/engines/reference/price",
        json!({ "product": "european_option", "params": { "spot": -1 } }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_requests_run_in_parallel() {
    let app = app_with(Some(SlowEngine { delay: Duration::from_millis(300), concurrency: 8 }), 5000);
    let started = Instant::now();
    let calls = (0..8).map(|_| call_on(app.clone(), post("/v1/engines/slow/price", json!({ "product": "x" }))));
    let results = futures_join_all(calls).await;
    assert!(results.iter().all(|(s, _)| *s == StatusCode::OK));
    // 직렬이면 2.4초
    assert!(started.elapsed() < Duration::from_millis(900), "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_engine_returns_503_after_queue_timeout() {
    let app = app_with(Some(SlowEngine { delay: Duration::from_millis(500), concurrency: 1 }), 100);
    let a = call_on(app.clone(), post("/v1/engines/slow/price", json!({ "product": "x" })));
    let b = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        call_on(app.clone(), post("/v1/engines/slow/price", json!({ "product": "x" }))).await
    };
    let ((sa, _), (sb, body)) = tokio::join!(a, b);
    assert_eq!(sa, StatusCode::OK);
    assert_eq!(sb, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "BUSY");
}

/// futures 크레이트 없이 여러 future 를 동시에 실행
async fn futures_join_all<F: std::future::Future + Send + 'static>(futs: impl Iterator<Item = F>) -> Vec<F::Output>
where
    F::Output: Send + 'static,
{
    let handles: Vec<_> = futs.map(tokio::spawn).collect();
    let mut out = Vec::new();
    for h in handles {
        out.push(h.await.unwrap());
    }
    out
}
