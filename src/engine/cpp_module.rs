//! 상품별 C++ 라이브러리 묶음 (`CppModule/{상품명}/{상품명}.so`).
//!
//! ## 폴더 규칙
//! ```text
//! CppModule/                      ← [engines.cpp] module_dir
//!   EuropeanOption/
//!     EuropeanOption.so           ← 폴더 이름과 같은 이름의 라이브러리
//!   BarrierOption/
//!     BarrierOption.so
//! ```
//! - 라이브러리 파일 이름: `{폴더명}.so` (Windows 는 `{폴더명}.dll` 도 허용, `.dll` 우선)
//! - 라이브러리가 없는 폴더는 경고만 남기고 건너뛴다 (아직 빌드 안 한 상품).
//! - 각 라이브러리는 `price_json` C ABI 를 노출해야 한다 (`cpp_dll.rs` 참고).
//!
//! ## 상품 이름 매칭
//! 요청의 `product` 를 대소문자, `_`, `-` 를 무시하고 폴더 이름과 비교한다.
//! `"european_option"`, `"EuropeanOption"`, `"european-option"` → `EuropeanOption/`.
//! 라이브러리에는 폴더 이름의 snake_case(`"european_option"`)를 `product` 로 넘긴다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{PriceRequest, PriceResponse, PricingEngine, cpp_dll::JsonDllEngine};
use crate::error::AppError;

/// 찾는 라이브러리 확장자 (앞쪽 우선)
pub const LIB_EXTENSIONS: &[&str] = if cfg!(windows) { &["dll", "so"] } else { &["so"] };

/// `module_dir` 에서 `{이름}/{이름}.so` 를 찾아 폴더 이름 → 라이브러리 경로를 돌려준다.
pub fn discover(module_dir: &Path) -> Result<BTreeMap<String, PathBuf>, AppError> {
    let entries = std::fs::read_dir(module_dir)
        .map_err(|e| AppError::Internal(format!("engines.cpp.module_dir {}: {e}", module_dir.display())))?;

    let mut modules = BTreeMap::new();
    let mut keys: BTreeMap<String, String> = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(|e| AppError::Internal(format!("read {}: {e}", module_dir.display())))?;
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if name.starts_with('.') {
            continue;
        }
        let dir = entry.path();
        let Some(lib) = LIB_EXTENSIONS.iter().map(|ext| dir.join(format!("{name}.{ext}"))).find(|p| p.is_file()) else {
            tracing::warn!(dir = %dir.display(), "C++ 상품 폴더에 {name}.{} 이 없어 건너뜀", LIB_EXTENSIONS[0]);
            continue;
        };
        if let Some(other) = keys.insert(product_key(&name), name.clone()) {
            return Err(AppError::Internal(format!(
                "C++ 상품 폴더 '{other}' 와 '{name}' 이 같은 상품 이름으로 인식됩니다 (대소문자·'_'·'-' 무시). 하나의 이름을 바꾸세요"
            )));
        }
        modules.insert(name, lib);
    }
    Ok(modules)
}

/// 상품 이름 비교용 키: 소문자, `_` `-` 공백 제거
pub fn product_key(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, '_' | '-' | ' ')).flat_map(char::to_lowercase).collect()
}

/// 폴더 이름(PascalCase) → snake_case. `EuropeanOption` → `european_option`, `FXForward` → `fx_forward`
pub fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c == '-' || c == ' ' {
            if !out.ends_with('_') {
                out.push('_');
            }
            continue;
        }
        if c.is_uppercase() && i > 0 && !out.ends_with('_') {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                out.push('_');
            }
        }
        out.extend(c.to_lowercase());
    }
    out
}

struct Module {
    /// 폴더 이름 (EuropeanOption)
    folder: String,
    /// 라이브러리에 넘기는 상품 이름 (european_option)
    product: String,
    engine: JsonDllEngine,
}

/// 상품별 라이브러리를 모두 로드하고 `product` 로 골라 호출하는 엔진.
/// 워커 프로세스 안(기본)이나 서버 프로세스 안(in_process)에서 쓰인다.
pub struct CppModuleSet {
    name: String,
    /// product_key → 모듈
    modules: BTreeMap<String, Module>,
}

impl CppModuleSet {
    pub fn load(name: &str, libs: &BTreeMap<String, PathBuf>) -> Result<Self, AppError> {
        let mut modules = BTreeMap::new();
        for (folder, path) in libs {
            let engine = JsonDllEngine::load(&format!("{name}/{folder}"), path)?;
            let module = Module { folder: folder.clone(), product: snake_case(folder), engine };
            modules.insert(product_key(folder), module);
        }
        Ok(Self { name: name.into(), modules })
    }

    /// (폴더 이름, 라이브러리에 넘기는 상품 이름) 목록
    pub fn products(&self) -> Vec<(&str, &str)> {
        self.modules.values().map(|m| (m.folder.as_str(), m.product.as_str())).collect()
    }
}

impl PricingEngine for CppModuleSet {
    fn name(&self) -> &str {
        &self.name
    }

    fn price(&self, req: &PriceRequest) -> Result<PriceResponse, AppError> {
        let module = self.modules.get(&product_key(&req.product)).ok_or_else(|| {
            let available: Vec<&str> = self.modules.values().map(|m| m.product.as_str()).collect();
            AppError::NotFound(format!(
                "product '{}' in engine '{}' (사용 가능: {})",
                req.product,
                self.name,
                available.join(", ")
            ))
        })?;
        let forwarded = PriceRequest { product: module.product.clone(), params: req.params.clone() };
        let res = module.engine.price(&forwarded)?;
        Ok(PriceResponse { engine: self.name.clone(), product: req.product.clone(), result: res.result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_case_from_folder_names() {
        assert_eq!(snake_case("EuropeanOption"), "european_option");
        assert_eq!(snake_case("FXForward"), "fx_forward");
        assert_eq!(snake_case("ELS3Star"), "els3_star");
        assert_eq!(snake_case("CDS"), "cds");
        assert_eq!(snake_case("european_option"), "european_option");
        assert_eq!(snake_case("Barrier-Option"), "barrier_option");
    }

    #[test]
    fn product_key_ignores_case_and_separators() {
        let k = product_key("EuropeanOption");
        assert_eq!(product_key("european_option"), k);
        assert_eq!(product_key("european-option"), k);
        assert_eq!(product_key("EUROPEAN_OPTION"), k);
        assert_ne!(product_key("european_options"), k);
    }

    #[test]
    fn discover_finds_folder_named_libraries_only() {
        let root = std::env::temp_dir().join(format!("cpp_module_discover_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ext = LIB_EXTENSIONS[0];
        for (dir, file) in [
            ("EuropeanOption", format!("EuropeanOption.{ext}")),
            ("WrongName", format!("libWrongName.{ext}")),
            ("Empty", String::new()),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            if !file.is_empty() {
                std::fs::write(root.join(dir).join(file), b"x").unwrap();
            }
        }
        std::fs::write(root.join(format!("Loose.{ext}")), b"x").unwrap();

        let found = discover(&root).unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["EuropeanOption"]);
        assert_eq!(found["EuropeanOption"], root.join("EuropeanOption").join(format!("EuropeanOption.{ext}")));

        // 같은 상품으로 인식되는 폴더 두 개 → 오류
        std::fs::create_dir_all(root.join("european_option")).unwrap();
        std::fs::write(root.join("european_option").join(format!("european_option.{ext}")), b"x").unwrap();
        assert!(discover(&root).unwrap_err().to_string().contains("같은 상품"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn discover_missing_dir_is_error() {
        assert!(discover(Path::new("/nonexistent/CppModule")).is_err());
    }
}
