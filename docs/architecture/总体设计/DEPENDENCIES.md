> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](VERSION_COMPATIBILITY.md)

# Rust 工作区依赖与边界

简体中文 · [English](DEPENDENCIES.en.md)

核对：2026-12-17。以下依赖边依据根目录 `Cargo.toml` 当前 8 个 workspace member 的 manifest；包含 production、build、optional 和 target-specific 的**工作区内部**直接依赖，不包含 dev-dependency、外部 crate 或运行时调用关系。Windows Tauri 壳使用单独 manifest，不属于根工作区成员。

## 工作区内部依赖图

| Cargo package | 直接依赖的工作区 package |
| --- | --- |
| `nola-app` | `nola-engine`、`nola-llm`、`nola-mcp`、`nola-modules`、`nola-store`、`nola-tools`、`nola-types` |
| `nola-engine` | `nola-llm`、`nola-store`、`nola-tools`、`nola-types` |
| `nola-llm` | `nola-types` |
| `nola-mcp` | `nola-store`、`nola-tools`、`nola-types` |
| `nola-modules` | `nola-engine`、`nola-llm`、`nola-store`、`nola-tools`、`nola-types` |
| `nola-store` | `nola-types` |
| `nola-tools` | `nola-types` |
| `nola-types` | 无 |

## 边界如何解读

- `nola-types` 提供领域类型与跨 crate 契约，不依赖其他工作区 crate。
- `nola-store` 与 `nola-tools` 都依赖 `nola-types`，彼此不直接依赖。
- `nola-engine` 编排模型、工具、存储和共享类型；`nola-modules` 在此基础上实现记忆、技能、自动化等业务能力。
- `nola-app` 是统一 Host、CLI/TUI、Web/Daemon 和 FFI 的装配入口；依赖图只描述可编译依赖，不表示每条功能路径都会在每个平台执行。
- 此图不是运行时调用图、安全证明或授权证明。`cargo check` 通过只说明所选 targets 可编译，不证明权限、恢复或客户端行为正确。

## 可复核命令

从仓库根目录运行：

```sh
cargo metadata --locked --no-deps --format-version 1
cargo check --locked --workspace --all-targets
```

第一条输出 workspace package 清单及依赖声明；第二条检查当前 workspace 的全部 crate 与 targets。需要验证真实运行行为时，使用 [`scripts/run_real_e2e_suite.sh`](../../../scripts/run_real_e2e_suite.sh)；该套件依赖 macOS、Apple/Android 工具链和对应模拟器，编译成功不能替代它。

源码入口：[Cargo workspace](../../../Cargo.toml) · [`nola-app`](../../../crates/nola-app/Cargo.toml) · [`nola-engine`](../../../crates/nola-engine/Cargo.toml) · [`nola-modules`](../../../crates/nola-modules/Cargo.toml) · [真实环境 E2E 套件](../../../scripts/run_real_e2e_suite.sh)
