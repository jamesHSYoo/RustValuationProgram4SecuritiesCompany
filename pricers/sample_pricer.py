"""샘플 Python 계산 모듈 (pyo3 엔진 연동 확인용).

규약: price(request: dict) -> dict
  request = {"product": "...", "params": {...}}
실제 계산 모듈은 이 규약만 맞추면 서버 코드 수정 없이 PY_PRICER_MODULE 로 교체 가능.
"""
import math


def _norm_cdf(x: float) -> float:
    return 0.5 * math.erfc(-x / math.sqrt(2.0))


def _european_option(p: dict) -> dict:
    s, k, t = float(p["spot"]), float(p["strike"]), float(p["maturity"])
    r, q, v = float(p["rate"]), float(p.get("dividend", 0.0)), float(p["volatility"])
    if min(s, k, t, v) <= 0:
        raise ValueError("spot, strike, maturity, volatility must be > 0")

    d1 = (math.log(s / k) + (r - q + 0.5 * v * v) * t) / (v * math.sqrt(t))
    d2 = d1 - v * math.sqrt(t)
    df_r, df_q = math.exp(-r * t), math.exp(-q * t)

    if p["option_type"] == "call":
        price = s * df_q * _norm_cdf(d1) - k * df_r * _norm_cdf(d2)
        delta = df_q * _norm_cdf(d1)
    elif p["option_type"] == "put":
        price = k * df_r * _norm_cdf(-d2) - s * df_q * _norm_cdf(-d1)
        delta = -df_q * _norm_cdf(-d1)
    else:
        raise ValueError(f"unknown option_type: {p['option_type']}")

    return {"price": price, "greeks": {"delta": delta}}


_PRODUCTS = {"european_option": _european_option}


def price(request: dict) -> dict:
    product = request["product"]
    if product not in _PRODUCTS:
        raise KeyError(f"unsupported product: {product}")
    return _PRODUCTS[product](request.get("params") or {})
