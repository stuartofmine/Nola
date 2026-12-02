# 验收与质量

公开文档维护长期有效的验收方法、范围与限制。任务流水和历史原始记录保留本地，不作为仓库链接或发布依赖。

- [当前已验证范围与缺口](VALIDATION_SCOPE.md)：真实 Host 链路与合成原型分别记账。
- [客户端交互验收](UI_INTERACTION_ACCEPTANCE.md)：正常、失败、恢复流程以及多平台界面状态的判定标准。
- [测试架构](../architecture/模块/15-观测与验收/TESTING_ARCHITECTURE.md)、[真实模型验收方法](../architecture/模块/15-观测与验收/REAL_E2E_TESTING.md)。
- [测量合同](../architecture/模块/15-观测与验收/MEASUREMENT.md)、[隐私发布检查](../architecture/模块/15-观测与验收/privacy-release-checklist.md)。
- [原型状态回放范围](../design/prototype/docs/VALIDATION.md)、[原型场景清单](../design/prototype/docs/BUSINESS-SCENARIOS.md)。

## 验证范围与本地工作记录

纯状态/契约测试、组件/原型回放、真实客户端、真实 Host/模型与真机网络是不同层次。范围必须注明环境、源码身份、实际效果及未覆盖项；不能用后一种名称包装前一种测试。

`Doc/当前任务/` 和 `Doc/历史任务/` 不随仓库分发。公开页面提到的“本地工作记录”只表示记录保留在维护者机器，不能作为读者可打开的证据链接；不得为了补链接重新上传原始日志、数据库或任务历史。可复现源码、正式契约与脱敏汇总才进入公开目录。

## 长任务与工具验收

从仓库根目录构建 `cargo build --locked -p nola-app --bin nola`。以下命令使用临时工作区和数据库。真实模型用例使用已配置的 API 密钥，产生实际调用费用。

```bash
export NOLA_REAL_LLM_ENDPOINT=https://api.openai.com/v1
export NOLA_REAL_LLM_MODEL=gpt-6-luna
export NOLA_REAL_LLM_PROTOCOL=responses
export NOLA_REAL_LLM_API_KEY="$OPENAI_API_KEY"
export NOLA_E2E_EVIDENCE_DIR="$(mktemp -d)"

python3 scripts/e2e/cli_tui_real_e2e.py --all-tools
python3 scripts/e2e/cli_tui_real_e2e.py --long-task 9
uv run --with mcp==1.30.0 scripts/e2e/extension_lifecycle.py --github --evidence "$NOLA_E2E_EVIDENCE_DIR/extensions.json"
python3 scripts/e2e/delegation_real_e2e.py --rounds 40 --evidence "$NOLA_E2E_EVIDENCE_DIR/delegation.json"
```

全工具验收按调用 ID 匹配开始、结束和返回状态。文件长任务每批读取八份随机原文、写入副本并逐份回读，还要从一次预期的缺失文件错误中继续。各批复用同一会话，结束后独立核对所有文件和持久化用户轮次。

扩展生命周期覆盖本地插件包、Skill 正文及通过 HTTP 连接的独立 FastMCP 服务。验收要求 Skill、MCP 工具、专家和普通子 Agent 在同一主会话逐步传递此前未知的回执，并在禁用、移除和重启后重新检查目录。专门的委派长任务检查直属关系、任务终态和子会话历史。

受控模型可精确注入失败、取消和压缩。运行以下集成测试会同时校验注册表、200 轮执行和文件写入顺序。启用公网选项会实际访问外部来源。

```bash
NOLA_LIVE_TOOL_E2E=1 cargo test --locked -p nola-app --test comprehensive_tools_and_scenarios_e2e -- --nocapture < /dev/null
```
