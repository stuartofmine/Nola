# 独立交互页面插件接入与桌面侧栏专属槽位设计规范

> 版本：2026-12-15 · 适用平台：macOS、Web / Windows（桌面端主槽位）、iOS / Android（移动端列表承接）

## 1. 设计目标与核心取舍

1. **释放桌面左侧边栏顶部黄金位置**：桌面端左侧边栏本身已常驻「新对话」按钮、会话搜索框和最近会话列表——点击「新对话」或任意历史会话即可回到聊天主视图，顶部原先单独放置的「对话」导航项属于重复入口。将该位置正式重构为**插件页面专属槽位（Plugin Pages Slot）**，让带独立交互页面的插件获得一级入口，不再藏在「能力库 → 插件」的二级菜单里。
2. **「管理」与「使用」分离但同源**：「能力库 → 插件」负责安装、配置、权限审查与卸载；桌面左侧边栏顶部槽位负责高频日常使用。两处指向 Rust Core 中同一份 `PluginRecord` 与 `PluginPage` 定义，共享标题、图标、选中态、未读角标与运行状态。
3. **沙盒安全优先，体验原生融合**：插件页既支持独立前端（HTML/JS/CSS SPA 或本地 loopback 服务），也支持零 WebView 开销的声明式 A2UI 原生页面；所有页面自动同步 Nola 浅/深色主题变量与 9 语种 locale，所有数据访问与工具调用均须通过 Rust Core `PolicyEngine` 统一审批与审计。

---

## 2. 桌面左侧边栏结构重构（macOS / Web / Windows）

### 2.1 四区纵向布局

```text
┌──────────────────────────────┐
│ [ 搜索会话... ]    [ + 新对话 ] │  ← 1. 顶部操作栏（随时一键回到新对话）
├──────────────────────────────┤
│  插件页面专属槽位（原「对话」位） │  ← 2. 仅在有已启用带页面插件时显示
│  ┌────────────────────────┐  │     · 零插件时完全折叠，不占空白
│  │ ◫ 研究工作台         (3) │  │     · ≤4 项直接平铺；>4 项显示前 4 项
│  │ ◈ 数据看板              │  │       +「更多插件 (N)」折叠展开
│  │ ⌘ 本地终端监控          │  │     · 支持右键固定 / 取消固定 / 刷新 / 卸载
│  └────────────────────────┘  │
├──────────────────────────────┤
│  置顶会话                     │  ← 3. 弹性滚动会话列表（主区域）
│  今天                         │     · 点击任意会话即切回对话视图
│  · 查看 Harness PR #57   ●   │     · 运行中状态点 / 草稿标签保持不变
│  · 架构契约核查               │
│  更早                         │
├──────────────────────────────┤
│  活动 · 资料 · 能力库 · 模型 · 设置 │  ← 4. 底部系统导航区
└──────────────────────────────┘
```

### 2.2 交互与状态机约束

| 交互场景 | 规范行为 |
| --- | --- |
| **零插件 / 仅安装无页面插件** | 顶部插件槽位完全不渲染，侧栏保持极简（「搜索 + 新对话」紧接会话列表），不在顶部放空占位卡。 |
| **首次安装带页面插件** | 立即在顶部槽位出现对应页面入口（若插件声明多个 `pages[]`，按 `default_pinned` 与 `order` 展示），同时「能力库 → 插件」中对应行可直接点击打开。 |
| **侧栏选中互斥** | 点击插件页面 → 右侧主内容区切为该插件独立页面，会话列表选中态清除；点击任意历史会话或「新对话」 → 主内容区无缝切回聊天视图，插件项选中态清除。 |
| **保活（Keep-Alive）策略** | 默认 `keep_alive: true`，切换回对话或其他页面时不销毁插件实例（保留滚动位置与表单输入）；为控制内存，客户端维护 **LRU 上限 3 个**保活 WebView/`iframe`，超出时卸载最久未访问页面。 |
| **顶部插件页工具栏** | 宿主在主内容区顶部保留单行精简栏（44px/48px）：**插件图标 + 页面标题 + 运行来源标签（本机 / 配对 Mac）+ 刷新 + 「发送到对话」快捷按钮 + 权限/管理菜单**。导航与返回始终由 Nola 掌控。 |
| **卸载 / 禁用 / 异常** | 卸载或禁用插件后立即撤回侧栏所有入口并销毁保活实例；若用户当前正停留在被卸载页面，主内容区自动回退至最近会话并给出轻提示。单个插件/运行时异常不得影响其他插件与主对话。 |

---

## 3. 插件页面接入契约（Manifest 与三种渲染模式）

插件包（位于 `<workspace>/.nola/plugins/<plugin_id>/` 或全局用户插件目录，由 Rust Core `nola-modules::local_models_plugins` 统一校验与索引）通过 `plugin.json` / `nola-plugin.json` 声明独立页面：

```json
{
  "schema_version": 1,
  "id": "research-workbench",
  "name": "Research Workbench",
  "version": "1.0.0",
  "pages": [
    {
      "id": "board",
      "title": "Research Board",
      "title_i18n": {
        "zh-Hans": "研究看板",
        "zh-Hant": "研究看板",
        "ja": "リサーチボード",
        "ko": "리서치 보드"
      },
      "icon": "square.grid.2x2",
      "render_mode": "html",
      "entry": "ui/index.html",
      "sidebar": {
        "default_pinned": true,
        "order": 10
      },
      "keep_alive": true,
      "permissions": [
        "storage.plugin",
        "chat.send",
        "data_source.query"
      ]
    }
  ]
}
```

### 四种官方渲染模式（原生兼容 DeepSeek Harness 插件）

| 模式 (`render_mode`) | 适用场景 | 承载方式 | 优缺点与约束 |
| --- | --- | --- | --- |
| **`html`（静态默认）** | `package.json` `nola.pages` 或 `nola-plugin.json` 声明的自包含前端（看板、图表、编辑器） | Web/Windows：`<iframe sandbox="allow-scripts allow-forms">` + Blob/受控静态路由；macOS：`WKWebView` + 非持久化 `WKWebsiteDataStore` + 自定义 `nola-plugin://` Scheme | 零后台服务进程、启动即开；强制 CSP，禁止 `file://` 越权访问。 |
| **`dsh_cordis`（直接兼容 DeepSeek Harness）** | **未修改的官方/社区 DeepSeek Harness（`dsh`）插件包**（`package.json` 含 `./client` 导出、`dsh.client` 或 Cordis `ctx.slots` React 页面/面板） | Rust Core 按需拉起隔离的本地 `dsh --profile web` 运行时（绑定 `127.0.0.1:<ephemeral_port>` + 独立 `DSH_HOME`/`DSH_AGENTS_HOME` + 一次性 Token），主内容区沙盒 `iframe`/`WKWebView` 直嵌该插件路由并隐藏 DSH 外层冗余侧栏 | **插件作者零改造即可直接接入 Nola 桌面侧栏**；保留完整 Cordis 生命周期、React `ctx.slots` 与服务端插件能力；空闲超时自动回收进程。 |
| **`a2ui`（原生轻量）** | 表单流、状态卡片、审批面板、跨手机+桌面同构页 | 复用 Nola 现有 A2UI 渲染器（SwiftUI / Compose / Svelte 原生组件） | 零 WebView 内存开销、天然适配 iOS/Android/macOS/Web 主题与字号；不支持任意自定义 Canvas。 |
| **`local_service`（本地服务）** | 其他自带本地 Web 服务的插件或 `web-pages.json` 登记页 | 仅允许 `http://127.0.0.1:<port>` loopback 地址 + 宿主注入一次性认证 Token | 必须通过 Rust Core 校验 loopback 地址，严禁指向内网非环回或公网地址（防 SSRF）。 |

---

## 3.1 DeepSeek Harness（`dsh`）插件零改造兼容规范

为确保社区现有的 DeepSeek Harness 插件**无需为 Nola 单独重写**即可安装并在桌面侧栏直接使用，Rust Core（`crates/nola-modules/src/local_models_plugins.rs`）实施以下自动发现与托管机制：

1. **包安装与隔离状态**：
   - 通过「能力库 → 插件 → 添加插件」选择 `DeepSeek Harness`（默认 `web` profile，可选 `tui` profile），底层调用 `dsh plugin --profile web add <npm-package | git | local-dir>`。
   - 状态严格隔离在 `<database-stem>.plugins/harness/dsh/`（独立 `DSH_HOME` 与 `DSH_AGENTS_HOME`），卸载时同步执行 `dsh plugin --profile web remove <pkg>` 并撤回所有侧栏入口。
2. **自动页面发现优先级**（无需作者手写 `nola.pages`）：
   - **Priority 1**：若 `package.json` 显式声明了 `nola.pages` → 按 `html` 静态沙盒模式注册（零额外进程）。
   - **Priority 2**：若 `package.json` 声明了 DeepSeek Harness 客户端入口（`exports["./client"]`、`dsh.client` 或 Cordis 客户端 bundle 声明）→ 自动归类为 `dsh_cordis` 模式，在桌面左侧边栏顶部插件槽位生成独立页面入口（标题优先取 `dsh.displayName` / `title_i18n` / 包名）。
   - **Priority 3**：若 `<db-stem>.plugins/harness/dsh/web-pages.json` 手动登记了页面链接 → 关联对应已安装包并生成入口。
3. **按需托管 `dsh` Web 运行时（Lazy Managed Runtime）**：
   - 安装或仅浏览插件列表时**不**常驻启动 `dsh` 服务；仅当用户首次点击侧栏中的某个 `dsh_cordis` 插件页时，由 Rust Core 拉起单实例本地 `dsh` Web 服务（绑定 `127.0.0.1` 随机端口 + 一次性启动 Token），就绪后通过嵌入参数（`?embedded=nola&theme=dark|light&locale=zh-Hans&plugin=<pkg>`）直达目标插件视图并隐藏 DSH 自身顶栏/侧栏外壳。
   - **生命周期与回收**：多个 `dsh_cordis` 插件共享同一个隔离 `dsh` Web 实例（复用 Cordis 内核，避免每插件一个 Node 进程）；当所有 DSH 页面关闭且无活跃后台任务超过空闲阈值（默认 10 分钟）或 Nola 退出时，Rust Core 按进程组优雅终止并清理。
   - **未安装 `dsh` CLI 引导**：若本机 `PATH`（含 GUI 最小 PATH 探测的 Homebrew/nvm/bun/npm 路径）未检测到 `dsh`，在安装与点击入口处以 9 语种明确引导安装 `@deepseek-ai/dsh`，绝不静默失败。
4. **工具能力与权限回流**：
   - DSH 插件注册的后端工具/命令优先通过 MCP 或 DSH Host 适配器映射回 Nola 主对话，调用时统一经过 Rust `PolicyEngine` 审批与活动中心审计；插件页面内的用户交互状态留在其隔离 Cordis 实例中，并通过顶部「发送到 Nola 对话」按钮把当前页面选中结果回传到聊天。

---

## 4. 插件页面 ↔ Nola Core 双向安全通信桥（`window.nola`）

所有 `html` / `local_service` 插件页通过宿主注入的 `window.nola` SDK（Web 走 `MessageChannel`/`postMessage`，macOS 走 `WKScriptMessageHandler`，统一转发到 Rust Core RPC 网关）与 Nola 交互；**插件永远拿不到用户 API Key、数据库句柄或绕过审批的能力**。

| 命名空间 | 接口 | 权限要求 | 说明 |
| --- | --- | --- | --- |
| **宿主环境** | `nola.context.get()` / `nola.on('themeChange' \| 'localeChange' \| 'workspaceChange', cb)` | 默认允许（只读） | 获取当前浅/深色主题、CSS 设计变量、9 语种 locale、当前工作区路径（脱敏展示名）。 |
| **对话联动** | `nola.chat.openWithPrompt({ prompt, attachments?, expertId?, newConversation? })` | `chat.send` | 一键切回聊天页并预填/发起对话（例如在插件看板选中多条记录后发给 Nola 分析）。 |
| **工具调用** | `nola.tools.invoke(toolName, args)` | `tools.invoke:<name>` | 调用插件自带工具或经授权的 Nola 工具，**必须经过 Rust `PolicyEngine` 与 `PermissionProfile` 审批**。 |
| **插件存储** | `nola.storage.get(key)` / `set(key, val)` / `delete(key)` | `storage.plugin` | 持久化至 Rust SQLite `module_records`（严格按 `plugin_storage:<plugin_id>` 隔离，卸载即清）。 |
| **宿主 UI** | `nola.ui.setBadge(count \| null)` / `nola.ui.toast(msg, level)` | 默认允许 | 更新桌面左侧边栏槽位的未读/待处理角标，或弹出宿主统一样式的轻提示。 |

---

## 5. 安全、隔离与权限治理

1. **严格沙盒隔离**：
   - Web / Windows：`<iframe sandbox="allow-scripts allow-forms" referrerpolicy="no-referrer">`，**绝不同时开启 `allow-same-origin` 与 `allow-scripts`**，防止插件读取宿主 `localStorage`、Cookie 或 DOM。
   - macOS：`WKWebView` 绑定独立 `WKWebsiteDataStore.nonPersistent()` 与 `WKURLSchemeHandler`（`nola-plugin://<plugin_id>/...`），静态资源由 Rust Core 校验路径不越出插件目录且拒绝符号链接/非普通文件。
2. **CSP 与外链门控**：
   - 默认注入 `Content-Security-Policy: default-src 'self' data: blob:; connect-src 'none';`（仅当 Manifest 声明并经用户同意的网络域名时按白名单放行）。
   - 插件内点击外部链接统一由宿主拦截，仅放行 `http`/`https` 并在系统默认浏览器打开（并在跳转前清晰显示目标域名）。
3. **安装前披露 & 运行时审计**：
   - 安装与首次打开前集中展示：插件来源、目标设备、声明的 `permissions[]` 及第三方代码执行风险。
   - 所有 `nola.tools.invoke` 与敏感数据读取均记录到「活动中心」，并可在「设置 → 权限与数据」按插件粒度一键撤销授权。

---

## 6. Rust Core 统一契约与跨端适配

### 6.1 四通道单一事实源（Rust Core）

插件页面清单、侧栏固定排序、静态资源读取与 RPC 网关统一收口至 `crates/nola-modules/src/local_models_plugins.rs` 与 `crates/nola-app`：

| 通道 | 只读查询（`observations`） | 变更 / RPC（`mutations`） |
| --- | --- | --- |
| **Web / HTTP** | `GET /api/plugins/pages`、`GET /api/plugins/{id}/pages/{page_id}/asset/{*path}` | `PATCH /api/plugins/pages/{full_id}/sidebar`（固定/排序）、`POST /api/plugins/{id}/rpc` |
| **Daemon / C ABI / JNI** | `plugin_pages_list`、`plugin_page_asset_read`、`plugin_storage_get` | `plugin_page_sidebar_patch`、`plugin_rpc_invoke`、`plugin_storage_set` |

> 新增只读命令必须同步登记至 `crates/nola-app/src/daemon/command_contract.json` 并运行 `python3 scripts/generate_command_contract.py --check`。

### 6.2 跨平台承接方式

- **macOS**：左侧边栏原「对话」顶部位置替换为 `MacSidebarPluginPagesSection`（使用 `ScrollView` + `LazyVStack` + `MacDesignColor.subtleFill`，遵循 macOS 侧栏选中态规范）；主内容区按 `render_mode` 挂载 `MacPluginWebView` / A2UI 原生视图。
- **Web / Windows**：左侧边栏顶部渲染 `DesktopPluginSidebarSlot`，点击切换至 `/plugin?id=<full_id>`（[DesktopPlugin.svelte](../../../apps/web/frontend/src/pages/DesktopPlugin.svelte) 升级接入 `MessageChannel` 桥与保活槽）。
- **iOS / Android**：移动端保留底部 4 主 Tab（对话 / 连接 / 工作台 / 设置），不在对话列表顶部硬塞桌面侧栏槽位；已配对 Mac Host 或本机的插件页面统一出现在「能力库 → 插件」与「工作台 → 资料」快捷入口，点击以全屏页面推入打开（`a2ui` 原生渲染，`html` 使用隔离 WebView + 相同 `window.nola` 协议）。

---

## 7. 真实环境验收门槛

1. **侧栏槽位行为**：零插件时不占高度；安装带 1 个和 6 个页面的插件后，验证 ≤4 平铺、>4 折叠「更多插件」、点击插件页与历史会话互斥切换、切回后表单状态保活。
2. **双向桥与权限隔离**：在真实沙盒插件页内调用 `nola.storage`、`nola.ui.setBadge`、`nola.chat.openWithPrompt` 及受 `cautious` 审批保护的 `nola.tools.invoke`，验证浅/深色切换实时同步 CSS 变量、9 语种标题正确显示、越权访问宿主 DOM/文件被阻断。
3. **视觉截图验收**：在 macOS 与 Web（Desktop 1440×900）浅/深色模式下采集真实渲染 PNG，确认侧栏顶部插件槽位与下方会话列表间距、角标、长标题截断与选中对比度均符合视觉规范。

相关技术参考：[Harness 插件加载规则](../../architecture/模块/11-Skill插件与MCP/HARNESS_PLUGINS.md) · [A2UI 生成式界面规范](A2UI_GENERATIVE_UI.md) · [自定义工具与工具集规范](CUSTOM_TOOLS_AND_TOOLSETS.md)
