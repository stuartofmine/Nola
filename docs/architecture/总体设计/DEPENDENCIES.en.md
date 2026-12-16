# Rust workspace dependencies and boundaries

[简体中文](DEPENDENCIES.md) · English

Checked 2026-12-17. The table is derived from the manifests of the eight workspace members in the root `Cargo.toml`. It includes direct **in-workspace** production, build, optional, and target-specific dependencies; it excludes dev-dependencies, external crates, and runtime call relationships. The Windows Tauri shell uses a separate manifest and is not a root workspace member.

## In-workspace dependency graph

| Cargo package | Direct workspace package dependencies |
| --- | --- |
| `nola-app` | `nola-engine`, `nola-llm`, `nola-mcp`, `nola-modules`, `nola-store`, `nola-tools`, `nola-types` |
| `nola-engine` | `nola-llm`, `nola-store`, `nola-tools`, `nola-types` |
| `nola-llm` | `nola-types` |
| `nola-mcp` | `nola-store`, `nola-tools`, `nola-types` |
| `nola-modules` | `nola-engine`, `nola-llm`, `nola-store`, `nola-tools`, `nola-types` |
| `nola-store` | `nola-types` |
| `nola-tools` | `nola-types` |
| `nola-types` | None |

## How to interpret the boundaries

- `nola-types` supplies domain types and cross-crate contracts and has no dependency on another workspace crate.
- `nola-store` and `nola-tools` both depend on `nola-types`; neither directly depends on the other.
- `nola-engine` coordinates model, tool, store, and shared types. `nola-modules` builds persistent memory, skills, automation, and related capabilities on top of these crates.
- `nola-app` is the assembly point for the unified Host, CLI/TUI, Web/Daemon, and FFI. The dependency graph describes what can compile, not which feature paths execute on each platform.
- This graph is not a runtime call graph or proof of security, authorization, or recovery behavior. A successful `cargo check` establishes only that the selected targets compile.

## Reproducible checks

Run from the repository root:

```sh
cargo metadata --locked --no-deps --format-version 1
cargo check --locked --workspace --all-targets
```

The first command reports workspace packages and dependency declarations; the second checks all targets in the current workspace. For real execution behavior, use [`scripts/run_real_e2e_suite.sh`](../../../scripts/run_real_e2e_suite.sh). It requires macOS, Apple/Android toolchains, and the corresponding simulators; compilation is not a substitute for running it.

Source: [Cargo workspace](../../../Cargo.toml) · [`nola-app`](../../../crates/nola-app/Cargo.toml) · [`nola-engine`](../../../crates/nola-engine/Cargo.toml) · [`nola-modules`](../../../crates/nola-modules/Cargo.toml) · [real-environment E2E suite](../../../scripts/run_real_e2e_suite.sh)
