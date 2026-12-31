> **发布兼容约束：Nola 2.0.0（v2 精简 8-crate 架构）是受支持基线，SQLite `user_version = 2`，单一二进制 `nola` 与统一 FFI 库 `nola-app`；不保留 v1 开发格式兼容或静默转换。从 2.0.0 起维护已发布接口与数据兼容，破坏性变更须有版本协商与升级说明；数据库迁移须可验证、可回滚并保护原始数据。未知或旧版 v1 格式明确拒绝，不得自动删除、重建或静默改写用户数据。外部服务标准协议沿用其自身版本。**

# Contributing to Nola

## Contribution Policy

> **Open Source, No External Pull Requests**: Because Nola spans a shared Rust core alongside CLI, Web, Windows, macOS, iOS, and Android clients, thoroughly reviewing, cross-platform testing, and maintaining external Pull Requests requires more bandwidth than we can dedicate right now. To keep full focus on product engineering and multi-platform reliability, **Nola is open source, but does not currently accept external code contributions (Pull Requests)**—only commits from the author are merged at this stage.
>
> Bug reports, feature requests, and real-world feedback via GitHub Issues are always welcome, and you are free to fork and customize the project under the [AGPL-3.0-only license](LICENSE).

> **开放源码、暂不接受外部代码提交**：Nola 覆盖 Rust 核心以及 CLI、Web、Windows、macOS、iOS 与 Android 多端实现，对外部 Pull Request 进行代码评审、跨平台实测与长期维护需要投入大量额外精力。为确保核心研发与多端稳定性打磨的投入，当前项目实行「开放源码、暂不接受外部代码提交」策略，现阶段仅合并作者本人的代码变更。
>
> 非常欢迎通过 GitHub Issues 反馈 Bug、提出功能建议或分享使用场景，也欢迎在遵守 [AGPL-3.0 协议](LICENSE) 的前提下自由 Fork 与定制。

## Reporting bugs and proposing features

- Use GitHub Issues and the provided templates.
- Include reproducible steps, platform/version details, expected behavior, and actual behavior.
- For security vulnerabilities, please follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

## Building from source & local verification

If you are building Nola from source or maintaining your own fork:

1. Clone the repository and build the Web frontend and unified `nola` binary from the repository root:

```bash
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run check
npm --prefix apps/web/frontend run build
cargo build --locked -p nola-app --bin nola
./target/debug/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

2. Verify changes against the real-environment checks and E2E suites:

```bash
cargo check --locked --workspace --all-targets
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
npm --prefix apps/web/frontend run check
npm --prefix apps/web/frontend run build
python3 scripts/generate_command_contract.py --check
python3 scripts/check_docs.py
python3 scripts/check_source_layout.py
```
