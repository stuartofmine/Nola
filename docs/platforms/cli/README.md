# CLI

## 配置文件

在项目目录运行 `nola config`。它按启动时的实际顺序列出配置文件，显示文件运行设置、模型目录的来源，以及这台宿主已经保存的默认模型。对话中可输入 `/config` 查看同一份信息。它显示的是配置文件和宿主默认值，已有会话的绑定、命令行参数及环境变量仍按各自的运行规则生效。

| 操作 | 命令 | 作用 |
| --- | --- | --- |
| 查看 | `nola config` | 查看用户与项目配置的叠加顺序，对照文件声明和宿主默认值 |
| 编辑 | `nola config edit [文件]` | 用 `VISUAL` 或 `EDITOR` 打开文件。省略路径时打开顺序最靠后的现有配置；首次使用时打开用户的 `.nola/config.jsonc`。关闭编辑器后检查文件；下次启动时自动应用 |
| 检查 | `nola config check [文件]` | 省略路径时检查整组启动配置，指定路径时仅检查该文件 |
| 预览 | `nola config apply [文件] --dry-run` | 显示将保存的连接、模型和宿主默认值。凭据和已有连接冲突在实际应用时核对 |
| 立即应用（可选） | `nola config apply [文件]` | 保存声明的连接和模型，并设置这台宿主的默认模型。省略路径时使用当前项目生效的模型目录 |
| 查看示例 | `nola config example` | 输出可编辑的 JSON 模板。把示例地址和模型 ID 换成实际值；有密钥的连接可使用 `api_key_env` 引用环境变量 |

**选文件的规则。** 启动先读取用户目录的 `.nola/config.jsonc`、`.nola/config.json`，再从最近的 Git 仓库根目录到当前项目逐层读取。每层依次读取 `.nola/config`、`nola`、`.nola/current_config`，每组都是 JSONC 在前、JSON 在后。仓库外只读取用户目录和当前项目。后层可以替换标量或整个模型目录，权限等集合沿用其各自的合并规则。只设置语言的文件不会取代前一层的模型目录。显式文件路径支持相对路径；`--project` 改变项目发现范围，显式相对路径从当前工作目录解析。

**保存后直接启动。** CLI 和 Web 宿主在启动时读取运行设置，并将生效文件的连接、模型与默认选择一次性保存。项目文件可以设置整台宿主的默认模型。默认选择必须引用同一文件内的连接和模型 ID。模型目录校验失败时会显示出错文件，已有默认模型仍可用于新对话。首次启动没有可用默认模型时，修正文件后重试。已有会话保留原模型。若整个文件无法解析，启动会停止并显示文件位置。

项目连接首次使用环境变量密钥时，请在用户配置中声明相同地址、协议和环境变量名；以后可以复用该连接已保存的凭据。

原有的 `nola model apply-config [文件]` 保留原来的 JSON 回执。省略路径时仍按用户目录中的 `config.json`、`config.jsonc` 二选一。新命令支持 `--json`，方便脚本读取结果。

## 对话操作

输入 `/help` 打开全部命令的列表，可以输入文字筛选。直接输入命令前缀时，用 ↑、↓ 浏览带说明的候选。Tab 将选中项填入输入栏，Enter 执行，Esc 收起并保留原文。进入 `/permissions` 后，用方向键或数字选择权限模式，按 Enter 应用，Esc 取消。

输入 `@` 后用 ↑、↓ 选专家或工作区文件。第一次按 Enter 将选中的名字或路径插入草稿，可以接着打字，再按 Enter 发送。Esc 收起候选并保留文字。浏览历史输入后，按 ↓ 回到末尾可找回原草稿和光标位置。

长文本粘贴到输入栏后会折叠为带字数的标记。等长的粘贴按编号区分，按方向键可以跨过整段，退格可以删除整段。发送时按草稿中的位置还原正文。

`/edit` 打开最近一条用户消息，`/edit <消息序号>` 打开指定消息。按 Enter 后在同一会话替换该条消息及后续回复。按 Esc 会取消编辑并保留原历史。编辑期间若其他客户端发了新消息，终端会提示重新打开。

输入 `!` 加命令可以直接在当前工作区运行它，例如 `!git status`。命令使用你自己的权限，不经过模型和沙箱。输出会附在下一条消息里，按 Esc 可以停止命令，停止后的输出不会附上。要发送以 `!` 开头的文字，请输入 `!!`。

按 Ctrl+R 搜索以前发过的消息，Enter 把选中的一条放进输入栏。输入栏为空时，连按两次 Esc 编辑上一条消息。终端窗口不在前台时，任务结束、等待批准或等待回答会发出系统通知；不支持通知的终端改为响铃。设置 `NOLA_NOTIFICATIONS=off` 可以关闭。

### 命令

终端、图形客户端和消息渠道共用一张[命令表](../../../crates/nola-types/src/commands.rs)，名字、说明和参数只在那里定义。每件事只有一个命令，以前的名字继续可用，但不再出现在菜单里：

| 命令 | 也可以输入 |
| --- | --- |
| `/new` | `/clear` |
| `/resume` | `/sessions`、`/use` |
| `/status` | `/config` |
| `/permissions` | `/allow` |
| `/experts` | `/agent` |
| `/goal` | `/goals` |
| `/tasks` | `/jobs` |
| `/checkpoints` | `/checkpoint` |
| `/rooms` | `/room` |
| `/lang` | `/language` |
| `/help` | `/commands`、`/command`、`/cmd` |
| `/exit` | `/quit` |

单独输入命令会显示当前状态或打开选择列表，后面加内容才会修改。例如 `/permissions` 打开权限模式列表，`/permissions cautious` 直接切换。必须带内容的命令（如 `/rename <标题>`）选中后先填入输入栏，其他命令选中后按 Enter 直接执行。

以下命令在终端和图形客户端里作用相同：

| 命令 | 作用 |
| --- | --- |
| `/review` | 审查未提交的改动。`/review base main` 审查当前分支，`/review commit <id>` 审查一次提交，也可以直接写要重点看的内容 |
| `/init` | 阅读项目并写出 `AGENTS.md` |
| `/fork [标题]` | 复制当前会话并打开副本 |
| `/rename <标题>` | 修改会话标题 |
| `/archive` | 归档当前会话 |
| `/memory [关键词]` | 查看或搜索记忆，`/memory save <内容>` 保存一条 |
| `/checkpoints [名称]` | 查看检查点，带名称时保存一个新的 |
| `/plan [任务]` | 先写计划再动手。`/plan show` 查看，`/plan approve` 批准并开始执行，`/plan off` 关闭 |
| `/goal [目标]` | 设定目标并持续完成。单独输入时列出已有目标 |

**回复中途被打断。** Nola 每隔几秒保存一次正在生成的回复。程序意外退出后重新打开，已经收到的部分仍在会话里，末尾会说明 Nola 在回复完成前关闭了。

## 项目说明文件

Nola 每次运行都会读取项目里的 `AGENTS.md`，修改后从下一条消息开始生效。

- 从 Git 仓库根目录到当前工作区，每层目录读取一个文件。同一目录依次查找 `AGENTS.override.md`、`AGENTS.md`、`CLAUDE.md`，用第一个有内容的。不在 Git 仓库里时只读取工作区目录。
- 个人规则写在用户目录的 `.nola/AGENTS.md`，对所有项目生效。
- 距离工作区近的文件优先于远的，你在对话里说的话优先于所有文件。这些文件不能改变权限。
- 一个项目的所有文件合计最多读取 32 KB，个人规则另有 32 KB。超出部分不会发送，模型会看到提示并可以自行读取原文件。
- 指向仓库外的链接不会读取。

子代理、目标、自动化和群聊使用同样的规则。`/status` 列出当前生效的文件，`nola run --no-tools` 不读取它们。

## 脚本和终端命令

```shell
nola review                          # 审查未提交的改动
nola review --base main "重点看并发"   # 审查当前分支
git diff | nola run "解释这些改动"      # 管道内容附在提示后面
nola run - < prompt.txt              # 从标准输入读取整条提示
nola sessions fork <id> "另一种做法"
nola mcp add docs --url https://example.com/mcp
nola mcp add files --env ROOT=/data -- npx some-mcp-server
nola doctor                          # 检查数据库、模型、连接、沙箱和 MCP
nola completion bash                 # 也支持 zsh 和 fish
```

`nola review` 默认只读：能读文件、运行只读的 Git 命令，不能修改文件。使用 `--permission-profile` 指定权限后以指定的为准。`nola run` 在任务未完成时返回非零退出码。

模型运行的命令没有终端，标准输入为空。需要回答问题的程序会立即失败，不会停下来等键盘输入。

提供宿主机服务与连接远端 Web 桥是两条独立命令路径。可用 `nola web --connect-host --help` 查看受信助手、Host 身份和令牌输入要求。 [连接宿主机的操作与边界](../../design/shared/HOST_CONNECTION_WORKFLOW.md)。

实现位于 [crates/nola-app](../../../crates/nola-app)，以单一 `nola` 二进制提供终端客户端、TUI、Agent Host、本地 HTTP/Web 服务与后台守护进程。

- [CLI 入口实现](../../../crates/nola-app/src/cli.rs)、[模型配置](../../architecture/模块/08-模型配置与调用/README.md)。
- [执行与恢复](../../architecture/模块/05-执行与恢复/README.md)、[权限与平台](../../architecture/模块/07-权限与平台/README.md)。
- 构建使用 `cargo build --locked -p nola-app --bin nola`；实际命令与交互按键以 `nola --help` 和终端帮助为准（支持 `--model` / `-m`、`--permission-profile`、`-y` / `--yes`、`nola mcp`、`nola memory`、`nola update`、`nola version`、`nola tui` 与 `nola web`）。

命令行子命令同样接受常见的别名，例如 `nola models`、`nola history`、`nola settings`、`nola bots`。`nola help <命令>` 会列出它的别名。

使用 `nola model --help`、`nola session --help` 或 `nola plugin --help` 可查看对应命令的用法。`nola version --json` 输出版本和构建号。`nola session delete <id> --json` 返回的 `deleted` 表示本次是否实际删除了会话，重复删除返回 `false`。

图像粘贴取决于终端/系统与模型能力。Goal、会话、后台作业和具体操作授权分别有自己的所有者，不靠自然语言关键词选择工具或授予权限。终端原型是布局示意，不添加命令。[验收范围](../../quality/VALIDATION_SCOPE.md)不会用浏览器原型关闭 CLI 的未测交互。


## 网页检索与代理 DNS

`web_search.limit` 决定返回和解析的结果数量。无可用正文证据的候选保留在完整诊断报告中，不提升为可引用的模型来源。

`web_fetch` 在每次连接和重定向前校验网址与解析地址，并固定已校验的公网地址。系统 DNS 若仅返回 `198.18.0.0/15` Fake-IP 别名，会通过固定的 Google Public DNS HTTPS 接口查询真实地址，再执行相同的公网校验；不会直接连接 Fake-IP、内网、回环或元数据地址。该恢复查询仅发送域名，不发送网页路径、查询参数或凭据，并关闭 EDNS 客户端子网信息。设置 `NOLA_WEB_FAKE_IP_RECOVERY=0` 可关闭公共解析恢复；失败提示会指引为代理配置真实 IP 解析或改用已连接浏览器。

## Pi 与 DeepSeek Harness 原生插件

在桌面 Host 上安装官方 Pi 或 DSH，并让 `pi` 或 `dsh` 在 PATH 中可用。DSH 的依赖管理需要其支持的 pnpm。以下示例分别使用本地 Pi 扩展目录和 DSH bundle 目录。

```shell
nola plugin pi install ./my-pi-extension
nola plugin pi list
nola plugin desktop-pages
nola plugin pi remove ./my-pi-extension

nola plugin dsh install ./my-dsh-bundle
nola plugin dsh list
nola plugin dsh remove my-dsh-bundle
```

Pi 也可传 `npm:@scope/package@version`，DSH 可传 `@scope/package@version`。DSH 移除时使用包在 `package.json` 中声明的名称。使用 `nola plugin desktop-pages` 查看 Host 已发现的页面。安装第三方代码后，插件按当前系统用户权限运行。[接入设计与验收](../../architecture/模块/11-Skill插件与MCP/HARNESS_PLUGINS.md)

## 从 GitHub 安装 Skill

可以直接在对话中让 Nola 搜索并安装 Skill，也可以在终端界面中使用 `/skills`。一个仓库含有多个 Skill 时，需要指定要安装的子目录。下例中的尖括号表示需要替换的内容。

```text
/skills                                       查看全部 Skill 和开关状态
/skills find <关键词>                          在 GitHub 上搜索公开仓库
/skills install <owner>/<repo> skills/<directory>
/skills install https://github.com/<owner>/<repo>/tree/<commit>/skills/<directory>
/skills off <Skill 名称>
/skills on <Skill 名称>
/skills remove <Skill 名称>
```

安装后，本机所有会话都能使用，与在应用的 Skill 页面安装相同。文件保存在 Nola 数据库旁的 Skill 目录中。再次安装同一地址会更新原来的 Skill。`remove` 只移除安装的 Skill；项目 `.nola/skills/` 中的 Skill 属于项目，Nola 自带的 Skill 只能关闭。

**安装内容。** 安装器下载 `SKILL.md`。如果同一目录有 `NOLA_MANIFEST.json`，还会下载其中 `files` 数组声明的相对路径，最多 16 项，每个文件上限 256 KiB。下载或校验任一声明文件失败会终止本次安装。使用提交 SHA 的链接可以复现同一份内容，分支链接会读取该分支当时的文件。

例如，附带检查脚本的 Skill 可以在清单中写入 `{"files":["scripts/check.sh"]}`。对于使用 `manifest.yaml`、跨目录引用或其他布局的仓库，应先获取完整资源，将 Skill 放到本地项目的 `.nola/skills/` 并保留它依赖的相对目录结构，再用 `/skills` 检查。脚本所需的软件、凭据和 MCP 服务需另外配置。
