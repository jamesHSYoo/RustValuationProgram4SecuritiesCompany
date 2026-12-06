# RustValuationProgram4SecuritiesCompany

장내·장외 파생상품 가격 계산 요청을 REST API로 받아, C++ DLL 또는 Python 계산 모듈을 호출해 결과를 돌려주는 Rust 서버.

- 웹 프레임워크: **Axum** (Tokio)
- 계산 엔진: 내장 Black-Scholes(검증용) / **C++ DLL** (JSON C ABI) / **Python 모듈** (pyo3 플러그인)
- 병렬 처리: 엔진별 동시 실행 한도 + **워커 프로세스 풀** (Python GIL 우회, 모듈 크래시 격리)

---

## ★ OS별 차이: Python을 불러오는 부분

Windows와 macOS에서 **설정 파일 1곳만 OS별로 다르게 적으면** 됩니다. 나머지 차이는 코드가 실행 중인 OS를 보고 자동으로 처리합니다.

### 1. 사람이 직접 관리하는 곳 (OS별 값 입력)

| 위치 | 내용 |
|---|---|
| [`config/app.toml`](config/app.toml#L43) `[engines.python.home]` | **OS별 conda 가상환경 폴더.** 서버는 실행 중인 OS의 키(`windows` / `macos` / `linux`)만 읽습니다. |

```toml
[engines.python.home]
windows = 'C:\Users\ykh40\anaconda3\envs\RiskQuant'                 # Windows: Anaconda 의 RiskQuant 환경
macos   = '/opt/homebrew/Caskroom/miniforge/base/envs/quant'         # macOS: miniforge 의 quant 환경
```

OS마다 conda 배포판과 환경 이름이 다릅니다 (Windows: Anaconda `RiskQuant`, macOS: miniforge `quant`). 둘 다 Python 3.14입니다.

폴더 확인 방법 (두 OS 공통): `conda env list` 를 실행해 해당 환경 줄에 나오는 경로를 적습니다. 다른 컴퓨터에서 실행할 때는 이 값을 그 컴퓨터의 경로로 바꿔야 합니다.

> 현재 OS 키가 없으면 서버 시작 시 `engines.python.home 에 현재 OS('macos') 항목이 없습니다` 오류가 납니다.

### 2. 코드가 OS에 따라 자동 처리하는 곳

| 항목 | Windows | macOS | 코드 위치 |
|---|---|---|---|
| 설정에서 home 선택 | `home.windows` | `home.macos` | [`src/config.rs:133`](src/config.rs#L133) `deserialize_home` |
| Python 설치 확인 파일 | `python.exe`, `python3.dll` | `bin/python3`, `bin/python` | [`src/engine/python.rs:40`](src/engine/python.rs#L40) `check_home` |
| 플러그인 파일 이름 | `py_engine.dll` | `libpy_engine.dylib` | [`src/engine/python.rs:22`](src/engine/python.rs#L22) `PLUGIN_FILE` |
| PATH 앞에 추가하는 폴더 | `home`, `home\Library\mingw-w64\bin`, `home\Library\usr\bin`, `home\Library\bin`, `home\Scripts`, `home\bin` | `home/bin` | [`src/engine/python.rs:61`](src/engine/python.rs#L61) |
| Python 공유 라이브러리 탐색 | `PATH` 로 `python3.dll` 탐색 | `DYLD_LIBRARY_PATH=home/lib` | [`src/engine/python.rs:76`](src/engine/python.rs#L76) |
| `PYTHONHOME` | `home` | `home` | [`src/engine/python.rs:56`](src/engine/python.rs#L56) `worker_env` |
| 워커 실행 파일 이름 | `pricing_worker.exe` | `pricing_worker` | [`src/engine/mod.rs:144`](src/engine/mod.rs#L144) `WORKER_FILE` |
| 모듈 경로 `\\?\` 접두어 제거 | 필요 (Windows `canonicalize` 결과) | 영향 없음 | [`src/engine/pool.rs:46`](src/engine/pool.rs#L46) |

위 환경변수(`PYTHONHOME`, `PATH`, `DYLD_LIBRARY_PATH`)는 **워커 프로세스에만** 전달됩니다. 서버 프로세스 자신의 환경은 바꾸지 않습니다.

### 3. 빌드할 때의 차이 (pyo3)

| | Windows | macOS |
|---|---|---|
| 플러그인이 링크하는 Python | `python3.dll` (안정 ABI) → Python 3.12 이상이면 어느 버전으로든 실행 가능 | 빌드할 때 찾은 `libpython3.X.dylib` → **빌드에 쓴 Python과 같은 버전**으로 실행해야 함 |
| 빌드할 때 Python 필요 여부 | 없어도 빌드됨 (import lib 자체 생성) | **필요** (conda 환경 활성화 또는 `PYO3_PYTHON`) |

관련 설정: [`crates/py_engine/Cargo.toml`](crates/py_engine/Cargo.toml)

---

## 빌드와 실행

`cargo build --workspace` 로 서버, 워커, Python 플러그인을 함께 빌드합니다. `cargo test` 는 플러그인을 빌드하지 않으므로 **테스트 전에 반드시 먼저 빌드**하세요.

### Windows (PowerShell)

```powershell
conda activate RiskQuant   # 권장. 하지 않아도 Windows 는 빌드 가능
cargo build --workspace
cargo test --workspace
cargo run
```

`conda activate` 를 할 수 없는 셸에서는 빌드 전에 Python 위치를 직접 알려줄 수 있습니다:

```powershell
$env:PYO3_PYTHON = "C:\Users\ykh40\anaconda3\envs\RiskQuant\python.exe"
```

### macOS (zsh)

```bash
conda activate quant   # 필수: pyo3 가 이 Python 의 libpython 에 링크
cargo build --workspace
cargo test --workspace
cargo run
```

`conda activate` 를 하지 않은 셸에서는 빌드·테스트 전에 Python 위치를 직접 지정합니다:

```bash
export PYO3_PYTHON=/opt/homebrew/Caskroom/miniforge/base/envs/quant/bin/python
```

> Mac에서 conda 환경을 바꾸거나 Python 버전을 바꿨다면 플러그인을 다시 빌드해야 합니다: `cargo clean -p py_engine && cargo build --workspace`

### 호출 예시

```bash
curl -X POST http://127.0.0.1:8080/v1/engines/python/price \
  -H "content-type: application/json" \
  -d '{"product":"european_option","params":{"option_type":"call","spot":100,"strike":100,"maturity":1,"rate":0.05,"volatility":0.2}}'
```

---

## 설정 파일 (`config/app.toml`)

- 기본 위치는 `config/app.toml` 입니다. 다른 파일을 쓰려면 환경변수 `APP_CONFIG=<경로>` 를 지정합니다.
- 상대 경로는 **설정 파일이 있는 폴더 기준**으로 해석합니다. 그래서 `module = "../pricers/sample_pricer.py"` 는 두 OS에서 그대로 씁니다.
- 환경변수 `HOST`, `PORT` 가 있으면 파일 값보다 우선합니다.

| 섹션 | 키 | 설명 |
|---|---|---|
| `[server]` | `host`, `port` | 바인딩 주소 |
| `[pool]` | `queue_timeout_ms` | 엔진이 모두 바쁠 때 대기 한도 → 초과 시 **503** |
| | `request_timeout_ms` | 워커 1건 계산 한도 → 초과 시 **504**, 해당 워커 재시작 |
| | `startup_timeout_ms` | 워커 기동(모듈 import) 한도 |
| | `worker_exe` | 워커 실행 파일 (생략 시 서버 실행 파일 옆) |
| `[engines.python]` | `module` | `def price(request: dict) -> dict` 를 정의한 `.py` |
| | `workers` | 워커 프로세스 수 = Python 동시 계산 수 (생략 시 CPU 코어 수) |
| | `plugin` | 플러그인 경로 (생략 시 서버 실행 파일 옆) |
| `[engines.python.home]` | `windows` / `macos` / `linux` | **OS별 Python 폴더** |
| | `recycle_after_requests` | 워커 1개가 N건 처리하면 새 프로세스로 교체 (0 = 안 함) |
| `[engines.cpp]` | `module_dir` | 상품별 C++ 라이브러리 폴더 (`{module_dir}/{상품명}/{상품명}.so`, 아래 참고). `dll` 과 둘 중 하나만 |
| | `dll` | C++ 라이브러리 1개 경로(`.dll` / `.so` / `.dylib`) — 모든 상품을 이 라이브러리로 계산 |
| | `in_process`, `workers` | 서버 프로세스 안 실행 여부(기본 `false`, 권장), 병렬 수(워커 프로세스 수) |

### C++ 상품 라이브러리: `CppModule/{상품명}/{상품명}.so`

기본 설정(`module_dir = "../CppModule"`)은 프로젝트의 `CppModule/` 폴더를 읽습니다.

```
CppModule/
  EuropeanOption/
    EuropeanOption.so      ← 폴더 이름과 같은 이름의 라이브러리
```

| 항목 | 동작 |
|---|---|
| 로드 시점 | 서버 시작 시 1번. `.so` 를 추가·교체하면 서버 재시작 필요 |
| 상품 선택 | 요청 `product` 를 대소문자·`_`·`-` 무시하고 폴더 이름과 비교 (`european_option` = `EuropeanOption`) |
| 라이브러리에 넘기는 `product` | 폴더 이름의 snake_case (`EuropeanOption` → `european_option`) |
| 없는 상품 요청 | **404**, 메시지에 사용 가능한 상품 목록 |
| `.so` 가 없는 폴더 | 경고 로그 후 건너뜀. 하나도 없으면 `cpp` 엔진 자체를 등록하지 않음 |
| 워커 | 워커마다 모든 상품 `.so` 를 로드 → 워커 수는 상품 수와 무관하게 `workers` 개 |
| Windows | `{상품명}.dll` 우선, 없으면 `{상품명}.so` |

```bash
curl -X POST http://127.0.0.1:8080/v1/engines/cpp/price \
  -H "content-type: application/json" \
  -d '{"product":"european_option","params":{"option_type":"call","spot":100,"strike":100,"maturity":1,"rate":0.05,"volatility":0.2}}'
```

`.so` 파일은 git 에 올리지 않습니다 (`.gitignore`). C++ 소스 폴더(`ClaudeProject/CppModule`)에서 `make install` 하면 이 위치로 복사됩니다. 코드: [`src/engine/cpp_module.rs`](src/engine/cpp_module.rs)

### C++ 라이브러리: `.so` 사용 (macOS)

`[engines.cpp] dll` 에는 확장자와 상관없이 경로를 적으면 됩니다. macOS 에서 `.so` 파일도 그대로 쓸 수 있습니다 (`module_dir` 방식도 같음).

```toml
[engines.cpp]
dll = '/path/to/libpricer.so'
```

단 확장자가 아니라 **파일 안의 형식**이 현재 OS·CPU 와 맞아야 합니다.

| 파일 | macOS (Apple Silicon) 에서 |
|---|---|
| macOS 용(Mach-O, arm64)으로 빌드한 `.so` / `.dylib` | 로드됨 |
| macOS 용이지만 x86_64(Intel)로 빌드 | 로드 안 됨 → arm64 로 다시 빌드 |
| Linux 용(ELF) `.so` | 로드 안 됨 → macOS 용으로 다시 빌드 |
| Windows `.dll` | 로드 안 됨 |

로드에 실패하면 서버 시작 오류 메시지에 원인(파일 형식이나 CPU 불일치)이 함께 표시됩니다 ([`src/engine/cpp_dll.rs`](src/engine/cpp_dll.rs) `diagnose_library`). 파일 형식은 `file <경로>` 로도 확인할 수 있습니다.

## 외부 모듈 크래시 대응

C++ DLL 안에서 잘못된 메모리 참조(access violation / SIGSEGV), 힙 손상, `abort()` 가 나면 **그 DLL 을 불러온 프로세스 전체가 종료**됩니다. 같은 프로세스 안에서는 Rust 쪽에서 막을 수 없으므로, 외부 모듈은 기본적으로 **워커 프로세스**(`pricing_worker`)에서만 실행합니다.

| 상황 | 서버 동작 |
|---|---|
| DLL 이 워커 안에서 크래시 | 해당 요청만 **502 `ENGINE_ERROR`**, 메시지에 원인 표시 (예: `access violation: 잘못된 메모리 참조, 0xC0000005`). 서버는 계속 동작 |
| 크래시 후 다음 요청 | 죽은 워커 자리에 새 워커를 띄워 처리 (첫 요청은 모듈 로드 시간만큼 느릴 수 있음) |
| 크래시를 일으킨 요청 | 재시도하지 않음 (같은 입력이면 다시 죽을 가능성이 높음). 서버 로그 `worker discarded` 에 상품명 기록 |
| DLL 이 멈춤(무한 루프, 교착) | `request_timeout_ms` 후 **504**, 워커 강제 종료 후 교체 |
| 크래시 없이 누수·손상이 누적 | `recycle_after_requests` 로 워커를 주기적으로 교체 |
| Windows 오류 대화상자 | 워커가 `SetErrorMode` 로 끔 → 대화상자 대기 없이 즉시 감지 |

`[engines.cpp] in_process = true` 로 바꾸면 위 보호가 **없어지며**, DLL 크래시 시 서버도 함께 종료됩니다. 서버 시작 로그에 경고가 출력됩니다.

크래시 원인 표시: Windows 는 종료 코드(`0xC0000005` 메모리 참조, `0xC0000374` 힙 손상, `0xC00000FD` 스택 오버플로, `0xC0000409` fail-fast/abort), macOS/Linux 는 시그널(`SIGSEGV`, `SIGBUS`, `SIGABRT`, `SIGFPE`)로 판별합니다.

검증: [`tests/cpp_crash.rs`](tests/cpp_crash.rs) 가 테스트용 DLL([`crates/crash_dll`](crates/crash_dll/src/lib.rs))로 실제 메모리 접근 위반과 abort 를 일으키고, 서버가 502 를 돌려준 뒤 새 워커로 정상 처리하는지 확인합니다.

## API

| 메서드 | 경로 | 설명 |
|---|---|---|
| GET | `/health` | 상태 확인 |
| GET | `/v1/engines` | 엔진 목록, 엔진별 `max_concurrency` 와 현재 사용 중(`busy`) 수 |
| POST | `/v1/engines/{engine}/price` | 계산. 본문 `{"product": "...", "params": {...}}` |

| 오류 코드 | HTTP | 의미 |
|---|---|---|
| `BAD_REQUEST` | 400 | 파라미터 오류 |
| `NOT_FOUND` | 404 | 없는 엔진 또는 상품 |
| `ENGINE_ERROR` | 502 | 계산 모듈 예외, 워커 크래시 |
| `BUSY` | 503 | 대기 한도 초과 |
| `TIMEOUT` | 504 | 계산 시간 한도 초과 |

## Python 계산 모듈 규약

```python
def price(request: dict) -> dict:
    # request = {"product": "european_option", "params": {...}}
    return {"price": 10.45, "greeks": {...}}   # JSON 으로 변환할 수 있는 dict
```

- 모듈 파일이 있는 폴더가 `sys.path` 에 추가되므로, 같은 폴더의 다른 모듈을 import 할 수 있습니다.
- `print()` 출력은 서버 로그(stderr)로 갑니다.
- 예외가 나면 502 응답이 되고, 메시지에 예외 종류와 발생한 파일·줄 번호가 들어갑니다.

## 폴더 구조

```
config/app.toml              설정 (OS별 Python 경로 포함)
CppModule/{상품명}/{상품명}.so  C++ 상품 라이브러리 (git 제외, make install 로 복사)
src/main.rs                  서버 진입점
src/api.rs                   REST 라우팅, 엔진별 동시 실행 한도(세마포어)
src/config.rs                설정 파일 로딩, OS별 home 선택
src/engine/mod.rs            엔진 인터페이스, 엔진 등록
src/engine/reference.rs      내장 Black-Scholes (검증용)
src/engine/cpp_dll.rs        JSON C ABI DLL 어댑터 (C++ DLL, Python 플러그인 공용)
src/engine/cpp_module.rs     CppModule 폴더 탐색, 상품명으로 라이브러리 선택
src/engine/python.rs         ★ Python 실행 환경 (OS별 처리)
src/engine/pool.rs           워커 프로세스 풀
src/bin/pricing_worker.rs    워커 프로세스
crates/py_engine/            pyo3 Python 플러그인 (dll/dylib)
crates/crash_dll/            테스트 전용: 일부러 크래시하는 DLL
pricers/sample_pricer.py     샘플 Python 계산 모듈
tests/                       API, 워커 풀, DLL 크래시, .so 로드, CppModule 상품 선택 통합 테스트
```

## 검증 상태

| 환경 | 상태 |
|---|---|
| Windows 11 + Anaconda Python 3.14 (RiskQuant) | 빌드, 테스트 18개 통과 (DLL 크래시 격리 포함), 서버 실행과 병렬 부하 테스트 확인 |
| macOS (Apple Silicon, arm64) + miniforge Python 3.14 (quant) | 빌드(debug), 테스트 31개 통과 (DLL 크래시 격리, `.so` 로드, CppModule 상품 선택 포함), 서버 실행 확인: `reference`·`python` 엔진 모두 콜옵션 가격 10.4506 일치, 동시 요청 8건 모두 200. `cpp` 엔진(`CppModule/EuropeanOption/EuropeanOption.so`)도 같은 가격·그릭스 확인 (동시 부하는 미확인) |

아직 확인하지 않은 것: release 빌드로 실행 (두 OS 공통), Windows 에서 `CppModule` 방식 (`{상품명}.dll`) 로드

다른 Mac에서 처음 실행할 때 확인할 것:
1. `config/app.toml` 의 `home.macos` 를 그 Mac의 conda 환경 경로로 수정했는지
2. 그 환경을 `conda activate` 한 상태(또는 `PYO3_PYTHON` 지정)에서 `cargo build --workspace` 를 실행했는지
3. conda Python과 Rust 툴체인의 CPU 아키텍처가 같은지 (Apple Silicon이면 둘 다 `arm64`): `python -c "import platform; print(platform.machine())"` 와 `rustc -vV` 의 `host` 를 비교
4. 워커가 `libpython3.X.dylib` 를 찾지 못하면 `home/lib` 에 그 파일이 있는지 확인
