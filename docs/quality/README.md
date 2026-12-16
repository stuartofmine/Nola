# 验收与质量

公开文档维护长期有效的验收方法、范围与限制。任务流水和历史原始记录保留本地，不作为仓库链接或发布依赖。

- [当前已验证范围与缺口](VALIDATION_SCOPE.md)：真实 Host 链路与合成原型分别记账。
- [客户端交互验收](UI_INTERACTION_ACCEPTANCE.md)：正常、失败、恢复流程以及多平台界面状态的判定标准。
- [测试架构](../architecture/模块/15-观测与验收/TESTING_ARCHITECTURE.md)、[真实模型验收方法](../architecture/模块/15-观测与验收/REAL_E2E_TESTING.md)。
- [测量合同](../architecture/模块/15-观测与验收/MEASUREMENT.md)、[隐私发布检查](../architecture/模块/15-观测与验收/privacy-release-checklist.md)。
- [验收范围总账](VALIDATION_SCOPE.md)（历史静态原型已归档退役）。

## 验证范围与本地工作记录

纯状态/契约测试、组件/原型回放、真实客户端、真实 Host/模型与真机网络是不同层次。范围必须注明环境、源码身份、实际效果及未覆盖项；不能用后一种名称包装前一种测试。

`Doc/当前任务/` 和 `Doc/历史任务/` 不随仓库分发。公开页面提到的“本地工作记录”只表示记录保留在维护者机器，不能作为读者可打开的证据链接；不得为了补链接重新上传原始日志、数据库或任务历史。可复现源码、正式契约与脱敏汇总才进入公开目录。

## 当前工作树的检查入口

当前 Rust 根工作区由 8 个 crate 组成；不要照搬历史记录里的 `nola_cli`、`nola_application` 等旧 package 名。根目录源码构建和基础检查使用：

```sh
cargo check --locked --workspace --all-targets
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build
```

Python 源码布局检查需要 Python 3.11 或更新版本（使用 `tomllib`）；Web 前端和运行时本地化目录检查要求 Node.js 24。完整真实环境验收入口是 `./scripts/run_real_e2e_suite.sh`，要求 macOS、Xcode、Android 工具链与对应模拟器。它运行六个阶段，不等价于下方较早记录中已退役的单场景 runner；编译通过也不代表这些设备旅程通过。

本页和 `VALIDATION_SCOPE.md` 中带日期的结果是各自日期下实际执行的证据。历史命令或源文件路径若已迁移，会在相应条目标明；不要将历史结果视为当前 checkout 已复跑。

## 长任务与工具验收

从仓库根目录构建 `cargo build --locked -p nola-app --bin nola`。以下命令使用临时工作区和数据库。真实模型用例使用已配置的 API 密钥，产生实际调用费用。

```bash
export NOLA_REAL_LLM_ENDPOINT=https://api.openai.com/v1
export NOLA_REAL_LLM_MODEL=gpt-6-luna
export NOLA_REAL_LLM_PROTOCOL=responses
export NOLA_REAL_LLM_API_KEY="$OPENAI_API_KEY"
export NOLA_E2E_EVIDENCE_DIR="$(mktemp -d)"

python3 scripts/e2e/cli_tui_real_e2e.py --all-tools
# Requires llama-server on PATH. Uses a pinned 1.2 MB GGUF and no cloud model key.
python3 scripts/e2e/cli_tui_real_e2e.py --local-gguf
python3 scripts/e2e/cli_tui_real_e2e.py --long-task 9
uv run --with mcp==1.30.0 scripts/e2e/extension_lifecycle.py --github --audit-batches 18 --verify-settlements --evidence "$NOLA_E2E_EVIDENCE_DIR/extensions.json"
python3 scripts/e2e/delegation_real_e2e.py --rounds 40 --evidence "$NOLA_E2E_EVIDENCE_DIR/delegation.json"
```

iOS 宿主委派验收使用 Test 配置构建出的模拟器 `.xctestrun` 和已登录的宿主 Codex CLI。将 `NOLA_E2E_SIMULATOR_UDID` 指向测试用 iPhone 模拟器，运行以下命令。用例在一次会话中点击发送三次，执行期间返回列表再进入，验证缺失文件回退、跨轮回执、Codex 计算结果与持久化历史。截图、XCTest 日志和结果包位于证据目录。

```bash
python3 scripts/e2e/delegation_real_e2e.py --ios-xctestrun "$NOLA_IOS_XCTESTRUN" --evidence "$NOLA_E2E_EVIDENCE_DIR/ios-host.json"
```

全工具验收按调用 ID 匹配开始、结束和返回状态。文件长任务每批读取八份随机原文、写入副本并逐份回读，还要从一次预期的缺失文件错误中继续。各批复用同一会话，结束后独立核对所有文件和持久化用户轮次。

扩展生命周期覆盖本地插件包、Skill 正文及通过 HTTP 连接的独立 FastMCP 服务。验收要求 Skill、MCP 工具、专家和普通子 Agent 在同一主会话逐步传递此前未知的回执，并在禁用、移除和重启后重新检查目录。上述 18 批共 216 条相互依赖的记录。每批结算要核对有序读取、缺失文件回退、独立 MCP 回执和写入后的回读，全部完成后再运行工具目录验收。复现某组输入可传入报告中的 `--ledger-seed`。同一会话中逐批追加任务和仅发送一次指令是两种不同的验收。增加 `--uninterrupted` 会把所有批次交给模型一次完成，中途不追加纠错提示。专门的委派长任务检查直属关系、任务终态和子会话历史，还会从房间停用一名专家，确认定向消息被拒，重新加入后验证实际回复。

数据源验收在真实会话中注册隔离目录。用户授权前，模型的索引请求应被拒绝。授权后，模型须通过文档搜索返回从未写入提示的标记。已索引的数据还需经过第二个会话、原会话撤销及重新授权三次检查。Goal 交由实际工作进程执行，其验收记录必须引用本轮读文件的调用 ID。浏览器要在托管页面读到随机标记，LSP 要返回实际文件中的诊断。桌面控制的状态探测只计作状态查询。

受控模型可精确注入失败、取消和压缩。运行以下集成测试会同时校验注册表、200 轮执行和文件写入顺序。启用公网选项会实际访问外部来源。

```bash
NOLA_LIVE_TOOL_E2E=1 cargo test --locked -p nola-app --test comprehensive_tools_and_scenarios_e2e -- --nocapture < /dev/null
```


### 定时、浏览器和桌面操作实测

- `python3 scripts/e2e/extension_lifecycle.py --scheduler-only --evidence /tmp/nola-scheduled.json` 保持 Host 运行，由后台调度器到点触发，再核对任务会话、结果详情与禁用任务的执行次数。
- `python3 scripts/e2e/cli_tui_real_e2e.py --all-tools` 使用独立 Chromium 资料目录。浏览器在测试表单中提交错误值、根据页面改正、完成确认，服务端独立核对提交。
- `python3 scripts/e2e/cli_tui_real_e2e.py --desktop-workflow` 在 macOS 上操作一次性原生对话框，按保存后比对文件原文。锁屏或缺少辅助功能权限时，检查工具失败回执，写入 `cli-tui/computer.json` 并以 77 退出。此时桌面输入和保存仍待实测。


完整链路可用 `python3 scripts/e2e/extension_lifecycle.py --scheduled-form authorized --evidence /tmp/nola-chat-form.json` 复跑。需要 Python Playwright 和 Chromium。测试在 Web 聊天框输入中文定时指令，等待正常调度，核对公网检索回执、浏览器填表顺序、一次提交与结果页确认号。仅临时宿主预设 browser 工具授权；将 `authorized` 改为 `unapproved` 可验证未提交以及结果页的失败状态。
