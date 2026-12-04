//! Python 엔진 설정 → 워커 프로세스 실행 정보.
//!
//! Python 은 서버 프로세스가 아니라 워커 프로세스(pricing_worker) 안에서만 실행된다.
//! 설정 파일의 `home` 을 워커의 환경변수로 전달하므로 서버 자신의 환경변수는 바꾸지 않는다.
//!
//! ## OS별 차이 (README.md "OS별 차이" 참고)
//! | 항목                  | Windows                     | macOS                         | Linux                    |
//! |-----------------------|-----------------------------|-------------------------------|--------------------------|
//! | 플러그인 파일         | py_engine.dll               | libpy_engine.dylib            | libpy_engine.so          |
//! | Python 라이브러리     | home\python3.dll (abi3)     | home/lib/libpython3.X.dylib   | home/lib/libpython3.X.so |
//! | 라이브러리 탐색 변수  | PATH                        | DYLD_LIBRARY_PATH             | LD_LIBRARY_PATH          |
//! | 실행 파일 폴더(PATH)  | home, home\Library\bin ...  | home/bin                      | home/bin                 |

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::pool::WorkerSpec;
use crate::config::PythonConfig;
use crate::error::AppError;

/// py_engine 플러그인 파일 이름 (cargo 가 OS별로 다르게 만든다)
pub const PLUGIN_FILE: &str = if cfg!(windows) {
    "py_engine.dll"
} else if cfg!(target_os = "macos") {
    "libpy_engine.dylib"
} else {
    "libpy_engine.so"
};

/// 서버 실행 파일과 같은 폴더의 파일 경로
pub fn beside_exe(file: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default()
        .join(file)
}

/// home 이 실제 Python 설치 폴더인지 OS별 대표 파일로 확인
fn check_home(home: &Path) -> Result<(), AppError> {
    let probes: &[&str] =
        if cfg!(windows) { &["python.exe", "python3.dll"] } else { &["bin/python3", "bin/python"] };
    if probes.iter().any(|p| home.join(p).exists()) {
        Ok(())
    } else {
        Err(AppError::Internal(format!(
            "engines.python.home({}) = {} 에 Python 이 없습니다 (확인한 파일: {:?})",
            std::env::consts::OS,
            home.display(),
            probes
        )))
    }
}

/// 워커에 넘길 환경변수: PYTHONHOME + 실행 파일/공유 라이브러리 탐색 경로
pub fn worker_env(cfg: &PythonConfig) -> Result<Vec<(String, OsString)>, AppError> {
    let home = &cfg.home;
    check_home(home)?;

    // PATH 앞에 붙일 폴더 (conda activate 가 추가하는 항목과 동일)
    let bin_dirs: Vec<PathBuf> = if cfg!(windows) {
        ["", r"Library\mingw-w64\bin", r"Library\usr\bin", r"Library\bin", "Scripts", "bin"]
            .iter()
            .map(|sub| home.join(sub))
            .collect()
    } else {
        vec![home.join("bin")]
    };
    let mut envs = vec![
        ("PYTHONHOME".to_string(), home.clone().into_os_string()),
        ("PATH".to_string(), prepend_paths("PATH", bin_dirs)?),
    ];

    // Windows 는 DLL 을 PATH 에서 찾는다. macOS/Linux 는 공유 라이브러리 탐색 변수를 따로 쓴다.
    if cfg!(target_os = "macos") {
        envs.push(("DYLD_LIBRARY_PATH".into(), prepend_paths("DYLD_LIBRARY_PATH", vec![home.join("lib")])?));
    } else if cfg!(unix) {
        envs.push(("LD_LIBRARY_PATH".into(), prepend_paths("LD_LIBRARY_PATH", vec![home.join("lib")])?));
    }
    Ok(envs)
}

/// 기존 환경변수 값 앞에 경로들을 추가
fn prepend_paths(var: &str, dirs: Vec<PathBuf>) -> Result<OsString, AppError> {
    let old = std::env::var_os(var).unwrap_or_default();
    std::env::join_paths(dirs.into_iter().chain(std::env::split_paths(&old)))
        .map_err(|e| AppError::Internal(format!("{var}: {e}")))
}

/// 워커가 로드할 모듈 정보
pub fn worker_spec(cfg: &PythonConfig) -> Result<WorkerSpec, AppError> {
    let plugin = cfg.plugin.clone().unwrap_or_else(|| beside_exe(PLUGIN_FILE));
    if !plugin.exists() {
        return Err(AppError::Internal(format!(
            "python plugin not found: {} (cargo build --workspace 로 빌드)",
            plugin.display()
        )));
    }
    let module = cfg
        .module
        .canonicalize()
        .map_err(|e| AppError::Internal(format!("engines.python.module = {}: {e}", cfg.module.display())))?;
    Ok(WorkerSpec::Python { plugin, module })
}
