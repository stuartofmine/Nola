> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# 回复归属区分、外部代理隔离与用量余额设计

更新：2026-12-07。本文定义 Nola 跨端（macOS / iOS / Web / Windows / Android / CLI）在**回复归属标注（Reply Attribution）**、**外部执行代理隔离**与**外部代理用量/余额查询**上的统一交互与架构契约。

## 1. 视觉原型图

### 桌面端原型（macOS / Web / Windows）
展示纯外部代理无引用竖条的 `Nola ● Antigravity` 排版、专家委托外部代理 `架构师 · 专家 · ● Codex` 左侧竖条区分、输入框实时额度胶囊，以及模型中心「外部代理」用量面板：

![桌面端回复归属与外部代理用量原型](figures/reply-attribution-desktop-prototype.png)

### 移动端原型（iOS / Android）
展示移动端对齐后的 `Nola ● Antigravity`（正常正文排版、无引用竖条）与 `架构师 · 专家 · ● Codex`（左侧 2.5px 渐变竖条）：

![移动端回复归属原型](figures/reply-attribution-mobile-prototype.png)

## 2. 四种回复类型的视觉规范

| 回复类型 | 顶部来源栏（Attribution Header） | 左侧语义竖条 | 语义色系（Light / Dark） | 适用场景 |
| --- | --- | --- | --- | --- |
| **1. Nola 默认回复（`nola`）** | 默认 `n` 圆形徽标 + `Nola` | **无** | — | 普通主模型对话 |
| **2. 纯外部代理回复（`external_agent`）** | `n` 圆形徽标 + **`Nola`** + 青蓝染色玻璃胶囊 **`● Codex` / `● Antigravity` / `● Claude Code` / `● OpenCode`**（仅当外部代理自身选定或上报模型时附带等宽模型名，**禁止混入 Nola 对话模型**） | **无**（保持原本助手正文/气泡排布，不变引用格式） | Teal-Cyan (`#0D9488` / `#2DD4BF`) | 整轮对话由外部代理执行 |
| **3. 专家回复（`expert`）** | 靛蓝专家图标 + **专家名称** + 靛蓝染色玻璃胶囊 `专家` + 次要模型名 | **2.5px 靛蓝实线竖条** | Indigo (`#4F46E5` / `#818CF8`) | `@专家` 提及、专家房间、子代理专家回复 |
| **4. 专家委托外部代理（`expert_via_external`）** | 靛蓝专家图标 + **专家名称** + 靛蓝胶囊 `专家` + 青蓝胶囊 **`● 外部代理名`** | **2.5px 靛蓝→青蓝渐变竖条** | Indigo + Teal-Cyan | 专家配置外部代理作为执行后端 |

### 关键呈现约束
- **端到端持久化**：`reply_attribution` 必须经由「Rust 落库（`run_turn.rs` / `chat_sse.rs`）→ 规范投影（`web_api.rs` / `daemon/context.rs`）→ 各端解码（macOS / iOS / Web / Android）→ UI 渲染」四段全链路贯通，回复完成后绝不丢失标注。
- **Liquid Glass 质感边界**：浮动交互层（Composer、模型中心卡片、染色玻璃胶囊）采用 Fresnel 定向高光边缘；正文阅读区保持高对比无气泡排版。

## 3. 外部代理执行隔离与实测 CLI 契约

外部执行后端（`codex`、`claude_code`、`antigravity`、`opencode`）统一经由 `crates/nola-app/src/execution_backends.rs` 执行，**严禁回落调用 Nola 默认对话模型**，也无需先配置 Nola API Key 即可运行：

- **Codex**：`codex exec --json --skip-git-repo-check [--model <m>] [resume <session_id>] <prompt>`
- **Claude Code**：`claude -p --output-format stream-json --verbose [--model <m>] [--resume <session_id>] <prompt>`
- **Antigravity**：`agy --output-format stream-json [--model <m>] [--resume <session_id>] -p <prompt>`
- **OpenCode**：`opencode run --format json [--model <m>] [--session <session_id>] <prompt>`
- **GUI 极简 `PATH` 兼容**：通过 `find_binary_on_path` 显式探测 Homebrew / nvm / bun / cargo / Antigravity / Claude / OpenCode 等用户安装目录。

## 4. 外部代理用量与余额查询

### 统一只读接口（60s 内存缓存）
- **HTTP**：`GET /api/execution-backends/usage[?refresh=1&backend_id=...]`
- **Daemon / C ABI / JNI FFI**：`execution_backends_usage`（已注册到 macOS / iOS / Android 三端只读白名单）
- **CLI**：`nola --list-execution-backends --with-usage`、`nola --execution-backends-usage [--refresh]`

### 数据来源与 UI 入口
- **Codex**：通过 `~/.codex/auth.json` OAuth Token 查询 `GET https://chatgpt.com/backend-api/wham/usage`，展示套餐、剩余百分比进度条、重置周期（`7d` / `5h`）与 Credits 余额。
- **Claude Code**：优先查询 `https://api.anthropic.com/api/oauth/usage`，无 OAuth 凭据时展示 `API Key` / `Local CLI` 状态。
- **Antigravity / OpenCode**：展示本地 CLI 就绪状态摘要。
- **展示位置**：
  1. macOS 模型中心「外部代理」标签页（进度条 + Credits + 一键刷新）；
  2. macOS 聊天输入框右下角外部代理选择器旁的可点击额度胶囊；
  3. Web / Windows 模型中心外部代理用量卡片；
  4. 外部代理下拉菜单项内联摘要。
