//! TOML 설정 파일 로딩.
//!
//! 설정 파일 위치: 환경변수 `APP_CONFIG` → 없으면 `config/app.toml` (현재 작업 디렉터리 기준).
//! 설정 파일 안의 상대 경로는 **설정 파일이 있는 폴더 기준**으로 해석한다.
//! 환경변수 `HOST`, `PORT` 가 있으면 파일 값보다 우선한다.

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_CONFIG_PATH: &str = "config/app.toml";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub pool: PoolConfig,
    #[serde(default)]
    pub engines: EnginesConfig,
}

/// 병렬 처리/워커 프로세스 공통 설정
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolConfig {
    /// 엔진의 동시 실행 슬롯이 모두 찼을 때 요청이 기다리는 최대 시간 → 초과 시 503
    #[serde(default = "default_queue_timeout_ms")]
    pub queue_timeout_ms: u64,
    /// 워커 프로세스 1건 계산 한도 → 초과 시 504 + 해당 워커 재시작
    #[serde(default = "default_request_timeout_ms")]
    pub request_timeout_ms: u64,
    /// 워커 시작(모듈 로드) 한도
    #[serde(default = "default_startup_timeout_ms")]
    pub startup_timeout_ms: u64,
    /// pricing_worker 실행 파일. 생략 시 서버 실행 파일과 같은 폴더
    pub worker_exe: Option<PathBuf>,
    /// 워커 1개가 이 건수만큼 계산하면 새 프로세스로 교체 (0 = 교체 안 함).
    /// 크래시까지 가지 않는 메모리 누수·힙 손상이 누적되는 모듈 대비용.
    #[serde(default)]
    pub recycle_after_requests: u64,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            queue_timeout_ms: default_queue_timeout_ms(),
            request_timeout_ms: default_request_timeout_ms(),
            startup_timeout_ms: default_startup_timeout_ms(),
            worker_exe: None,
            recycle_after_requests: 0,
        }
    }
}

fn default_queue_timeout_ms() -> u64 {
    10_000
}
fn default_request_timeout_ms() -> u64 {
    60_000
}
fn default_startup_timeout_ms() -> u64 {
    60_000
}

/// CPU 논리 코어 수 (워커/동시 실행 수 기본값)
pub fn default_parallelism() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self { host: default_host(), port: default_port() }
    }
}

fn default_host() -> String {
    "127.0.0.1".into()
}
fn default_port() -> u16 {
    8080
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnginesConfig {
    pub cpp: Option<CppConfig>,
    pub python: Option<PythonConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CppConfig {
    /// 상품별 C++ 라이브러리 폴더. `{module_dir}/{상품명}/{상품명}.so` 를 모두 로드하고
    /// 요청의 `product` 로 골라 호출한다 (`engine/cpp_module.rs`). `dll` 과 둘 중 하나만 지정.
    pub module_dir: Option<PathBuf>,
    /// C++ 계산 라이브러리 1개 경로 (모든 상품을 이 라이브러리 하나로 계산). `module_dir` 과 둘 중 하나만 지정.
    pub dll: Option<PathBuf>,
    /// false(기본, 권장): 워커 프로세스 풀에서 실행. DLL 이 메모리 접근 위반 등으로 죽어도
    ///   해당 워커만 종료되고 서버는 계속 동작한다 (요청은 502, 워커는 자동 교체).
    /// true: 서버 프로세스 안에서 직접 호출 (스레드 안전한 DLL 만). 프로세스 생성/통신 비용은 없지만
    ///   **DLL 크래시 시 서버 전체가 함께 종료**된다.
    #[serde(default)]
    pub in_process: bool,
    /// 병렬 수 (스레드 또는 워커 프로세스). 생략 시 CPU 코어 수
    pub workers: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PythonConfig {
    /// Python 설치/가상환경 폴더 (conda env 폴더). 현재 OS 의 값으로 확정된 경로.
    ///
    /// 설정 파일에는 문자열 하나 또는 OS별 테이블로 적는다:
    /// ```toml
    /// [engines.python.home]
    /// windows = 'C:\Users\me\anaconda3\envs\RiskQuant'
    /// macos   = '/Users/me/anaconda3/envs/RiskQuant'
    /// ```
    /// OS 키는 `std::env::consts::OS` 값 ("windows", "macos", "linux").
    #[serde(deserialize_with = "deserialize_home")]
    pub home: PathBuf,
    /// `price(request: dict) -> dict` 를 정의한 .py 파일
    pub module: PathBuf,
    /// py_engine 플러그인. 생략 시 서버 실행 파일과 같은 폴더의
    /// py_engine.dll(Windows) / libpy_engine.dylib(macOS) / libpy_engine.so(Linux)
    pub plugin: Option<PathBuf>,
    /// 워커 프로세스 수 (= Python 병렬 계산 수). 생략 시 CPU 코어 수
    pub workers: Option<usize>,
}

/// `home` 을 문자열 또는 OS별 테이블에서 현재 OS 값으로 읽는다.
fn deserialize_home<'de, D: serde::Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
    use serde::de::Error;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Home {
        One(PathBuf),
        PerOs(std::collections::BTreeMap<String, PathBuf>),
    }
    match Home::deserialize(d)? {
        Home::One(path) => Ok(path),
        Home::PerOs(map) => map.get(std::env::consts::OS).cloned().ok_or_else(|| {
            D::Error::custom(format!(
                "engines.python.home 에 현재 OS('{}') 항목이 없습니다 (설정된 항목: {:?})",
                std::env::consts::OS,
                map.keys().collect::<Vec<_>>()
            ))
        }),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("read config {path}: {source}")]
    Read { path: PathBuf, source: std::io::Error },
    #[error("parse config {path}: {source}")]
    Parse { path: PathBuf, source: toml::de::Error },
}

impl Config {
    /// `APP_CONFIG` 또는 기본 경로에서 로드. 기본 경로에 파일이 없으면 기본값 사용.
    pub fn load() -> Result<Self, ConfigError> {
        let mut config = match std::env::var_os("APP_CONFIG") {
            Some(path) => Self::from_file(Path::new(&path))?,
            None if Path::new(DEFAULT_CONFIG_PATH).exists() => Self::from_file(Path::new(DEFAULT_CONFIG_PATH))?,
            None => {
                tracing::warn!("{DEFAULT_CONFIG_PATH} not found, using defaults");
                Self::default()
            }
        };
        if let Ok(host) = std::env::var("HOST") {
            config.server.host = host;
        }
        if let Some(port) = std::env::var("PORT").ok().and_then(|p| p.parse().ok()) {
            config.server.port = port;
        }
        Ok(config)
    }

    pub fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read { path: path.into(), source })?;
        let mut config: Self = toml::from_str(&text).map_err(|source| ConfigError::Parse { path: path.into(), source })?;
        let base = path.parent().unwrap_or(Path::new("."));
        config.resolve_relative_paths(base);
        Ok(config)
    }

    fn resolve_relative_paths(&mut self, base: &Path) {
        let fix = |p: &mut PathBuf| {
            if p.is_relative() {
                *p = base.join(&*p);
            }
        };
        if let Some(exe) = &mut self.pool.worker_exe {
            fix(exe);
        }
        if let Some(cpp) = &mut self.engines.cpp {
            if let Some(dll) = &mut cpp.dll {
                fix(dll);
            }
            if let Some(dir) = &mut cpp.module_dir {
                fix(dir);
            }
        }
        if let Some(py) = &mut self.engines.python {
            fix(&mut py.home);
            fix(&mut py.module);
            if let Some(plugin) = &mut py.plugin {
                fix(plugin);
            }
        }
    }

    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.server.host, self.server.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PER_OS: &str = r#"
        [server]
        port = 9000
        [engines.python]
        module = "../pricers/a.py"
        [engines.python.home]
        windows = 'C:\envs\RiskQuant'
        macos = '/Users/me/anaconda3/envs/RiskQuant'
        linux = '/opt/conda/envs/RiskQuant'
    "#;

    #[test]
    fn parse_and_resolve_per_os_home() {
        let mut c: Config = toml::from_str(PER_OS).unwrap();
        c.resolve_relative_paths(Path::new("cfg"));
        assert_eq!(c.server.host, "127.0.0.1");
        assert_eq!(c.server.port, 9000);
        let py = c.engines.python.unwrap();
        let expected = match std::env::consts::OS {
            "windows" => r"C:\envs\RiskQuant",
            "macos" => "/Users/me/anaconda3/envs/RiskQuant",
            _ => "/opt/conda/envs/RiskQuant",
        };
        assert_eq!(py.home, PathBuf::from(expected));
        assert_eq!(py.module, Path::new("cfg").join("../pricers/a.py"));
    }

    #[test]
    fn single_string_home_still_supported() {
        let c: Config = toml::from_str("[engines.python]\nhome = 'envs/RQ'\nmodule = 'a.py'").unwrap();
        assert_eq!(c.engines.python.unwrap().home, PathBuf::from("envs/RQ"));
    }

    #[test]
    fn missing_current_os_home_is_error() {
        let err = toml::from_str::<Config>("[engines.python]\nmodule = 'a.py'\n[engines.python.home]\nplan9 = '/x'")
            .unwrap_err()
            .to_string();
        assert!(err.contains(std::env::consts::OS), "{err}");
    }

    #[test]
    fn cpp_runs_out_of_process_by_default() {
        let c: Config = toml::from_str("[engines.cpp]\ndll = 'pricer.dll'").unwrap();
        assert!(!c.engines.cpp.unwrap().in_process);
        assert_eq!(c.pool.recycle_after_requests, 0);
    }

    #[test]
    fn cpp_module_dir_is_relative_to_config_file() {
        let mut c: Config = toml::from_str("[engines.cpp]\nmodule_dir = '../CppModule'").unwrap();
        c.resolve_relative_paths(Path::new("cfg"));
        let cpp = c.engines.cpp.unwrap();
        assert_eq!(cpp.module_dir, Some(Path::new("cfg").join("../CppModule")));
        assert_eq!(cpp.dll, None);
    }

    #[test]
    fn unknown_key_is_error() {
        assert!(toml::from_str::<Config>("[server]\nprot = 1").is_err());
    }
}
