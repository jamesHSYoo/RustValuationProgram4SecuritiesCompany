//! 계산 워커 프로세스. 서버(WorkerPool)가 실행하며 직접 실행할 일은 없다.
//!
//! 사용법: pricing_worker '<WorkerSpec JSON>'
//! 프로토콜은 src/engine/pool.rs 참고. 로그는 stderr 로만 출력한다(stdout 은 프로토콜 전용).

use std::io::{BufRead, Write};

use pricing_server::engine::{PriceRequest, PricingEngine, pool::{MARKER, WorkerSpec}};
use pricing_server::error::AppError;
use serde_json::{Value, json};
use tracing_subscriber::EnvFilter;

fn emit(out: &mut impl Write, msg: &Value) {
    // 모듈이 개행 없이 printf 했을 수 있으므로 줄바꿈으로 시작해 마커를 줄 단위로 분리
    let _ = writeln!(out, "\n{MARKER}{msg}");
    let _ = out.flush();
}

/// Windows: DLL 이 access violation 등으로 죽을 때 "프로그램이 작동을 멈췄습니다" 대화상자(WER)가 뜨면
/// 프로세스가 사용자 클릭을 기다리며 남아 있어, 서버는 request_timeout 이 지나서야 알 수 있다.
/// 대화상자 없이 즉시 종료되도록 오류 모드를 바꾼다. (DLL 이 스스로 오류 모드를 바꾸면 적용 안 될 수 있음)
#[cfg(windows)]
fn disable_crash_dialogs() {
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;
    // SAFETY: 프로세스 오류 모드 플래그만 바꾸는 Win32 API
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX) };
}

fn main() {
    #[cfg(windows)]
    disable_crash_dialogs();

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let mut out = std::io::stdout();
    let spec: WorkerSpec = match std::env::args().nth(1).as_deref().map(serde_json::from_str) {
        Some(Ok(spec)) => spec,
        Some(Err(e)) => return emit(&mut out, &json!({ "fatal": format!("invalid spec: {e}") })),
        None => return emit(&mut out, &json!({ "fatal": "usage: pricing_worker '<spec json>'" })),
    };

    let engine = match spec.load() {
        Ok((engine, info)) => {
            emit(&mut out, &json!({ "ready": info }));
            engine
        }
        Err(e) => return emit(&mut out, &json!({ "fatal": e.to_string() })),
    };

    // stdin 이 닫히면(서버 종료) 루프 종료
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let result = serde_json::from_str::<PriceRequest>(&line)
            .map_err(|e| AppError::BadRequest(e.to_string()))
            .and_then(|req| engine.price(&req));
        let msg = match result {
            Ok(res) => json!({ "ok": res.result }),
            Err(e) => json!({ "err": { "kind": e.kind(), "msg": e.message() } }),
        };
        emit(&mut out, &msg);
    }
}
