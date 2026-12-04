"""워커 풀 테스트용 모듈: 지연, 무한대기, 크래시, stdout 출력 시나리오."""
import os
import time


def price(request: dict) -> dict:
    product = request["product"]
    params = request.get("params") or {}
    if product == "sleep":
        time.sleep(float(params.get("seconds", 0.5)))
        return {"pid": os.getpid()}
    if product == "hang":
        while True:
            time.sleep(1)
    if product == "crash":
        os._exit(3)
    if product == "noisy":
        print("print() must not break the worker protocol")
        return {"pid": os.getpid()}
    raise KeyError(f"unsupported product: {product}")
