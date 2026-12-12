# 自定义工具与工具集（Custom Tools & Toolsets）整体架构设计规范

> 版本：Nola 2.0.0+（`user_version = 2` 增量兼容，无破坏性迁移）
> 状态：已定稿并进入实施（2026-12-11）

## 1. 设计目标与架构收口

Nola 将工具能力统一为**三类同权来源 + 一层统一编排单元**：

```mermaid
flowchart TB
    BuiltIn["内置工具 (Built-in)<br/>bash / read_file / computer / web_fetch"]
    MCP["外部 MCP 工具<br/>stdio / HTTP / SSE"]
    Custom["用户自定义工具 (Custom Tools)<br/>HTTP / Shell / QuickJS / SQLite"]

    Toolset["工具集 (Toolsets)<br/>跨来源打包 · 常驻/按需 · 安全边界 · 导入导出"]

    Expert["专家 (Experts)"]
    Conv["对话 / 工作区 (ConversationControlState)"]
    Auto["自动化 (Automations)"]

    BuiltIn --> Toolset
    MCP --> Toolset
    Custom --> Toolset
    Toolset --> Expert
    Toolset --> Conv
    Toolset --> Auto
```

### 核心原则
1. **Rust Core 单一真相**：所有自定义工具定义、工具集定义、参数校验、沙箱执行、Vault 密钥注入与会话激活列表（`active_toolset_ids`）统一由 Rust Core 持有，客户端（Web/Windows/macOS/iOS/Android）均为薄视图。
2. **零权限绕过**：自定义工具全部走 `nola_engine::policy::EffectivePolicy` 与权限中心，不允许绕过全局 Deny 规则、SSRF 防护、工作区沙箱或谨慎模式审批。
3. **Prompt Cache 友好**：工具集支持 `always_active`（按稳定字典序注入 `prefix_stable_tools`）与 `on_demand`（默认归入 `ToolTier::Extended`，模型通过 `tool_search` 按需激活），避免大量自定义工具撑爆上下文或破坏 KV Cache。
4. **零破坏性存储迁移**：复用 SQLite `module_records`（`custom_tools` / `toolsets` 命名空间）与 `Vault`（`custom_tool_secret:<id>`），保持 `user_version = 2` 完全向后兼容。

---

## 2. 数据模型

### 2.1 `CustomToolDef`
- `id: String` — 稳定唯一标识
- `name: String` — 工具调用名（严格校验 `^[a-z][a-z0-9_]{1,48}$`，禁止覆盖内置保留工具名）
- `display_name: String` — 界面展示名
- `description: String` — 供模型理解的工具契约说明
- `parameters_schema: Value` — 标准 JSON Schema (`type: "object"`)
- `driver: CustomToolDriver` — 四种安全执行驱动之一：
  1. `Http { method, url_template, headers, body_template, auth_header, timeout_secs }`：SSRF 防护 + `{{arg}}` URL/JSON 模板替换 + Vault 密钥运行时注入（`custom_tool_secret:<id>`，模型不可见明文）。
  2. `Shell { command_template, cwd_mode, timeout_secs, expected_duration_secs }`：复用 `ShellExecutionPipeline`（Seatbelt/`bwrap` 沙箱），所有 `{{arg}}` 参数强制 POSIX 单引号 shell-escape 转义，杜绝命令注入。
  3. `QuickJs { script, timeout_secs }`：复用 `rquickjs` 无文件/无网络纯计算沙箱，入参通过 `ARGS` 全局对象注入，返回 JSON 结果。
  4. `Sqlite { db_path, query_template, param_order, max_rows }`：强制只读打开（`SQLITE_OPEN_READ_ONLY`）+ 严格拒绝写语句 + 参数化位置绑定（`?1, ?2...`），杜绝 SQL 注入。
- `read_only: bool` — 是否只读（`false` 时在谨慎模式下自动触发审批）
- `domain: String` — 归属权限中心能力域（`filesystem` / `process` / `network` / `data` / `external` / `system`）
- `enabled: bool` — 是否启用
- `has_secret: bool` — 是否已在 Vault 中保存关联密钥（仅投影布尔值，永不回传明文）
- `tags: Vec<String>`

### 2.2 `ToolsetDef`
- `id: String`
- `name: String`
- `description: String`
- `icon: String`
- `builtin_preset: bool` — 是否为系统内置预设（如 `readonly_code_audit`、`fullstack_dev`、`research_web`）
- `builtin_tools: Vec<String>` — 包含的内置工具名（支持 `"*"` 通配）
- `mcp_servers: Vec<String>` — 包含的 MCP Server 名称
- `custom_tool_ids: Vec<String>` — 包含的自定义工具 ID 列表
- `excluded_tools: Vec<String>` — 显式排除的工具名
- `activation_mode: ToolsetActivationMode` — `always_active` | `on_demand`
- `read_only_only: bool` — 为 `true` 时收紧该工具集仅允许执行只读工具
- `enabled: bool`

### 2.3 会话与专家绑定
- `ConversationControlState` 新增 `active_toolset_ids: Vec<String>`（增量可选字段，默认空数组表示沿用默认工具目录），通过 `PATCH /api/chat/conversations/{id}/runtime-state` 持久化。
- 专家通过 `defaults.toolsetIds` 保存工具集 ID。会话和专家分别计算可用范围。同一层选中的成员取并集，排除项优先，任一只读限制作用于该层整个集合。会话范围、专家范围和专家手动指定的 `allowedTools` 取交集。清空会话选择后，专家自身限制仍然有效。
- 只有排除项或只读规则的集合，可以用于过滤默认目录。已停用或缺失的已选集合会使这一轮的工具目录为空。移除失效选择或恢复工具集后再发起新一轮。
- 工具集控制 Nola 提供给模型的候选工具。每次调用仍需经过原有权限和资源检查。外部执行器自带的工具遵循各自的权限机制。
- 导入/导出工具集 JSON 时自动剥离 Vault 密钥，并标记 `requires_secret: true` 供导入方补填。

---

## 3. 统一控制面 API（HTTP + Daemon/FFI）

| 方法与路径 | 说明 |
|---|---|
| `GET /api/tools/custom` | 列出所有自定义工具（仅含 `has_secret` 布尔值，不含明文密钥） |
| `POST /api/tools/custom` | 创建自定义工具（可选同时写入 Vault `secret`） |
| `PATCH /api/tools/custom/{id}` | 更新自定义工具定义、启用状态或轮换 Vault 密钥 |
| `DELETE /api/tools/custom/{id}` | 删除自定义工具并清理 Vault 密钥 |
| `POST /api/tools/custom/{id}/test` | **一键试跑**：以给定参数真实执行并返回 `ok`、`output`、`display`、`duration_ms` |
| `GET /api/toolsets` | 列出内置预设与用户自定义工具集，附带内置工具名 `builtin_tools` 和已启用的 MCP 服务 ID `mcp_servers` |
| `POST /api/toolsets` | 创建工具集 |
| `PATCH /api/toolsets/{id}` | 更新工具集成员、暴露模式与收紧策略 |
| `DELETE /api/toolsets/{id}` | 删除用户自定义工具集（内置预设不可删除） |
| `GET /api/toolsets/{id}/export` | 导出工具集及关联自定义工具模板（自动脱敏密钥） |
| `POST /api/toolsets/import` | 导入工具集模板包 |

---

## 4. 全端 UI 落点（9 语言）

收口至现有 **「专家与技能 / 能力中心」**，新增 **「工具与工具集」** 分页，不增加顶栏一级碎片入口：
1. **工具集区**提供内置预设与自定义工具集。内置预设可复制后编辑。通过搜索和勾选配置内置工具，另可选择 MCP 服务和自定义工具。
2. **自定义工具区**：4 种驱动选择（HTTP / Shell / QuickJS / SQLite）+ 可视化参数编辑 + Vault 密钥输入框 + **内嵌「试跑测试」面板**。
3. **专家编辑器**可选择工具集，保留细粒度的手动工具限制。
4. **对话输入区**支持多选工具集和恢复默认。Web 使用所连接 Host 的目录。原生端本地对话使用本地目录，远程对话不套用设备本地的工具集。
