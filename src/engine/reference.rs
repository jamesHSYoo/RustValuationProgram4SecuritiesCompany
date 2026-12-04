//! 내장 참조 엔진: Black-Scholes(-Merton) 유럽형 옵션.
//!
//! 목적: 외부 모듈 없이 API 배선을 검증하고, 외부 엔진 결과와 교차검증하는 기준값 제공.
//! 운영 계산용 엔진이 아님.

use serde::Deserialize;
use serde_json::json;

use super::{PriceRequest, PriceResponse, PricingEngine};
use crate::error::AppError;

pub struct ReferenceEngine;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum OptionType {
    Call,
    Put,
}

#[derive(Debug, Deserialize)]
struct EuropeanParams {
    option_type: OptionType,
    spot: f64,
    strike: f64,
    /// 만기(년)
    maturity: f64,
    /// 연속복리 무위험이자율
    rate: f64,
    /// 연속 배당수익률
    #[serde(default)]
    dividend: f64,
    /// 변동성(연율)
    volatility: f64,
}

impl PricingEngine for ReferenceEngine {
    fn name(&self) -> &str {
        "reference"
    }

    fn price(&self, req: &PriceRequest) -> Result<PriceResponse, AppError> {
        match req.product.as_str() {
            "european_option" => {
                let p: EuropeanParams = serde_json::from_value(req.params.clone())
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
                let result = black_scholes(&p)?;
                Ok(PriceResponse { engine: self.name().into(), product: req.product.clone(), result })
            }
            other => Err(AppError::NotFound(format!("product '{other}' in engine 'reference'"))),
        }
    }
}

fn norm_cdf(x: f64) -> f64 {
    0.5 * libm::erfc(-x / std::f64::consts::SQRT_2)
}

fn norm_pdf(x: f64) -> f64 {
    (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

fn black_scholes(p: &EuropeanParams) -> Result<serde_json::Value, AppError> {
    if !(p.spot > 0.0 && p.strike > 0.0 && p.maturity > 0.0 && p.volatility > 0.0) {
        return Err(AppError::BadRequest("spot, strike, maturity, volatility must be > 0".into()));
    }
    let (s, k, t, r, q, v) = (p.spot, p.strike, p.maturity, p.rate, p.dividend, p.volatility);
    let sqrt_t = t.sqrt();
    let d1 = ((s / k).ln() + (r - q + 0.5 * v * v) * t) / (v * sqrt_t);
    let d2 = d1 - v * sqrt_t;
    let df_r = (-r * t).exp();
    let df_q = (-q * t).exp();

    let gamma = df_q * norm_pdf(d1) / (s * v * sqrt_t);
    let vega = s * df_q * norm_pdf(d1) * sqrt_t;

    let (price, delta, theta, rho) = match p.option_type {
        OptionType::Call => (
            s * df_q * norm_cdf(d1) - k * df_r * norm_cdf(d2),
            df_q * norm_cdf(d1),
            -s * df_q * norm_pdf(d1) * v / (2.0 * sqrt_t) - r * k * df_r * norm_cdf(d2)
                + q * s * df_q * norm_cdf(d1),
            k * t * df_r * norm_cdf(d2),
        ),
        OptionType::Put => (
            k * df_r * norm_cdf(-d2) - s * df_q * norm_cdf(-d1),
            -df_q * norm_cdf(-d1),
            -s * df_q * norm_pdf(d1) * v / (2.0 * sqrt_t) + r * k * df_r * norm_cdf(-d2)
                - q * s * df_q * norm_cdf(-d1),
            -k * t * df_r * norm_cdf(-d2),
        ),
    };

    // theta: 연 단위, vega/rho: 1.0(100%p) 변화당
    Ok(json!({
        "price": price,
        "greeks": { "delta": delta, "gamma": gamma, "vega": vega, "theta": theta, "rho": rho }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(option_type: OptionType) -> EuropeanParams {
        EuropeanParams { option_type, spot: 100.0, strike: 100.0, maturity: 1.0, rate: 0.05, dividend: 0.0, volatility: 0.2 }
    }

    #[test]
    fn atm_call_matches_known_value() {
        // 교과서 기준값: S=K=100, T=1, r=5%, σ=20% → Call ≈ 10.4506
        let v = black_scholes(&params(OptionType::Call)).unwrap();
        assert!((v["price"].as_f64().unwrap() - 10.450_583_572).abs() < 1e-6);
    }

    #[test]
    fn put_call_parity() {
        let c = black_scholes(&params(OptionType::Call)).unwrap()["price"].as_f64().unwrap();
        let p = black_scholes(&params(OptionType::Put)).unwrap()["price"].as_f64().unwrap();
        let parity = 100.0 - 100.0 * (-0.05f64).exp();
        assert!((c - p - parity).abs() < 1e-10);
    }
}
