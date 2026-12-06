# CppModule

서버가 로드하는 C++ 상품 라이브러리 폴더 (`config/app.toml` 의 `[engines.cpp] module_dir`).

```
CppModule/
  EuropeanOption/
    EuropeanOption.so      ← 폴더 이름과 같은 이름
```

- 서버 시작 시 `{상품명}/{상품명}.so` 를 모두 찾아 로드합니다. 추가·교체 후에는 서버를 재시작해야 합니다.
- 요청 `product` 는 대소문자와 `_`/`-` 를 무시하고 폴더 이름과 비교합니다 (`european_option` = `EuropeanOption`).
  라이브러리에는 폴더 이름의 snake_case(`european_option`)가 `product` 로 전달됩니다.
- 라이브러리는 `int price_json(const char*, char*, int)` 를 노출해야 합니다 (`src/engine/cpp_dll.rs`).
- `.so` 파일은 git 에 올리지 않습니다 (`.gitignore`). C++ 소스 폴더(`ClaudeProject/CppModule`)에서 `make install` 로 복사합니다.
