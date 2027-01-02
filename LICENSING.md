# Nola licensing

Nola as a whole is distributed under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). This covers the Rust core, agent harness, desktop and mobile applications, web client, CLI, TUI, and the relay and transport implementations. The exceptions below apply to individual files.

## Plugin and protocol interfaces

The following interface materials, including examples embedded in them, remain available under the [Apache License 2.0](LICENSES/Apache-2.0.txt).

- `docs/guide/plugin-bundles.md`
- `docs/architecture/模块/11-Skill插件与MCP/HARNESS_PLUGINS.md`
- `docs/architecture/模块/11-Skill插件与MCP/HARNESS_PLUGINS.en.md`
- `docs/architecture/模块/01-领域与协议/API.md`
- `docs/architecture/模块/01-领域与协议/API.zh-CN.md`
- `docs/architecture/模块/05-执行与恢复/TERMINAL_PROTOCOL.md`
- `docs/architecture/模块/05-执行与恢复/WAIT_PROTOCOL.md`
- `docs/rfc-001-heterogeneous-verify-runtime.md`
- `docs/rfc-002-distributed-relay-hybrid-transport.md`
- `crates/nola-app/include/nola_core.h`
- `crates/nola-app/src/daemon/command_contract.json`

The exception covers the listed interfaces. The code implementing them, including the plugin loader and runtime, remains under AGPL-3.0-only. An independently published SDK must state its own license.

## Earlier versions and third-party works

Earlier Nola revisions released under Apache-2.0 remain available under their original terms. This change does not revoke those grants. The last public main revision before this change was [2105c4c5](https://github.com/stuartofmine/Nola/commit/2105c4c5eae4453997ce9865f2a67b0e2242f8ff).

Third-party code, bundled skills, fonts, datasets, and other components with separate licenses retain their own terms. Preserve applicable copyright, attribution and license notices. [THIRD_PARTY_NOTICES.md](LICENSES/THIRD_PARTY_NOTICES.md) lists the code that Nola contains from other projects.

## Redistribution and network use

When conveying covered binaries, provide corresponding source in a manner permitted by section 6 of the license. If you modify the program and your version supports remote network interaction, section 13 requires prominently offering all users interacting with it remotely an opportunity to receive the corresponding source for that version at no charge. See the full [license](LICENSE) for the applicable terms.
