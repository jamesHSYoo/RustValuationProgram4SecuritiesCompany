//! C++ 엔진에 `.so` 확장자 라이브러리를 쓰는 경우의 테스트.
//!
//! - 현재 OS 용으로 빌드된 라이브러리라면 확장자가 `.so` 여도 cpp 엔진(워커 프로세스)에서 로드·계산된다.
//! - 다른 OS 용(예: macOS 에서 Linux ELF `.so`) 파일은 로드 실패하고, 오류 메시지에 원인이 표시된다.
//!
//! 필요 파일: `cargo build --workspace` 로 만든 pricing_worker 와 crash_dll.

use std::path::{Path, PathBuf};
use std::time::Duration;

use pricing_server::engine::{
    PriceRequest, PricingEngine,
    cpp_dll::{JsonDllEngine, LibFormat},
    pool::{WorkerLaunch, WorkerPool, WorkerSpec},
};
use serde_json::json;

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

/// 테스트 전용 폴더에 파일을 만든다 (테스트끼리 겹치지 않도록 이름 구분)
fn scratch(name: &str) -> PathBuf {
    let dir = target_dir().join("so_loading_test");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn native_library_with_so_extension_runs_in_worker() {
    // 현재 OS 용으로 빌드된 테스트 DLL 을 `.so` 이름으로 복사
    let so = scratch("libpricer.so");
    std::fs::copy(target_file(CRASH_DLL), &so).unwrap();

    let launch = WorkerLaunch {
        exe: target_file(WORKER),
        spec: WorkerSpec::Dll { dll: so },
        envs: vec![],
        startup_timeout: Duration::from_secs(30),
    };
    let pool = WorkerPool::start("cpp", launch, 1, Duration::from_secs(30)).unwrap();
    let res = pool.price(&PriceRequest { product: "ok".into(), params: json!({}) }).unwrap();
    assert!(res.result["pid"].as_u64().is_some(), "{:?}", res.result);
}

#[cfg(not(target_os = "linux"))]
#[test]
fn linux_elf_so_is_rejected_with_reason() {
    // ELF 헤더만 가진 가짜 Linux .so
    let so = scratch("linux_pricer.so");
    std::fs::write(&so, b"\x7fELF\x02\x01\x01\x00not-a-real-library").unwrap();

    let err = JsonDllEngine::load("cpp", &so).err().expect("Linux .so 가 로드되면 안 됨").to_string();
    assert!(err.contains("ELF"), "{err}");
    assert!(err.contains("다시 빌드"), "{err}");
}

#[test]
fn detects_library_format_from_header() {
    assert_eq!(LibFormat::detect(b"\x7fELF\x02\x01"), LibFormat::Elf);
    assert_eq!(LibFormat::detect(b"MZ\x90\x00"), LibFormat::Pe);
    assert_eq!(LibFormat::detect(&[0xCA, 0xFE, 0xBA, 0xBE]), LibFormat::MachO { cpu: None });
    assert_eq!(
        LibFormat::detect(&[0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0x00, 0x00, 0x01]),
        LibFormat::MachO { cpu: Some("arm64") }
    );
    assert_eq!(
        LibFormat::detect(&[0xCF, 0xFA, 0xED, 0xFE, 0x07, 0x00, 0x00, 0x01]),
        LibFormat::MachO { cpu: Some("x86_64") }
    );
    assert_eq!(LibFormat::detect(b"hello"), LibFormat::Unknown);
}
