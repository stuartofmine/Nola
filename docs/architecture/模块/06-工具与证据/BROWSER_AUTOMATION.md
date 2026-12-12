# 浏览器执行与观察

[用户操作指南](../../../guide/README.md) · [工具模块](README.md) · [Rust 实现](../../../../crates/nola-tools/src/browser.rs)

浏览器工具名为 `browser`。模型根据工具描述选择动作，Core 按实际调用和权限策略决定是否执行。浏览器会话与普通 HTTP 读取、桌面辅助功能是不同的能力。

## 两条执行路径

| 环节 | 托管 `managed` | 扩展 `attached` |
| --- | --- | --- |
| 会话 | Rust 启动本机 Chromium，默认临时配置，可指定持久配置 | 已安装扩展的 Chrome 和本机 Native Messaging 桥 |
| 传输 | Rust 直接通过 CDP WebSocket 操作选定的页面目标 | Web Host 的命令队列、本机桥轮询、扩展 service worker 回传结果 |
| 进入页面 | `start`、`navigate` 或 `new_tab` | `tabs` 后用 `switch_page` 绑定，或给出 URL 打开页面 |
| 定位 | `snapshot` 给出控件引用，支持开放 Shadow DOM 和同源 iframe | `snapshot` 读取可见文字与控件，使用明确的 CSS 选择器 |
| 结束 | `stop` 结束托管实例 | 由用户管理 Chrome 生命周期，扩展动作不会转到托管实例 |

托管路径无需安装 Python 浏览器框架。已有 Chrome 的本机桥使用 [Python 进程](../../../../apps/web/native_browser/host/nola_native_browser_host.py) 和 [扩展后台脚本](../../../../apps/web/native_browser/extension/background.js)。桥接轮询和回执接口校验单独的令牌。注册脚本仅适用于其支持的系统和浏览器。

## 定位与恢复

托管快照每次最多索引 150 个交互控件。页面用 WeakMap 保存节点引用，每次扫描从进程内独立的编号区间分配新引用。引用只在当前页面有效，不能作为持久标识存入工作流。指定引用后找不到对应节点，调用方应刷新快照。不要用同名选择器或旧坐标替代它。

点击前按当前窗口和框架位置重新计算可见区域，检查禁用状态与遮挡。输入前检查编辑目标和焦点，提交前再次检查。焦点变化时可能已经写入文字，应先检查字段和提交状态。意外关闭当前标签页后，重新列举页面并选择目标。同名页面用 `target_id` 区分。

扩展路径用会话 ID 绑定所有者。命令 ID 关联异步回执。公开动作与扩展命令的转换位于 Rust 工具入口。

| 工具请求 | 扩展命令 |
| --- | --- |
| `tabs` | `list_pages` |
| `switch_page` 的 `tab_index` 从 0 开始 | `switch_page` 的 `index` 从 1 开始 |
| `navigate` 与带 URL 的 `new_tab` | `open_page`，后者设置 `new_tab` |
| `snapshot` | `inspect`，默认不截屏 |
| `inspect_element` | `dom_snapshot`，需指定目标 |
| `type_text` 的 `clear` 和 `submit` | `clear_first` 和 `press_enter` |

普通页面观察不向模型返回整页 HTML 或密码框的值。可见文字、诊断与截图仍可能包含敏感数据。使用最小范围，并在共享前检查。取消或超时只能阻止尚未执行的步骤，已经发出的动作可能生效。先检查页面，再决定是否继续。

## 可复现验证

从仓库根目录运行。第一条使用已安装的 Chrome。扩展测试还需安装 Windows 前端的 Playwright 依赖和 Chrome for Testing。

```sh
cargo test --locked -p nola-tools --test real_chrome_codex_debugging_e2e < /dev/null
npm --prefix apps/windows ci
(cd apps/windows && npx playwright install chromium --no-shell)
cargo test --locked -p nola-tools --test real_chrome_codex_debugging_e2e attached_chrome_extension_workflow -- --ignored < /dev/null
```

[真实 Chrome 测试](../../../../crates/nola-tools/tests/real_chrome_codex_debugging_e2e.rs) 在本机启动网页，覆盖重排、旧引用、焦点转移、输入替换、iframe、调试事件和多标签页。[扩展测试运行器](../../../../apps/web/tests/attached_chrome_worker.mjs) 使用临时用户目录，并从扩展副本移除 Native Messaging 权限。它将 Rust 队列的实际命令交给扩展执行，验证标签页绑定、快照与输入。生产环境的安装登记、令牌、轮询和商店版本需在部署时另行检查。
