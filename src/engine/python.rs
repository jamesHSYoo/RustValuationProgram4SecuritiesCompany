//! Python 엔진 설정 → 워커 프로세스 실행 정보.
//!
//! Python 은 서버 프로세스가 아니라 워커 프로세스(pricing_worker) 안에서만 실행된다.
//! 설정 파일의 `home` 을 워커의 PYTHONHOME/PATH 로 전달하므로 서버 자신의 환경변수는 바꾸지 않는다.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::pool::WorkerSpec;
use crate::config::PythonConfig;
use crate::error::AppError;

#[cfg(windows)]
const PLUGIN_FILE: &str = "py_engine.dll";
#[cfg(not(windows))]
const PLUGIN_FILE: &str = "libpy_engine.so";

/// 서버 실행 파일과 같은 폴더의 파일 경로
pub fn beside_exe(file: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default()
        .join(file)
}

/// 워커에 넘길 환경변수: PYTHONHOME + PATH 앞에 Python 폴더들 (conda activate 와 같은 항목)
pub fn worker_env(cfg: &PythonConfig) -> Result<Vec<(String, OsString)>, AppError> {
    let home = &cfg.home;
    if !home.join("python3.dll").exists() && !home.join("python.exe").exists() && !home.join("bin").exists() {
        return Err(AppError::Internal(format!(
            "engines.python.home = {} 에 Python 이 없습니다",
            home.display()
        )));
    }
    let mut dirs: Vec<PathBuf> = vec![home.clone()];
    if cfg!(windows) {
        for sub in [r"Library\mingw-w64\bin", r"Library\usr\bin", r"Library\bin", "Scripts", "bin"] {
            dirs.push(home.join(sub));
        }
    } else {
        dirs.push(home.join("bin"));
    }
    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(dirs.into_iter().chain(std::env::split_paths(&old_path)))
        .map_err(|e| AppError::Internal(format!("PATH: {e}")))?;

    let mut envs = vec![("PYTHONHOME".to_string(), home.clone().into_os_string()), ("PATH".to_string(), path)];
    if cfg!(not(windows)) {
        envs.push(("LD_LIBRARY_PATH".into(), home.join("lib").into_os_string()));
    }
    Ok(envs)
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
