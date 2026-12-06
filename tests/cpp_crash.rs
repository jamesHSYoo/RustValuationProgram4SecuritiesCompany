//! C++ DLL 크래시 격리 테스트.
//!
//! 테스트용 DLL(crates/crash_dll)이 실제로 잘못된 메모리 주소에 쓰거나 abort 해서 프로세스를 죽인다.
//! 서버(이 테스트 프로세스)는 살아 있어야 하고, 해당 요청은 502 + 크래시 원인, 이후 요청은 정상이어야 한다.
//!
//! 필요 파일: `cargo build --workspace` 로 만든 pricing_worker 와 crash_dll.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pricing_server::{
    AppState, api,
    config::{Config, CppConfig},
    engine::{EngineRegistry, PriceRequest, PricingEngine, pool::{WorkerLaunch, WorkerPool, WorkerSpec}},
};
use serde_json::{Value, json};
use tower::ServiceExt;

const CRASH_DLL: &str = if cfg!(windows) {
    "crash_dll.dll"
} else if cfg!(target_os = "macos") {
    "libcrash_dll.dylib"
} else {
    "libcrash_dll.so"
};
const WORKER: &str = if cfg!(windows) { "pricing_worker.exe" } else { "pricing_worker" };

fn target_file(name: &str) -> PathBuf {
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(profile).join(name);
    assert!(path.exists(), "{} 없음 — 먼저 `cargo build --workspace` 실행", path.display());
    path
}

/// cpp 엔진(워커 1개)만 붙인 서버
fn app() -> axum::Router {
    let mut config = Config::default();
    config.pool.worker_exe = Some(target_file(WORKER));
    config.pool.request_timeout_ms = 30_000;
    config.engines.cpp =
        Some(CppConfig { module_dir: None, dll: Some(target_file(CRASH_DLL)), in_process: false, workers: Some(1) });
    api::router(AppState::new(EngineRegistry::from_config(&config).unwrap(), &config))
}

async fn price(app: &axum::Router, product: &str) -> (StatusCode, Value) {
    let body = json!({ "product": product, "params": {} }).to_string();
    let req = Request::post("/v1/engines/cpp/price")
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn pid(body: &Value) -> u64 {
    body["result"]["pid"].as_u64().unwrap_or_else(|| panic!("no pid: {body}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn dll_memory_fault_does_not_kill_server() {
    let app = app();
    let (status, body) = price(&app, "ok").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first_pid = pid(&body);
    assert_ne!(first_pid, u64::from(std::process::id()), "DLL 이 서버 프로세스 안에서 실행됨");

    for (product, expected) in [
        ("segfault", if cfg!(windows) { "access violation" } else { "잘못된 메모리 참조" }),
        ("abort", if cfg!(windows) { "fail-fast" } else { "SIGABRT" }),
    ] {
        // 크래시 → 502 + 원인. Windows 오류 대화상자 때문에 타임아웃까지 기다리면 안 됨
        let started = Instant::now();
        let (status, body) = price(&app, product).await;
        let elapsed = started.elapsed();
        println!("{product}: {status} {body} ({elapsed:?})");
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
        assert_eq!(body["error"]["code"], "ENGINE_ERROR");
        let msg = body["error"]["message"].as_str().unwrap();
        assert!(msg.contains(expected), "{product}: {msg}");
        assert!(elapsed < Duration::from_secs(10), "크래시 감지가 느림: {elapsed:?}");

        // 서버는 살아 있고, 새 워커 프로세스가 다음 요청을 처리
        let (status, body) = price(&app, "ok").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_ne!(pid(&body), first_pid, "워커가 교체되지 않음");
    }
}

#[test]
fn worker_is_recycled_after_n_requests() {
    let launch = WorkerLaunch {
        exe: target_file(WORKER),
        spec: WorkerSpec::Dll { dll: target_file(CRASH_DLL) },
        envs: vec![],
        startup_timeout: Duration::from_secs(30),
    };
    let pool = Arc::new(WorkerPool::start("cpp", launch, 1, Duration::from_secs(30)).unwrap().with_recycle(2));
    let req = PriceRequest { product: "ok".into(), params: json!({}) };
    let pids: Vec<u64> = (0..3).map(|_| pool.price(&req).unwrap().result["pid"].as_u64().unwrap()).collect();
    assert_eq!(pids[0], pids[1], "2건까지는 같은 워커");
    assert_ne!(pids[1], pids[2], "2건 처리 후 새 워커로 교체");
}
