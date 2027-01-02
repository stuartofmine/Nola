# MOD-11 · Skills, plugins and MCP

[简体中文](README.md) · English · [Architecture](../../README.en.md)

Application stores versioned extension declarations. The Skill Host resolves and installs content. The MCP Host connects and discovers tools. Pi and DeepSeek Harness use their own runtime and installation state. The active session can call a tool only after catalog publication and admission.

## Runtime behavior

Choose the resource and the installation Host first. A GitHub Skill URL can specify a commit SHA for reproducible installs. A branch or the default `HEAD` can change between downloads. MCP connections use a transport supported by their Host. Desktop plugin page entries come from the installed package declaration. Pi and DSH render runtime-specific interfaces. A phone and a paired Host maintain separate capabilities.

The Rust installer fetches `SKILL.md` and the optional sibling `NOLA_MANIFEST.json`. Its `files` array can declare up to 16 supporting files using relative paths. Each file is limited to 256 KiB. The installer fetches every declared file before it writes to the Skill directory beside the database, and every chat on that device can then use the Skill. The workspace’s `.nola/skills/` holds Skills that belong to a project. The apps, `/skills install` in the terminal and the model’s `github_skill` tool share this installer.

## Failure and verification

Test a repository containing multiple Skills, refusal of installation, disconnect during discovery and a stale tool after an upgrade. Mobile local Skills and HTTP MCP have different requirements from desktop stdio and third-party processes.

## Implementation

- [Skill catalog and GitHub installer](../../../../crates/nola-modules/src/skills.rs)
- [MCP client](../../../../crates/nola-mcp/src/lib.rs)
- [Plugin packages and runtime integration](../../../../crates/nola-modules/src/local_models_plugins.rs)

## Detailed references

[Harness Plugins](HARNESS_PLUGINS.en.md) · [Scale And Plugin Runtime 20261015](SCALE_AND_PLUGIN_RUNTIME_20261015.md) · [Skill-Runtime-Architecture](skill-runtime-architecture.md)
