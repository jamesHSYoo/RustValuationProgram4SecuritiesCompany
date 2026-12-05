//! 테스트 전용 계산 DLL (tests/cpp_crash.rs 에서 사용).
//!
//! C++ DLL 과 같은 `price_json` C ABI 를 노출하고, 상품명에 따라 실제 C++ DLL 버그와 같은 방식으로
//! 프로세스를 비정상 종료시킨다.
//! - "segfault" : 잘못된 주소에 쓰기 → Windows 0xC0000005 / Unix SIGSEGV(또는 SIGBUS)
//! - "abort"    : abort() → Windows 0xC0000409 / Unix SIGABRT
//! - 그 외      : {"pid": <프로세스 ID>} 반환

use std::ffi::{CStr, c_char, c_int};

/// # Safety
/// `request` 는 NUL 종료 문자열, `out` 은 `out_len` 바이트 이상 쓸 수 있는 버퍼여야 한다.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn price_json(request: *const c_char, out: *mut c_char, out_len: c_int) -> c_int {
    let request = unsafe { CStr::from_ptr(request) }.to_string_lossy();
    let is = |product: &str| request.contains(&format!("\"product\":\"{product}\""));

    if is("segfault") {
        // C++ 의 dangling/잘못된 포인터 쓰기와 같은 상황
        unsafe { std::ptr::write_volatile(0x10 as *mut u64, 1) };
    }
    if is("abort") {
        std::process::abort();
    }

    let body = format!("{{\"pid\":{}}}\0", std::process::id());
    if body.len() > out_len as usize {
        return body.len() as c_int;
    }
    unsafe { std::ptr::copy_nonoverlapping(body.as_ptr(), out.cast(), body.len()) };
    0
}
