//! 워커 프로세스 풀.
//!
//! 각 워커(`pricing_worker`)는 계산 모듈(Python 플러그인 또는 C++ DLL)을 독립 프로세스에 로드한다.
//! - Python GIL 을 우회해 실제 병렬 계산
//! - 스레드 안전하지 않은 DLL 도 프로세스별 사본으로 병렬 계산
//! - 모듈 크래시/무한루프가 서버를 죽이지 않음 (해당 워커만 교체)
//!
//! ## 크래시 처리
//! - 워커 프로세스가 비정상 종료(access violation, 힙 손상, abort, SIGSEGV 등)하면 stdout 이 닫히고,
//!   서버는 종료 코드/시그널을 읽어 원인을 `AppError::Engine`(502) 메시지에 담는다.
//! - 죽은 워커는 버리고, 다음 요청 때 새 워커를 띄운다. 크래시를 일으킨 요청은 **재시도하지 않는다**
//!   (같은 입력이면 다시 죽을 가능성이 높으므로). 로그에 상품명을 남겨 원인 입력을 추적할 수 있게 한다.
//! - `recycle_after_requests` 가 설정되면 워커를 일정 건수마다 교체해, 크래시까지 가지 않는
//!   메모리 누수·힙 손상이 누적되는 것을 막는다.
//!
//! ## 프로토콜 (줄 단위 JSON)
//! - 서버 → 워커 stdin : `PriceRequest` JSON 한 줄
//! - 워커 → 서버 stdout: `MARKER` + JSON 한 줄
//!   - 시작 시 `{"ready": "<info>"}` 또는 `{"fatal": "<msg>"}`
//!   - 요청마다 `{"ok": <result>}` 또는 `{"err": {"kind": "...", "msg": "..."}}`
//!   - 마커 없는 줄(모듈의 printf 등)은 로그로만 남긴다.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{PriceRequest, PriceResponse, PricingEngine, cpp_dll::JsonDllEngine, cpp_module::CppModuleSet};
use crate::error::AppError;

/// 워커 stdout 에서 프로토콜 메시지를 식별하는 접두어
pub const MARKER: &str = "\u{1e}@@PW@@";

/// 워커가 어떤 계산 모듈을 로드할지 (워커 실행 인자로 JSON 전달)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkerSpec {
    Python { plugin: PathBuf, module: PathBuf },
    Dll { dll: PathBuf },
    /// 상품별 C++ 라이브러리 묶음: 폴더(상품) 이름 → 라이브러리 경로 (`cpp_module.rs`)
    CppModules { modules: BTreeMap<String, PathBuf> },
}

impl WorkerSpec {
    /// 모듈 로드 후 (엔진, 정보 문자열) 반환. 워커 프로세스 안(기본) 또는 서버 프로세스 안(in_process)에서 호출
    pub fn load(&self) -> Result<(Box<dyn PricingEngine>, String), AppError> {
        match self {
            WorkerSpec::Python { plugin, module } => {
                let engine = JsonDllEngine::load("python", plugin)?;
                let module = module.to_string_lossy().trim_start_matches(r"\\?\").to_string();
                let version = engine.call_init(b"py_engine_init\0", &module)?;
                Ok((Box::new(engine), format!("python {}", version.lines().next().unwrap_or(""))))
            }
            WorkerSpec::Dll { dll } => Ok((Box::new(JsonDllEngine::load("cpp", dll)?), format!("dll {}", dll.display()))),
            WorkerSpec::CppModules { modules } => {
                let set = CppModuleSet::load("cpp", modules)?;
                let products: Vec<String> = set.products().iter().map(|(f, p)| format!("{f}({p})")).collect();
                Ok((Box::new(set), format!("cpp modules: {}", products.join(", "))))
            }
        }
    }
}

/// 워커 실행 방법
#[derive(Debug, Clone)]
pub struct WorkerLaunch {
    pub exe: PathBuf,
    pub spec: WorkerSpec,
    /// 워커에만 적용할 환경변수 (PYTHONHOME, PATH 등)
    pub envs: Vec<(String, OsString)>,
    pub startup_timeout: Duration,
}

struct Worker {
    id: u64,
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
    /// 이 워커가 처리한 요청 수
    served: u64,
}

impl Worker {
    fn spawn(id: u64, engine: &str, launch: &WorkerLaunch) -> Result<Self, AppError> {
        let spec = serde_json::to_string(&launch.spec).map_err(|e| AppError::Internal(e.to_string()))?;
        let mut child = Command::new(&launch.exe)
            .arg(spec)
            .envs(launch.envs.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| AppError::Internal(format!("spawn worker {}: {e}", launch.exe.display())))?;

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();
        let tag = format!("{engine}#{id}");
        std::thread::Builder::new()
            .name(format!("worker-{tag}"))
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    match line.find(MARKER) {
                        Some(pos) => {
                            let prefix = line[..pos].trim();
                            if !prefix.is_empty() {
                                tracing::info!(worker = %tag, "{prefix}");
                            }
                            if tx.send(line[pos + MARKER.len()..].to_string()).is_err() {
                                break;
                            }
                        }
                        None => tracing::info!(worker = %tag, "{line}"),
                    }
                }
                // EOF: 워커 종료 → tx drop → 수신 측 Disconnected
            })
            .map_err(|e| AppError::Internal(e.to_string()))?;

        let mut worker = Self { id, child, stdin, rx, served: 0 };
        let msg = worker.recv(launch.startup_timeout).map_err(|e| {
            AppError::Internal(format!("worker {engine}#{id} startup: {}", e.message()))
        })?;
        match (msg.get("ready"), msg.get("fatal")) {
            (Some(info), _) => {
                tracing::info!(engine, worker = id, info = %info.as_str().unwrap_or(""), "worker ready");
                Ok(worker)
            }
            (_, Some(err)) => Err(AppError::Internal(format!("worker {engine}#{id} init failed: {}", err.as_str().unwrap_or("")))),
            _ => Err(AppError::Internal(format!("worker {engine}#{id}: unexpected message {msg}"))),
        }
    }

    fn recv(&mut self, timeout: Duration) -> Result<Value, AppError> {
        let line = self.rx.recv_timeout(timeout).map_err(|e| match e {
            RecvTimeoutError::Timeout => AppError::Timeout(format!("no response within {} ms", timeout.as_millis())),
            RecvTimeoutError::Disconnected => {
                // stdout EOF 직후에는 종료 코드가 아직 없을 수 있어 잠시 대기
                let status = (0..100).find_map(|_| {
                    let s = self.child.try_wait().ok().flatten();
                    if s.is_none() {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    s
                });
                let cause = status.map_or("exit status unknown".to_string(), describe_exit);
                AppError::Engine(format!("worker process exited ({cause}); 워커는 교체됨"))
            }
        })?;
        serde_json::from_str(&line).map_err(|e| AppError::Internal(format!("worker protocol: {e}: {line}")))
    }

    /// 계산 1건. 바깥 Result 의 Err = 워커 자체 이상(폐기 필요), 안쪽 = 계산 결과/엔진 에러
    fn call(&mut self, req: &PriceRequest, timeout: Duration) -> Result<Result<Value, AppError>, AppError> {
        let line = serde_json::to_string(req).map_err(|e| AppError::Internal(e.to_string()))?;
        writeln!(self.stdin, "{line}")
            .and_then(|_| self.stdin.flush())
            .map_err(|e| AppError::Engine(format!("worker stdin: {e}")))?;
        self.served += 1;
        let mut msg = self.recv(timeout)?;
        if let Some(ok) = msg.get_mut("ok") {
            return Ok(Ok(ok.take()));
        }
        if let Some(err) = msg.get("err") {
            let kind = err["kind"].as_str().unwrap_or("internal");
            let text = err["msg"].as_str().unwrap_or("").to_string();
            return Ok(Err(AppError::from_kind(kind, text)));
        }
        Err(AppError::Internal(format!("worker protocol: unexpected message {msg}")))
    }
}

/// 워커 종료 상태를 사람이 읽을 수 있는 원인으로 변환
pub fn describe_exit(status: ExitStatus) -> String {
    #[cfg(windows)]
    if let Some(code) = status.code() {
        let code = code as u32;
        let cause = match code {
            0xC000_0005 => "access violation: 잘못된 메모리 참조",
            0xC000_0374 => "heap corruption: 힙 손상",
            0xC000_00FD => "stack overflow",
            0xC000_0409 => "fail-fast: 버퍼 오버런 감지 또는 abort",
            0xC000_001D => "illegal instruction",
            0xC000_0094 => "integer divide by zero",
            0xC000_0135 => "DLL not found",
            0x8000_0003 => "breakpoint",
            _ => return format!("exit code 0x{code:08X} ({})", code as i32),
        };
        return format!("{cause}, 0x{code:08X}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            const SIGBUS: i32 = if cfg!(target_os = "linux") { 7 } else { 10 };
            let cause = match sig {
                11 => "SIGSEGV: 잘못된 메모리 참조",
                SIGBUS => "SIGBUS: 잘못된 메모리 참조",
                6 => "SIGABRT: abort (힙 손상 감지 포함)",
                8 => "SIGFPE: 산술 오류",
                4 => "SIGILL: illegal instruction",
                9 => "SIGKILL: 강제 종료 (메모리 부족 가능)",
                _ => return format!("signal {sig}"),
            };
            return format!("{cause}, signal {sig}");
        }
    }
    status.to_string()
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct WorkerPool {
    name: String,
    launch: WorkerLaunch,
    size: usize,
    request_timeout: Duration,
    /// 워커당 최대 처리 건수 (0 = 무제한)
    recycle_after: u64,
    idle: Mutex<Vec<Worker>>,
    next_id: std::sync::atomic::AtomicU64,
}

impl WorkerPool {
    /// 워커 `size`개를 병렬로 미리 띄운다. 하나라도 실패하면 에러.
    pub fn start(name: &str, launch: WorkerLaunch, size: usize, request_timeout: Duration) -> Result<Self, AppError> {
        let size = size.max(1);
        let workers: Vec<Worker> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..size as u64).map(|id| s.spawn({
                let launch = &launch;
                move || Worker::spawn(id, name, launch)
            })).collect();
            handles.into_iter().map(|h| h.join().expect("spawn thread panicked")).collect::<Result<_, _>>()
        })?;
        tracing::info!(engine = name, workers = size, "worker pool started");
        Ok(Self {
            name: name.into(),
            launch,
            size,
            request_timeout,
            recycle_after: 0,
            idle: Mutex::new(workers),
            next_id: (size as u64).into(),
        })
    }

    /// 워커 1개가 `n`건 처리하면 새 프로세스로 교체 (0 = 교체 안 함)
    pub fn with_recycle(mut self, n: u64) -> Self {
        self.recycle_after = n;
        self
    }

    fn checkout(&self) -> Result<Worker, AppError> {
        if let Some(w) = self.idle.lock().unwrap().pop() {
            return Ok(w);
        }
        // 이전에 폐기된 워커 자리 → 새로 띄움. (동시 사용 수는 API 계층 세마포어가 size 로 제한)
        let id = self.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tracing::warn!(engine = %self.name, worker = id, "respawning worker");
        Worker::spawn(id, &self.name, &self.launch)
    }
}

impl PricingEngine for WorkerPool {
    fn name(&self) -> &str {
        &self.name
    }

    fn max_concurrency(&self) -> usize {
        self.size
    }

    fn price(&self, req: &PriceRequest) -> Result<PriceResponse, AppError> {
        let mut worker = self.checkout()?;
        match worker.call(req, self.request_timeout) {
            Ok(outcome) => {
                if self.recycle_after > 0 && worker.served >= self.recycle_after {
                    tracing::info!(engine = %self.name, worker = worker.id, served = worker.served, "recycling worker");
                    drop(worker);
                } else {
                    self.idle.lock().unwrap().push(worker);
                }
                let result = outcome?;
                Ok(PriceResponse { engine: self.name.clone(), product: req.product.clone(), result })
            }
            Err(e) => {
                // 타임아웃/크래시/프로토콜 오류 → 워커 폐기(Drop 에서 kill). 다음 요청 때 새로 띄움.
                tracing::error!(
                    engine = %self.name, worker = worker.id, product = %req.product, error = %e,
                    "worker discarded"
                );
                drop(worker);
                Err(e)
            }
        }
    }
}
