> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../总体设计/VERSION_COMPATIBILITY.md)

# Skill Runtime Architecture

## Product contract

Every app shows the same built-in Skills: macOS, iPhone, Android, Web, Windows and the terminal. A Skill is a package, not only prompt text. It holds a `SKILL.md` with the instructions, a `NOLA_MANIFEST.json`, and it may bring scripts and references.

## Single source of truth

The packages live in `crates/nola-modules/skills/<id>/`. The folder name is the id, and it never changes. `build.rs` puts all files into the program, so an installed app needs no source checkout and never downloads a built-in Skill.

| File | Holds |
| --- | --- |
| `<id>/SKILL.md` | The instructions the model reads |
| `<id>/NOLA_MANIFEST.json` | Summary, kind, platforms, required and optional tools, runtime dependencies, permissions, validation |
| `localized.json` | Name and summary of every Skill in the 14 languages |
| `categories.json` | The kinds of Skills with their names, in the order every list uses |
| `nature-shared/` | References that several research Skills read. It is no Skill of its own |

`shipped_skills.rs` reads them. It answers which Skills run on this platform, by the `platforms` field: a Skill that needs a shell is not offered on a phone.

### Saved records

A record in the database counts only for what the person changed. `edited` names the rewritten texts among `display_name`, `summary` and `instructions_text`. Everything else follows the program, so an update of Nola also updates the Skills that nobody rewrote. Translations describe the shipped texts and never follow a rewritten one.

Names of earlier versions stay valid: `code-review`, `deep-research`, `meeting-summary` and `tdd` are now `review-code`, `conduct-deep-research`, `assist-meetings` and `test-software`. Records of earlier Mac versions are read as well, including the list of removed Skills.

### Commands

| `skill` command | Use |
| --- | --- |
| `list`, `list_editors` | Saved and built-in Skills, the kinds, and how many built-in ones were removed |
| `library` | Everything a chat in one folder can use, including Skills in folders and of plugins |
| `set_enabled` | Turns any Skill of the library on or off |
| `configure_user` | Saves new texts. What the client leaves out stays as it is |
| `reset_built_in` | Gives a built-in Skill its own texts back |
| `restore_built_ins` | Brings removed built-in Skills back |

## Skills in folders

| Folder | Used |
| --- | --- |
| `.nola/skills` in the workspace and in the home folder | On, until the person turns one off |
| `.agents/skills`, `.claude/skills`, `.codex/skills`, `.opencode/skills`, `skills` in the workspace | Listed, but off. The person decides |

A Skill in `.nola/skills` stands in for a saved one of the same name. One in a folder of another tool never does.

## Loading

The system prompt holds only the id and the description of each Skill that is on. The model calls `skill_load` before the work and gets the instructions, the manifest, `workspace_root` and `base_directory`. The first use writes the scripts and references to `<database>.skill-packages/built-in/<edition>/`, next to the database. The model may read and run them there, and cannot change them. A new edition gets its own folder, and folders that nobody used for 30 days go away.

A Skill applies to the turn that loaded it. Scheduled tasks name their Skills, and Core puts the instructions into the task.

Skills grant no permission. Every tool call goes through the same approval as without a Skill.

## Research Skills

The `nature-*` Skills are based on the Apache-2.0 project `nature-skills`, commit `8d674eb50454d4b49d3e0be625a121ad4863840b`. Its tests and evaluation files are not included, nor is anything that works around a CAPTCHA, a paywall or bot protection.

## 从对话安装公开 GitHub Skill

见 [README](README.md)。
