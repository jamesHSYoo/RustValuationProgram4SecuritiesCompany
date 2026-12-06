//! 계산 엔진 추상화.
//!
//! 새로운 외부 모듈을 붙일 때는 `PricingEngine`을 구현하고 `EngineRegistry::from_config`에 등록한다.
//!
//! ## 병렬 처리
//! 엔진마다 `max_concurrency()` 만큼의 동시 실행 슬롯(세마포어)을 둔다.
//! - reference      : 서버 프로세스 내 스레드 병렬 (CPU 코어 수)
//! - python         : 워커 프로세스 풀 (프로세스마다 독립 GIL → 실제 병렬)
//! - cpp (in_process=false, 기본) : 워커 프로세스 풀 — DLL 크래시가 서버로 번지지 않음
//! - cpp (in_process=true)        : 서버 프로세스 내 스레드 병렬 — DLL 크래시 시 서버도 종료
//!
//! ## 외부 모듈 크래시 격리
//! C++ DLL 의 잘못된 메모리 참조(access violation / SIGSEGV), 힙 손상, abort 등은 같은 프로세스를
//! 통째로 종료시키며 Rust 쪽에서 잡을 수 없다. 그래서 외부 모듈은 기본적으로 워커 프로세스에서만 실행한다.
//! 워커가 죽으면 그 요청만 502(ENGINE_ERROR, 크래시 원인 포함)로 응답하고 워커는 다음 요청 때 새로 띄운다.
//! 자세한 동작은 `pool.rs` 참고.

pub mod cpp_dll;
pub mod cpp_module;
pub mod pool;
pub mod python;
pub mod reference;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::{config::{Config, default_parallelism}, error::AppError};
use pool::{WorkerLaunch, WorkerPool, WorkerSpec};

/// 공통 요청 포맷. `params`는 상품별 스키마를 엔진이 해석한다.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceRequest {
    /// 상품 식별자 (예: "european_option")
    pub product: String,
    /// 상품별 파라미터
    #[serde(default)]
    pub params: Value,
}

/// 공통 응답 포맷.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceResponse {
    pub engine: String,
    pub product: String,
    /// 계산 결과 (price, greeks 등). 엔진별로 키가 다를 수 있다.
    pub result: Value,
}

/// 모든 계산 엔진이 구현하는 트레이트.
/// 블로킹 호출을 전제로 하며, 호출 측(API)에서 `spawn_blocking`으로 실행한다.
pub trait PricingEngine: Send + Sync {
    fn name(&self) -> &str;
    fn price(&self, req: &PriceRequest) -> Result<PriceResponse, AppError>;
    /// 동시에 실행 가능한 계산 수
    fn max_concurrency(&self) -> usize {
        default_parallelism()
    }
}

/// 엔진 + 동시 실행 슬롯
#[derive(Clone)]
pub struct EngineSlot {
    pub engine: Arc<dyn PricingEngine>,
    pub permits: Arc<Semaphore>,
}

/// 이름 → 엔진 매핑.
#[derive(Default)]
pub struct EngineRegistry {
    engines: BTreeMap<String, EngineSlot>,
}

/// in-process DLL 엔진에 동시 실행 수를 지정하기 위한 래퍼
struct WithConcurrency(Box<dyn PricingEngine>, usize);

impl PricingEngine for WithConcurrency {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn price(&self, req: &PriceRequest) -> Result<PriceResponse, AppError> {
        self.0.price(req)
    }
    fn max_concurrency(&self) -> usize {
        self.1
    }
}

impl EngineRegistry {
    /// 엔진 로드. 워커 프로세스를 띄우므로 블로킹 — async 문맥에서는 spawn_blocking 으로 호출.
    pub fn from_config(config: &Config) -> Result<Self, AppError> {
        let mut reg = Self::default();
        reg.register(Arc::new(reference::ReferenceEngine));

        let pool = &config.pool;
        let worker_exe = pool.worker_exe.clone().unwrap_or_else(|| python::beside_exe(WORKER_FILE));
        let request_timeout = Duration::from_millis(pool.request_timeout_ms);
        let launch = |spec: WorkerSpec, envs| WorkerLaunch {
            exe: worker_exe.clone(),
            spec,
            envs,
            startup_timeout: Duration::from_millis(pool.startup_timeout_ms),
        };
        let start_pool = |name: &str, l: WorkerLaunch, n: usize| -> Result<WorkerPool, AppError> {
            Ok(WorkerPool::start(name, l, n, request_timeout)?.with_recycle(pool.recycle_after_requests))
        };

        if let Some(cpp) = &config.engines.cpp {
            let n = cpp.workers.unwrap_or_else(default_parallelism);
            let spec = match (&cpp.module_dir, &cpp.dll) {
                (Some(dir), None) => {
                    let modules = cpp_module::discover(dir)?;
                    if modules.is_empty() {
                        tracing::warn!(
                            module_dir = %dir.display(),
                            "C++ 상품 라이브러리({{상품명}}/{{상품명}}.so)가 하나도 없어 cpp 엔진을 등록하지 않습니다"
                        );
                        None
                    } else {
                        tracing::info!(module_dir = %dir.display(), products = ?modules.keys().collect::<Vec<_>>(), "C++ 상품 라이브러리 발견");
                        Some(WorkerSpec::CppModules { modules })
                    }
                }
                (None, Some(dll)) => Some(WorkerSpec::Dll { dll: dll.clone() }),
                _ => {
                    return Err(AppError::Internal(
                        "[engines.cpp] 에는 module_dir 또는 dll 중 하나만 지정해야 합니다".into(),
                    ));
                }
            };
            if let Some(spec) = spec {
                if cpp.in_process {
                    tracing::warn!(
                        "engines.cpp.in_process = true: C++ 라이브러리가 서버 프로세스 안에서 실행됩니다. 크래시 시 서버도 종료됩니다"
                    );
                    let (engine, info) = spec.load()?;
                    tracing::info!(engine = "cpp", info, "loaded in process");
                    reg.register(Arc::new(WithConcurrency(engine, n)));
                } else {
                    reg.register(Arc::new(start_pool("cpp", launch(spec, vec![]), n)?));
                }
            }
        }

        if let Some(py) = &config.engines.python {
            let n = py.workers.unwrap_or_else(default_parallelism);
            let l = launch(python::worker_spec(py)?, python::worker_env(py)?);
            reg.register(Arc::new(start_pool("python", l, n)?));
        }
        Ok(reg)
    }

    pub fn register(&mut self, engine: Arc<dyn PricingEngine>) {
        let permits = Arc::new(Semaphore::new(engine.max_concurrency().max(1)));
        self.engines.insert(engine.name().to_string(), EngineSlot { engine, permits });
    }

    pub fn get(&self, name: &str) -> Option<EngineSlot> {
        self.engines.get(name).cloned()
    }

    pub fn names(&self) -> Vec<&str> {
        self.engines.keys().map(String::as_str).collect()
    }

    /// 엔진별 (이름, 최대 동시 실행, 현재 사용 가능 슬롯)
    pub fn status(&self) -> Vec<(String, usize, usize)> {
        self.engines
            .iter()
            .map(|(n, s)| (n.clone(), s.engine.max_concurrency(), s.permits.available_permits()))
            .collect()
    }
}

#[cfg(windows)]
const WORKER_FILE: &str = "pricing_worker.exe";
#[cfg(not(windows))]
const WORKER_FILE: &str = "pricing_worker";
