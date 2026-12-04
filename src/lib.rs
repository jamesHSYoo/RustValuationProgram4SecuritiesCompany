//! 파생상품 가격 계산 REST 서버.
//!
//! 구조
//! - `api`     : HTTP 라우팅/핸들러 (axum)
//! - `engine`  : 계산 엔진 추상화(`PricingEngine`)와 구현체, 워커 프로세스 풀
//! - `config`  : TOML 설정 파일
//! - `error`   : 공통 에러 → HTTP 응답 변환

pub mod api;
pub mod config;
pub mod engine;
pub mod error;

use std::sync::Arc;
use std::time::Duration;

use engine::EngineRegistry;

/// 핸들러에서 공유하는 애플리케이션 상태.
#[derive(Clone)]
pub struct AppState {
    pub engines: Arc<EngineRegistry>,
    /// 엔진 슬롯이 모두 찼을 때 대기 한도
    pub queue_timeout: Duration,
}

impl AppState {
    pub fn new(engines: EngineRegistry, config: &config::Config) -> Self {
        Self { engines: Arc::new(engines), queue_timeout: Duration::from_millis(config.pool.queue_timeout_ms) }
    }
}
