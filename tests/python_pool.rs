//! Python 워커 풀 통합 테스트.
//! - config/app.toml 의 [engines.python].home 을 사용. 없으면 건너뛴다.
//! - pricing_worker.exe, py_engine.dll 이 필요하다: `cargo build --workspace` 후 `cargo test --workspace`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pricing_server::config::{Config, PythonConfig};
use pricing_server::engine::pool::{WorkerLaunch, WorkerPool};
use pricing_server::engine::{PriceRequest, PricingEngine, python};
use pricing_server::error::AppError;
use serde_json::json;

fn target_file(name: &str) -> PathBuf {
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(profile).join(name);
    assert!(path.exists(), "{} 없음 — 먼저 `cargo build --workspace` 실행", path.display());
    path
}

/// module 을 지정해 워커 풀 생성. Python 미설정이면 None.
fn pool(module: &str, workers: usize, request_timeout: Duration) -> Option<Arc<WorkerPool>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = Config::from_file(&root.join("config/app.toml")).expect("config/app.toml");
    let Some(base) = config.engines.python else {
        eprintln!("skip: [engines.python] not configured");
        return None;
    };
    let exe = if cfg!(windows) { ".exe" } else { "" };
    let dll = if cfg!(windows) { "py_engine.dll" } else { "libpy_engine.so" };
    let cfg = PythonConfig {
        home: base.home,
        module: root.join(module),
        plugin: Some(target_file(dll)),
        workers: Some(workers),
    };
    let launch = WorkerLaunch {
        exe: target_file(&format!("pricing_worker{exe}")),
        spec: python::worker_spec(&cfg).unwrap(),
        envs: python::worker_env(&cfg).unwrap(),
        startup_timeout: Duration::from_secs(60),
    };
    Some(Arc::new(WorkerPool::start("python", launch, workers, request_timeout).unwrap()))
}

fn req(product: &str, params: serde_json::Value) -> PriceRequest {
    PriceRequest { product: product.into(), params }
}

#[test]
fn sample_pricer_values_and_errors() {
    let Some(pool) = pool("pricers/sample_pricer.py", 1, Duration::from_secs(10)) else { return };

    let res = pool
        .price(&req("european_option", json!({ "option_type": "call", "spot": 100, "strike": 100,
                                                "maturity": 1, "rate": 0.05, "volatility": 0.2 })))
        .unwrap();
    let price = res.result["price"].as_f64().unwrap();
    println!("Price : {}", price);
    assert!((price - 10.450_583_572).abs() < 1e-6, "price = {price}");

    let err = pool.price(&req("unknown", json!({}))).unwrap_err();
    assert!(matches!(err, AppError::Engine(ref m) if m.contains("KeyError")), "{err}");
}

#[test]
fn requests_run_in_parallel_across_workers() {
    let Some(pool) = pool("tests/fixtures/pool_test_pricer.py", 4, Duration::from_secs(10)) else { return };

    // 0.5초짜리 4건 동시 요청 → 직렬이면 2초, 병렬이면 ~0.5초
    let started = Instant::now();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let pool = pool.clone();
            std::thread::spawn(move || pool.price(&req("sleep", json!({ "seconds": 0.5 }))).unwrap())
        })
        .collect();
    let pids: HashSet<u64> = handles.into_iter().map(|h| h.join().unwrap().result["pid"].as_u64().unwrap()).collect();
    let elapsed = started.elapsed();

    assert_eq!(pids.len(), 4, "4개의 서로 다른 워커 프로세스가 처리해야 함");
    assert!(elapsed < Duration::from_millis(1200), "병렬 처리되지 않음: {elapsed:?}");
}

#[test]
fn hung_or_crashed_worker_is_replaced() {
    let Some(pool) = pool("tests/fixtures/pool_test_pricer.py", 1, Duration::from_millis(1500)) else { return };

    // print() 는 프로토콜을 깨지 않음
    pool.price(&req("noisy", json!({}))).unwrap();

    // 무한 대기 → 504 성격의 Timeout, 워커 교체 후 정상 처리
    let err = pool.price(&req("hang", json!({}))).unwrap_err();
    assert!(matches!(err, AppError::Timeout(_)), "{err}");
    pool.price(&req("sleep", json!({ "seconds": 0 }))).unwrap();

    // 프로세스 크래시 → Engine 에러, 워커 교체 후 정상 처리
    let err = pool.price(&req("crash", json!({}))).unwrap_err();
    assert!(matches!(err, AppError::Engine(ref m) if m.contains("exited")), "{err}");
    pool.price(&req("sleep", json!({ "seconds": 0 }))).unwrap();
}
