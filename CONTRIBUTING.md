> **发布兼容约束：Nola 2.0.0（v2 精简 8-crate 架构）是受支持基线，SQLite `user_version = 2`，单一二进制 `nola` 与统一 FFI 库 `nola-app`；不保留 v1 开发格式兼容或静默转换。从 2.0.0 起维护已发布接口与数据兼容，破坏性变更须有版本协商与升级说明；数据库迁移须可验证、可回滚并保护原始数据。未知或旧版 v1 格式明确拒绝，不得自动删除、重建或静默改写用户数据。外部服务标准协议沿用其自身版本。**

# Contributing to Nola

Thanks for your interest in contributing.

## Development setup

1. Fork and clone the repository.
2. Build the Web frontend and unified `nola` binary from the repository root:

```bash
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build
cargo build --locked -p nola-app --bin nola
./target/debug/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

3. Run checks before opening a PR:

```bash
cargo check --locked --workspace --all-targets
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
npm --prefix apps/web/frontend run build
python3 scripts/check_docs.py
python3 scripts/check_source_layout.py
```

## Pull request guidelines

1. Keep changes focused and atomic.
2. Add or update documentation for user-facing behavior changes.
3. Verify behavior changes with real-environment E2E suites (`./scripts/run_real_e2e_suite.sh`, `real_runtime_e2e`, `real_browser_e2e.mjs`) — do not add isolated unit tests or mock-only regression tests.
4. Use clear commit messages (recommended: Conventional Commits).
5. Ensure CI is green before requesting review.

## Coding expectations

- Follow existing code style and naming conventions.
- Prefer explicit error handling over silent fallbacks.
- Avoid unrelated refactors in the same PR.

## Reporting bugs and proposing features

- Use GitHub Issues and the provided templates.
- Include reproducible steps, expected behavior, and actual behavior.
