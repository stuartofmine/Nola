# 主 Bot 如何调度子 Bot

用户跟主会话对话。主 Bot 负责拆任务、选执行者、选设备、回答澄清问题和汇总结果。每个远程子 Bot 对应一个工作项，由一台符合条件的已配对设备领取。主 Bot 要求并行时，可把多项放进同一批。设备空闲槽位决定实际并发数。

![主 Bot 选择执行者和设备，Core 建立任务，Worker 领取后回传结果](figures/bot-worker-delegation.svg)

## 在会话中使用

配对完成且设备在线后，直接向主 Bot 描述目标。可以这样说。

> 请让已配对的设备分别检查这段公告的准确性和可读性。用谁、在哪台设备上处理由你决定。收到回执后，给我一版定稿。

主 Bot 能查看可用的子 Bot、设备、任务范围和空闲槽位。用户也可点名 Bot、设备或系统。指定条件不可用时，主 Bot 会收到具体原因，不能把在本机读到的内容当作远程结果。选人和选设备都不改变用户当前的工具审批策略。

## 先分清谁做、在哪做、用谁的模型

假设用户说「让主机的校对 Bot 在 Mac 上复核文案，让 Windows 共享的测试 Bot 检查边界条件，再找一个人给出英文标题」。主 Bot 先看 `verify_work(action=nodes)` 的实时目录，再发一次 `dispatch`。

| 需要 | 主 Bot 的选择 | Core 的约束 |
| --- | --- | --- |
| 复用当前主机的 Bot | 从 `bots` 复制 `assignment`，按需增加 `target_node_id` | 只能选择可用的其他内建 Bot。使用其名称、职责、模型选择和推理档位。移动连接还需可移动访问。 |
| 临时分工 | `role` 加一个短名称，具体要求写入 `goal` | 仅本次有效，不写入 Bot 库。 |
| 使用对方提供的 Bot | 从 `node_bots` 复制完整的 `node_bot` 身份 | Bot ID 与设备 ID 同时绑定。设备机主必须显式共享。 |
| 只指定设备 | `node` 加 `target_node_id` | 可分派单个目标或一条确定性命令，无额外角色。 |

不点名设备时，主 Bot 可以指定系统或能力，也可允许自动匹配。Core 依据活动心跳、任务类型、模型来源、能力和设备授权筛选，空闲的合格 Worker 领取任务。省略能力标签时，若所有合格设备只提供同一种能力，Core 使用该能力。存在多个选项时使用 `default`，缺少合适的路由时主 Bot 需从目录选择。显式指定的标签始终保留。点名时由 Core 绑定这一次配对。即便新设备使用同一个名字，也无法接手原绑定。需要换设备或角色时创建新批次。

`assignment.target_node_id` 是用户要求或主 Bot 选择的目标。`claimed_by_node_id` 是实际领取设备。任务卡分别展示两者，指定了设备但尚未领取时只能显示等待。`model_source` 是实际调用模型的方式，和执行设备分开显示。

| 模型来源 | 谁调用模型 | 可用范围 |
| --- | --- | --- |
| `host` | 主机使用自己的连接 | 可用主机 Bot 指定的模型，执行设备不接收该 Bot 的完整职责或模型密钥。 |
| `worker` | 执行设备使用其配置的服务 | 适用于该设备共享的 Bot、临时角色及未指定主机模型的 Bot。对方不能指定任意执行设备上的连接。 |
| `delegated` | 执行设备的隔离执行进程使用本次授权 | 仅允许已协商的直连模式和主机已授权的默认连接，不在中继上传递委托凭据。 |

节点选择与模型来源相互约束。绑定其他连接的主机 Bot 只能由主机调用。主 Bot 无权临时改写配对允许的凭据来源。`worker` 可使用配置好的云端 API，无需启动本机模型。

## 把本机 Bot 共享给主机

共享由接单设备的机主决定，默认不共享。只有模型来源选择「协作设备的模型」、任务范围允许「仅模型推理」或「模型与沙盒命令」时，才能共享。请先在接单设备配置模型和凭据。macOS 与 Linux 依次查找 `~/.nola/config.jsonc` 和 `~/.nola/config.json`，Windows 查找 `%USERPROFILE%\.nola\config.jsonc` 和同目录的 `config.json`。配置来自 Worker 的配置文件。仅在桌面应用中添加模型连接，不能替代这一步。可使用云端 API。

### macOS 和 Windows 桌面端

1. 在主机上选择系统和「协作设备的模型」，生成配对码。
2. 在接单电脑的「连接 → 协作任务配对 → 接收协作任务」里输入地址和八位码，点「核对配对信息」。对照主机确认指纹、任务范围和模型来源。
3. 展开「共享本机 Bot」，勾选要共享的 Bot，检查职责预览和更新时间，点「配对并启用」。只想提供执行能力时可全部留空。
4. 以后调整共享名单时，先停止节点，再勾选并点「保存共享设置」。保存不会自动启动节点。重新启用后主机才会看到更新。

### 命令行

在准备接单的电脑上运行 `nola agent bots`，找到想共享的 Bot ID。使用主机给出的配对地址，选择设备自己的模型配置。将示例中的地址、配置文件路径和 Bot ID 换成实际值。八位配对码按终端提示输入。

```sh
nola worker --pair 192.168.1.20:42351 --model-source worker --tasks models \
  --config "$HOME/.nola/config.json" --share-bot bot-example
```

- `--share-bot` 可以重复，最多 16 个，目录合计最多 12 KiB。未指定的本机 Bot 不会出现在主机的设备目录。使用自定义数据库时，`NOLA_DB_PATH` 指向已有 v2 数据库。
- 共享目录只包含 ID、名称、修订版本和职责的前 160 个字符。设备接单时从本机读取完整职责、模型和推理档位，再交给隔离的执行进程。任务结果仍会回到主机，请勿将密钥或隐私资料写进职责。
- 修改、暂停或删除一个共享 Bot 后，旧版本不能再接新任务，其他获准的 Bot 继续可用。即使公开预览相同，新版本也要重新授权。桌面端重新勾选后保存，前台命令行重新指定 `--share-bot`，命令行安装的后台服务需更新安装配置。只重启已有服务不会自动批准新版本。
- 共享范围不包括 Bot 工作区、历史、`SOUL.md`、`MEMORY.md`、技能、MCP、数据源或工具授权。

## 一次委派的完整过程

1. 主 Bot 在当前会话发现参与者和约束。主机自身、子任务和外部桥接调用各有权限边界，子任务不能再调度下一层设备。
2. 模型在同一条回复中并列发出的多次新任务派发会合并为一批，统一确认。Core 验证每一项再提交整批。结构错误、能力不匹配、无权访问或设备不在线都会明确返回原因。不会自动换成另一个 Bot 或本机执行。
3. 设备领取后才有租约。仅当前批次、任务、配对身份和租约匹配时，Worker 才能续租、提问、上传或完成。最多三轮澄清。问题和执行结果均作为外部数据处理。
4. 主 Bot 等待实际回执。纯模型成功后 `batch_finished=true`，旧版阶段名保留 `CODING`。确定性检查通过后才能进入人工批准。派发成功、还在排队和实际完成是三个不同状态。
5. 取消主会话当前轮会停止它持有的批次。查看其他批次的状态不接管取消权。旧轮次的回执和问题不能覆盖新轮次。补丁应用后，复查保留原始身份与设备限制。

纯文字委派使用 `assignment` 和 `goal` 即可，无需 Git。只有带文件的检查、普通未指定身份的检查或命令需要仓库快照。此时执行设备可能接收 **Git 可达历史**，模型只看到指定的文本文件。混合批次中，纯文字项本身不获得下载权限。同一台设备若另行领取文件任务，会按该任务的权限收到快照。

### 工具参数示例

以下 ID 仅作示意。真实调用从目录复制身份。系统、能力、超时与路径只有在需要限制时填写。

```json
{
    "action": "dispatch",
    "checks": [
        {
            "assignment": { "kind": "bot", "bot_id": "bot-editor", "target_node_id": "mac-desk" },
            "goal": "检查以下文案并指出歧义。文案为‘保存后可继续’。"
        },
        {
            "assignment": { "kind": "node_bot", "bot_id": "bot-qa", "target_node_id": "win-lab" },
            "goal": "列出离线保存功能最重要的三个边界场景。"
        },
        {
            "assignment": { "kind": "role", "name": "英文编辑" },
            "goal": "为支持离线保存的功能拟一个英文标题。"
        }
    ]
}
```

## 和现有功能的分界

| 入口 | 执行与返回 |
| --- | --- |
| `verify_work` | 已配对设备上的工作项。通过主会话的任务列表、设备协作页和原始回执跟踪。 |
| `spawn_agent`、`delegate_expert` | 主机上的子代理或已保存专家。可在允许范围内使用工具和独立上下文。 |
| `dispatch_external_work` | 主机上安装的外部 CLI、独立工作树与审阅流程。 |
| 会话接力 | 切换同一会话的操作端，不会另派一项远程工作。 |

## 接口与验证

沿用 v2 的 `verify_run`、`verify_job` 和会话任务投影。旧任务无需迁移。心跳和领取都要协商 `assignment_protocol=1`，新身份任务需 `lease_protocol=2`。普通 v2 检查沿用原流程。公开回执只含身份摘要和执行信息。客户端读取 Core 投影，`display_only` 行不作为可操控的本机子代理。

常驻 Worker 正常退出时用 `heartbeat_id` 撤回本次心跳和共享目录，旧进程不能撤回新进程的目录。意外断线、旧版节点和用于单次接单的 `--once` 保留心跳过期机制，默认 45 秒。取消与完成同时发生时，Worker 只在主机确认同一租约已取消后安静退出，不会补交结果。

见 [异构运行时与升级说明](../../rfc-001-heterogeneous-verify-runtime.md) 和 [主会话、专家与任务导航](MULTI_AGENT_NAVIGATION.md)。以下检查需真实主程序。`--desktop` 在 macOS 使用隔离的后台服务。`--ios-simulator` 需要指定已准备好的 iOS 测试模拟器。`--android-avd` 在只读模拟器上安装 Debug 和 AndroidTest 两个 APK，展示真实任务并核对取消回执。`--relay` 复用中继联调脚本的本地中继程序，校验共享目录、撤销和恢复。最后一条使用环境中的 `OPENAI_API_KEY` 并产生 API 费用。它在一台测试机上启动两个隔离的 Worker，一台走 TLS 直连，另一台通过加密中继共享 Bot，分别检查同批混合委派和主 Bot 自主选择。去掉 `--relay` 即可测试两台设备都走 TLS 直连。加上 `--selection-only` 可只测一次自主选择。隔离测试配置将采样温度设为 0，产品仍使用用户的模型设置。

```sh
cargo build --locked -p nola-app --bin nola
cargo test --locked -p nola-app --test real_runtime_e2e real_heterogeneous_verify_runtime_e2e < /dev/null
python3 scripts/real_relay_hybrid_e2e.py
python3 scripts/real_bot_delegation_e2e.py --desktop
python3 scripts/real_bot_delegation_e2e.py --ios-simulator "$UDID"
(cd apps/android && ./gradlew --max-workers=1 :app:assembleDebug :app:assembleDebugAndroidTest)
python3 scripts/real_bot_delegation_e2e.py --android-avd NolaVisualAudit_API35
python3 scripts/real_bot_delegation_e2e.py --relay
python3 scripts/real_bot_delegation_e2e.py --relay --openai
```
