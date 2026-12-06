//! `[engines.cpp] module_dir` — `CppModule/{상품명}/{상품명}.so` 를 상품별로 골라 호출하는지 확인.
//!
//! 필요 파일: `cargo build --workspace` 로 만든 pricing_worker 와 crash_dll.
//! `european_option_so_matches_reference` 는 프로젝트의 `CppModule/EuropeanOption/EuropeanOption.so` 를 쓴다
//! (C++ 쪽에서 `make install` 로 복사). 파일이 없으면 그 테스트만 건너뛰고 이유를 출력한다.

use std::path::{Path, PathBuf};

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use pricing_server::{
    AppState, api,
    config::{Config, CppConfig},
    engine::{EngineRegistry, cpp_module::LIB_EXTENSIONS},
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

fn target_dir() -> PathBuf {
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(profile)
}

fn target_file(name: &str) -> PathBuf {
    let path = target_dir().join(name);
    assert!(path.exists(), "{} 없음 — 먼저 `cargo build --workspace` 실행", path.display());
    path
}

fn app(module_dir: &Path, in_process: bool) -> axum::Router {
    let mut config = Config::default();
    config.pool.worker_exe = Some(target_file(WORKER));
    config.engines.cpp =
        Some(CppConfig { module_dir: Some(module_dir.into()), dll: None, in_process, workers: Some(2) });
    api::router(AppState::new(EngineRegistry::from_config(&config).unwrap(), &config))
}

async fn price(app: &axum::Router, engine: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::post(format!("/v1/engines/{engine}/price"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// 테스트용 CppModule 폴더: 테스트 DLL 을 `{이름}/{이름}.so` 로 복사
fn fake_module_dir(test: &str, names: &[&str]) -> PathBuf {
    let root = target_dir().join("cpp_module_test").join(test);
    let _ = std::fs::remove_dir_all(&root);
    for name in names {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(target_file(CRASH_DLL), dir.join(format!("{name}.{}", LIB_EXTENSIONS[0]))).unwrap();
    }
    std::fs::create_dir_all(root.join("NotBuiltYet")).unwrap(); // 라이브러리 없는 폴더 → 건너뜀
    root
}

#[tokio::test]
async fn routes_by_product_name_in_worker() {
    let app = app(&fake_module_dir("worker", &["EuropeanOption", "BarrierOption"]), false);

    for product in ["european_option", "EuropeanOption", "barrier_option"] {
        let (status, body) = price(&app, "cpp", json!({ "product": product, "params": {} })).await;
        assert_eq!(status, StatusCode::OK, "{product}: {body}");
        assert!(body["result"]["pid"].as_u64().is_some(), "{body}");
        assert_eq!(body["product"], product);
    }

    let (status, body) = price(&app, "cpp", json!({ "product": "not_built_yet", "params": {} })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let msg = body["error"]["message"].as_str().unwrap();
    assert!(msg.contains("barrier_option") && msg.contains("european_option"), "{msg}");
}

#[tokio::test]
async fn routes_by_product_name_in_process() {
    let app = app(&fake_module_dir("in_process", &["EuropeanOption"]), true);
    let (status, body) = price(&app, "cpp", json!({ "product": "european_option", "params": {} })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["pid"].as_u64(), Some(std::process::id() as u64), "서버 프로세스 안에서 실행돼야 함");
}

#[test]
fn empty_module_dir_registers_no_cpp_engine() {
    let root = target_dir().join("cpp_module_test").join("empty");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("NotBuiltYet")).unwrap();
    let mut config = Config::default();
    config.engines.cpp = Some(CppConfig { module_dir: Some(root), dll: None, in_process: false, workers: Some(1) });
    let reg = EngineRegistry::from_config(&config).unwrap();
    assert!(reg.get("cpp").is_none());
}

#[test]
fn module_dir_and_dll_together_is_error() {
    let mut config = Config::default();
    config.engines.cpp = Some(CppConfig {
        module_dir: Some("CppModule".into()),
        dll: Some("x.so".into()),
        in_process: false,
        workers: Some(1),
    });
    let err = EngineRegistry::from_config(&config).err().expect("둘 다 지정하면 오류").to_string();
    assert!(err.contains("하나만"), "{err}");
}

#[tokio::test]
async fn european_option_so_matches_reference() {
    let module_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("CppModule");
    let lib = module_dir.join("EuropeanOption").join(format!("EuropeanOption.{}", LIB_EXTENSIONS[0]));
    if !lib.exists() {
        eprintln!("SKIP: {} 없음 (C++ 쪽에서 make install 후 다시 실행)", lib.display());
        return;
    }
    let app = app(&module_dir, false);
    for option_type in ["call", "put"] {
        let body = json!({
            "product": "european_option",
            "params": { "option_type": option_type, "spot": 105, "strike": 100, "maturity": 0.5,
                        "rate": 0.03, "dividend": 0.01, "volatility": 0.25 }
        });
        let (s1, cpp) = price(&app, "cpp", body.clone()).await;
        let (s2, reference) = price(&app, "reference", body).await;
        assert_eq!((s1, s2), (StatusCode::OK, StatusCode::OK), "{cpp} {reference}");
        let (a, b) = (&cpp["result"], &reference["result"]);
        let close = |x: &Value, y: &Value| (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-10;
        assert!(close(&a["price"], &b["price"]), "{a} vs {b}");
        for g in ["delta", "gamma", "vega", "theta", "rho"] {
            assert!(close(&a["greeks"][g], &b["greeks"][g]), "{g}: {a} vs {b}");
        }
    }
}
