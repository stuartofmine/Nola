# Nola 文档

公开文档按**用途**与**平台**组织。设计合同说明应有行为，源码映射说明当前接线，验收范围说明实际测过什么；三者不能互相替代。

| 用途 | 入口 | 内容 |
| --- | --- | --- |
| 多语言 README | [English](../README.md) · [简体中文](../README.zh-CN.md) · [繁體中文](i18n/README.zh-TW.md) · [日本語](i18n/README.ja.md) · [한국어](i18n/README.ko.md) · [Deutsch](i18n/README.de.md) · [Español](i18n/README.es.md) · [Français](i18n/README.fr.md) · [Русский](i18n/README.ru.md) | 9 语种项目首页、5 支王牌功能实录视频/GIF、快速上手与 5 端源码编译指南 |
| 开始使用 | [中文用户指南](guide/README.md) · [English user guide](guide/README.en.md) | 模型设置、手机连接 Host、浏览器与 Mac 电脑操作、审批和故障排查 |
| 软件架构 | [中文](architecture/README.md) · [English](architecture/README.en.md) | 总体设计、所有权、接口、15 个模块与恢复契约 |
| 跨平台设计 | [设计目录](design/README.md) | 视觉系统、输入、消息、检查器、权限、宿主机、主题与动效 |
| 平台接入 | [平台目录](platforms/README.md) | macOS、iOS/iPadOS、Android、Web、Windows、CLI，以及 Apple 共用设计 |
| 开发与构建 | [工程入口](engineering/README.md) | 环境、测试配置、构建缓存与跨语言规范 |
| 验收与质量 | [质量入口](quality/README.md) | 证据分层、真实 Host 长任务与原型回放的范围和限制 |
| 设计提案 (RFC) | [RFC-001 异构验收运行时](rfc-001-heterogeneous-verify-runtime.md) · [RFC-002 分布式中继与混合传输](rfc-002-distributed-relay-hybrid-transport.md) | 跨平台异构编译验收运行时与公开发行版分布式中继架构设计 |

2.0.0 是受支持基线，SQLite 数据库格式为 2，各接口单独标识版本；未知格式拒绝且不自动删除或重建数据。外部标准协议沿用自身版本。详见[版本兼容策略](architecture/总体设计/VERSION_COMPATIBILITY.md)。

## 本地工作记录

`Doc/当前任务/` 与 `Doc/历史任务/` 只保留在维护者本机，已停止 Git 跟踪；不作为公开文档依赖。公开文档不链接这些未分发文件。已落地的长期契约放入架构或设计，公开验收范围放入 quality，任务流水与原始历史仍留本地。

新增文档按上述用途归类；平台特有内容进入对应平台目录，共享规则只维护一份。`docs/design/prototype/BUSINESS-SCENARIOS.json` 是原型场景清单，不是生产执行或授权目录。不要在此提交凭据、数据库、日志、临时截图、构建缓存或任务历史。

检查入口：`python3 scripts/check_docs.py`。
