//! JSON in/out C ABI DLL 어댑터 (libloading).
//!
//! C++ 계산 DLL 과 Python 플러그인(py_engine.dll)이 같은 규약을 쓴다.
//!
//! 경로의 확장자는 상관없다(.dll / .so / .dylib). 단 파일이 **현재 OS 와 CPU 용으로 빌드**되어 있어야 한다.
//! macOS 에서는 macOS 용(Mach-O)으로 빌드한 `.so` 를 그대로 쓸 수 있고, Linux 용(ELF) `.so` 나
//! Windows DLL 은 로드할 수 없다. 로드 실패 시 `diagnose_library` 가 원인을 오류 메시지에 덧붙인다.
//!
//! ## DLL 인터페이스 (C++ DLL 쪽은 가정 — 실제 스펙 미확인, 받으면 이 파일만 수정)
//! ```c
//! // 입력: UTF-8 JSON {"product": "...", "params": {...}}
//! // 출력: out_buf 에 UTF-8 JSON 결과를 NUL 종료로 기록
//! // 반환: 0 = 성공, 음수 = 실패(out_buf 에 에러 메시지), 양수 = 버퍼 부족(필요한 바이트 수)
//! int price_json(const char* request_json, char* out_buf, int out_len);
//! ```

use std::ffi::{CStr, CString, c_char, c_int};
use std::path::Path;

use libloading::Library;

use super::{PriceRequest, PriceResponse, PricingEngine};
use crate::error::AppError;

type JsonFn = unsafe extern "C" fn(*const c_char, *mut c_char, c_int) -> c_int;

const PRICE_SYMBOL: &[u8] = b"price_json\0";
const INITIAL_BUF: usize = 64 * 1024;
const MAX_BUF: usize = 16 * 1024 * 1024;

pub struct JsonDllEngine {
    name: String,
    price_fn: JsonFn,
    // 함수 포인터가 유효하도록 라이브러리를 엔진 수명 동안 유지 (반드시 마지막 필드)
    lib: Library,
}

impl JsonDllEngine {
    pub fn load(name: &str, path: &Path) -> Result<Self, AppError> {
        // SAFETY: 신뢰된 경로의 DLL만 로드한다는 전제. DLL 초기화 코드가 실행됨.
        let lib = unsafe { Library::new(path) }.map_err(|e| {
            let hint = diagnose_library(path).map(|h| format!(" ({h})")).unwrap_or_default();
            AppError::Internal(format!("load {}: {e}{hint}", path.display()))
        })?;
        let price_fn = Self::symbol(&lib, PRICE_SYMBOL)?;
        tracing::info!(engine = name, path = %path.display(), "DLL loaded");
        Ok(Self { name: name.into(), price_fn, lib })
    }

    fn symbol(lib: &Library, sym: &[u8]) -> Result<JsonFn, AppError> {
        // SAFETY: 위 문서의 시그니처와 DLL 실제 시그니처가 일치해야 함.
        unsafe { lib.get::<JsonFn>(sym).map(|s| *s) }.map_err(|e| {
            AppError::Internal(format!("symbol {}: {e}", String::from_utf8_lossy(sym).trim_end_matches('\0')))
        })
    }

    /// 같은 규약의 초기화 함수(`int init(const char* arg, char* out, int len)`) 호출. 성공 시 출력 문자열 반환.
    pub fn call_init(&self, sym: &[u8], arg: &str) -> Result<String, AppError> {
        let f = Self::symbol(&self.lib, sym)?;
        call_json_fn(f, arg).map_err(|e| AppError::Internal(format!("{} init: {e}", self.name)))
    }
}

/// 공유 라이브러리 파일 형식. 확장자(.dll / .so / .dylib)가 아니라 파일 앞부분(매직 넘버)으로 판별한다.
/// macOS 는 확장자와 무관하게 Mach-O 형식이면 로드한다 → macOS 용으로 빌드한 `.so` 도 그대로 사용 가능.
#[derive(Debug, PartialEq, Eq)]
pub enum LibFormat {
    /// Windows DLL
    Pe,
    /// Linux .so
    Elf,
    /// macOS .dylib / .so. `cpu` 는 단일 아키텍처일 때만 (universal 이면 None)
    MachO { cpu: Option<&'static str> },
    Unknown,
}

impl LibFormat {
    pub fn detect(head: &[u8]) -> Self {
        match head {
            [0x7F, b'E', b'L', b'F', ..] => Self::Elf,
            [b'M', b'Z', ..] => Self::Pe,
            [0xCA, 0xFE, 0xBA, 0xBE | 0xBF, ..] => Self::MachO { cpu: None },
            [0xCF | 0xCE, 0xFA, 0xED, 0xFE, c0, c1, c2, c3, ..] => {
                let cpu = match u32::from_le_bytes([*c0, *c1, *c2, *c3]) {
                    0x0100_000C => "arm64",
                    0x0100_0007 => "x86_64",
                    _ => "기타",
                };
                Self::MachO { cpu: Some(cpu) }
            }
            _ => Self::Unknown,
        }
    }

    fn describe(&self) -> &'static str {
        match self {
            Self::Pe => "Windows DLL(PE)",
            Self::Elf => "Linux 공유 라이브러리(ELF)",
            Self::MachO { .. } => "macOS 공유 라이브러리(Mach-O)",
            Self::Unknown => "알 수 없는 형식",
        }
    }
}

/// 로드 실패 시 원인 추정. 현재 OS/CPU 와 맞지 않는 파일이면 설명을 돌려준다.
pub fn diagnose_library(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = [0u8; 8];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let format = LibFormat::detect(&head[..n]);
    let expected = if cfg!(windows) {
        LibFormat::Pe
    } else if cfg!(target_os = "macos") {
        LibFormat::MachO { cpu: None }
    } else {
        LibFormat::Elf
    };
    if std::mem::discriminant(&format) != std::mem::discriminant(&expected) {
        return Some(format!(
            "파일 형식이 {} 입니다. 이 OS({})에서는 {} 만 로드할 수 있으므로 이 OS 용으로 다시 빌드해야 합니다",
            format.describe(),
            std::env::consts::OS,
            expected.describe()
        ));
    }
    let host = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        a => a,
    };
    match format {
        LibFormat::MachO { cpu: Some(cpu) } if cpu != host => {
            Some(format!("라이브러리 CPU 는 {cpu}, 현재 프로세스는 {host} 입니다. {host} 용으로 다시 빌드해야 합니다"))
        }
        _ => None,
    }
}

/// 버퍼 프로토콜 처리: 양수 반환 시 버퍼를 키워 재시도.
fn call_json_fn(f: JsonFn, input: &str) -> Result<String, String> {
    let input = CString::new(input).map_err(|e| e.to_string())?;
    let mut cap = INITIAL_BUF;
    loop {
        let mut buf = vec![0u8; cap];
        // SAFETY: 입력은 NUL 종료, 출력 버퍼 길이를 정확히 전달.
        let rc = unsafe { f(input.as_ptr(), buf.as_mut_ptr().cast(), cap as c_int) };
        let text = || {
            CStr::from_bytes_until_nul(&buf).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        };
        match rc {
            0 => return Ok(text()),
            n if n > 0 && (n as usize) > cap && (n as usize) <= MAX_BUF => cap = n as usize,
            n if n > 0 => return Err(format!("output buffer request invalid: {n}")),
            n => return Err(format!("returned {n}: {}", text())),
        }
    }
}

impl PricingEngine for JsonDllEngine {
    fn name(&self) -> &str {
        &self.name
    }

    // 주의: C++ DLL 함수가 스레드 안전(reentrant)하지 않다면 Mutex로 감싸야 함 — 미확인.
    fn price(&self, req: &PriceRequest) -> Result<PriceResponse, AppError> {
        let input = serde_json::to_string(req).map_err(|e| AppError::Internal(e.to_string()))?;
        let output = call_json_fn(self.price_fn, &input).map_err(AppError::Engine)?;
        let result = serde_json::from_str(&output)
            .map_err(|e| AppError::Engine(format!("invalid JSON from {}: {e}", self.name)))?;
        Ok(PriceResponse { engine: self.name.clone(), product: req.product.clone(), result })
    }
}
