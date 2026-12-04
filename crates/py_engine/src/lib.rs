//! Python 계산 모듈 플러그인 (cdylib).
//!
//! 서버는 이 DLL을 실행 시점에 로드한다. 이 DLL은 python3.dll 에 링크되어 있으므로,
//! 로드 전에 호출 측이 Python 설치 폴더를 PATH 에, PYTHONHOME 을 환경변수에 넣어야 한다.
//!
//! ## C ABI
//! ```c
//! // 모듈 로드. 성공 0, 실패 음수(out_buf 에 에러 메시지)
//! int py_engine_init(const char* module_path_utf8, char* out_buf, int out_len);
//! // 계산. 성공 0, 실패 음수(out_buf 에 에러 메시지), 양수 = 필요한 버퍼 크기
//! int price_json(const char* request_json, char* out_buf, int out_len);
//! ```
//!
//! ## Python 모듈 규약
//! `def price(request: dict) -> dict` 를 정의. 데이터 교환은 JSON.

use std::ffi::{CStr, CString, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::OnceLock;

use pyo3::prelude::*;
use pyo3::types::PyModule;

struct State {
    func: Py<PyAny>,
    json_loads: Py<PyAny>,
    json_dumps: Py<PyAny>,
}

static STATE: OnceLock<State> = OnceLock::new();

/// 결과를 out_buf 에 NUL 종료로 기록. 버퍼가 부족하면 필요한 크기(양수) 반환.
unsafe fn write_out(out_buf: *mut c_char, out_len: c_int, text: &str, ok_code: c_int) -> c_int {
    let needed = text.len() + 1;
    if out_buf.is_null() || out_len <= 0 || needed > out_len as usize {
        // 에러 메시지는 잘라서라도 기록
        if ok_code < 0 && !out_buf.is_null() && out_len > 0 {
            let n = (out_len as usize - 1).min(text.len());
            unsafe {
                std::ptr::copy_nonoverlapping(text.as_ptr(), out_buf.cast(), n);
                *out_buf.add(n) = 0;
            }
            return ok_code;
        }
        return needed.min(c_int::MAX as usize) as c_int;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), out_buf.cast(), text.len());
        *out_buf.add(text.len()) = 0;
    }
    ok_code
}

/// FFI 경계: 패닉이 C 쪽으로 넘어가지 않도록 차단하고 Result 를 반환 코드로 변환.
unsafe fn ffi_call(out_buf: *mut c_char, out_len: c_int, f: impl FnOnce() -> Result<String, String>) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err("panic in py_engine".into()));
    unsafe {
        match result {
            Ok(text) => write_out(out_buf, out_len, &text, 0),
            Err(msg) => write_out(out_buf, out_len, &msg, -1),
        }
    }
}

unsafe fn arg_str<'a>(p: *const c_char) -> Result<&'a str, String> {
    if p.is_null() {
        return Err("null argument".into());
    }
    unsafe { CStr::from_ptr(p) }.to_str().map_err(|e| format!("argument is not UTF-8: {e}"))
}

fn format_py_err(py: Python<'_>, err: &PyErr) -> String {
    let location = err
        .traceback(py)
        .and_then(|tb| tb.format().ok())
        .and_then(|s| s.lines().rev().find(|l| l.trim_start().starts_with("File")).map(|l| l.trim().to_string()));
    match location {
        Some(loc) => format!("{err} ({loc})"),
        None => err.to_string(),
    }
}

fn load_module(path: &Path) -> Result<State, String> {
    let code = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let dir = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("pricer");
    let to_c = |s: &str| CString::new(s).map_err(|e| e.to_string());
    let (code, file_name, module_name) = (to_c(&code)?, to_c(&path.to_string_lossy())?, to_c(stem)?);

    Python::attach(|py| {
        (|| -> PyResult<State> {
            let sys = py.import("sys")?;
            sys.getattr("path")?.call_method1("insert", (0, dir))?;
            // 워커 stdout 은 서버와의 프로토콜 전용 → 모듈의 print() 는 stderr(로그)로 보낸다
            sys.setattr("stdout", sys.getattr("stderr")?)?;
            let module = PyModule::from_code(py, &code, &file_name, &module_name)?;
            let func = module.getattr("price")?;
            if !func.is_callable() {
                return Err(pyo3::exceptions::PyTypeError::new_err("`price` is not callable"));
            }
            let json = py.import("json")?;
            Ok(State {
                func: func.unbind(),
                json_loads: json.getattr("loads")?.unbind(),
                json_dumps: json.getattr("dumps")?.unbind(),
            })
        })()
        .map_err(|e| format_py_err(py, &e))
    })
}

/// # Safety
/// `module_path` 는 NUL 종료 UTF-8, `out_buf` 는 `out_len` 바이트 이상 쓰기 가능해야 한다.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn py_engine_init(module_path: *const c_char, out_buf: *mut c_char, out_len: c_int) -> c_int {
    unsafe {
        ffi_call(out_buf, out_len, || {
            let path = arg_str(module_path)?;
            if STATE.get().is_some() {
                return Err("py_engine already initialized".into());
            }
            let state = load_module(Path::new(path))?;
            let version = Python::attach(|py| -> Result<String, String> {
                let v = py.import("sys").and_then(|s| s.getattr("version")).and_then(|v| v.extract::<String>());
                v.map_err(|e| format_py_err(py, &e))
            })?;
            STATE.set(state).map_err(|_| "py_engine already initialized".to_string())?;
            Ok(version)
        })
    }
}

/// # Safety
/// `request_json` 는 NUL 종료 UTF-8, `out_buf` 는 `out_len` 바이트 이상 쓰기 가능해야 한다.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn price_json(request_json: *const c_char, out_buf: *mut c_char, out_len: c_int) -> c_int {
    unsafe {
        ffi_call(out_buf, out_len, || {
            let input = arg_str(request_json)?;
            let state = STATE.get().ok_or("py_engine not initialized")?;
            Python::attach(|py| {
                (|| -> PyResult<String> {
                    let arg = state.json_loads.call1(py, (input,))?;
                    let result = state.func.call1(py, (arg,))?;
                    state.json_dumps.call1(py, (result,))?.extract(py)
                })()
                .map_err(|e| format_py_err(py, &e))
            })
        })
    }
}
