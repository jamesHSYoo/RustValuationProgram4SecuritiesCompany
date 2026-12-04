use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// 요청 값 오류 (400)
    #[error("invalid request: {0}")]
    BadRequest(String),

    /// 등록되지 않은 엔진/상품 (404)
    #[error("not found: {0}")]
    NotFound(String),

    /// 외부 계산 모듈(DLL/Python) 실패 (502)
    #[error("engine failure: {0}")]
    Engine(String),

    /// 모든 워커가 바빠 대기 한도 초과 (503)
    #[error("busy: {0}")]
    Busy(String),

    /// 계산 시간 한도 초과 (504)
    #[error("timeout: {0}")]
    Timeout(String),

    /// 서버 내부 오류 (500)
    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    /// 워커 프로세스 ↔ 서버 간 에러 전달용 식별자
    pub fn kind(&self) -> &'static str {
        match self {
            AppError::BadRequest(_) => "bad_request",
            AppError::NotFound(_) => "not_found",
            AppError::Engine(_) => "engine",
            AppError::Busy(_) => "busy",
            AppError::Timeout(_) => "timeout",
            AppError::Internal(_) => "internal",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            AppError::BadRequest(m)
            | AppError::NotFound(m)
            | AppError::Engine(m)
            | AppError::Busy(m)
            | AppError::Timeout(m)
            | AppError::Internal(m) => m,
        }
    }

    pub fn from_kind(kind: &str, msg: String) -> Self {
        match kind {
            "bad_request" => AppError::BadRequest(msg),
            "not_found" => AppError::NotFound(msg),
            "engine" => AppError::Engine(msg),
            "busy" => AppError::Busy(msg),
            "timeout" => AppError::Timeout(msg),
            _ => AppError::Internal(msg),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            AppError::BadRequest(_) => (StatusCode::BAD_REQUEST, "BAD_REQUEST"),
            AppError::NotFound(_) => (StatusCode::NOT_FOUND, "NOT_FOUND"),
            AppError::Engine(_) => (StatusCode::BAD_GATEWAY, "ENGINE_ERROR"),
            AppError::Busy(_) => (StatusCode::SERVICE_UNAVAILABLE, "BUSY"),
            AppError::Timeout(_) => (StatusCode::GATEWAY_TIMEOUT, "TIMEOUT"),
            AppError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL"),
        };
        if status.is_server_error() {
            tracing::error!(error = %self);
        }
        (status, Json(json!({ "error": { "code": code, "message": self.to_string() } }))).into_response()
    }
}
