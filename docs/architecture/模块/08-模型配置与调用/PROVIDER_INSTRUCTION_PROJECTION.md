> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../总体设计/VERSION_COMPATIBILITY.md)

# Provider 指令投影与缓存断点

状态：2027-01-01 按当前源码重写。说明请求怎样组成、缓存断点放在哪里；不代表真实服务的缓存命中率。

## 请求的组成

Core 每一步都从同一份数据编译请求，协议适配器只负责转换成各家的线路格式，不改变授权，也不推断用户意图。

| 部分 | 内容 | 是否稳定 |
| --- | --- | --- |
| `frozen_system_prefix` | 规则、Bot 身份、项目说明等 | 整轮不变；压缩或 Bot 资料变化时才刷新 |
| `prefix_stable_tools` | 本轮可用的工具 | 整轮不变，顺序固定 |
| `history` | 消息、工具调用与结果 | 只在末尾追加；压缩时才改写 |
| `ephemeral_tail_reminders` | 当前步骤的提醒，例如联网已关闭、预算将尽 | 每一步都可能不同，只放在请求末尾 |

不稳定的内容永远放在末尾，前面的内容就能逐字节保持一致，服务端缓存才有机会命中。提醒以 `<runtime_reminder>` 包裹，使用 user 角色传输：它们是 Nola 的数据，不是用户的新要求，也不写进会话历史。工具结果、网页和文件内容同样只是数据，不会变成系统指令。

## 各协议

| 协议 | 稳定前缀 | 末尾提醒 | 缓存 |
| --- | --- | --- | --- |
| Chat Completions | 第一条 system 消息 | 末尾的 user 消息 | 服务端自动 |
| Responses、ChatGPT 计划 | `instructions` | 末尾的 user 输入 | 服务端自动；可用时带 `prompt_cache_key` |
| Anthropic | `system` 文本块 | 并入末尾的 user 消息 | 显式断点，见下节 |

## Anthropic 断点

`crates/nola-llm/src/anthropic.rs` 每个请求最多设置三个断点，少于接口允许的四个：

1. 最后一个 `system` 文本块。
2. 历史中最后一条 user 消息里最后一个可缓存的块（文本、工具结果、图片或文件）。断点在追加末尾提醒**之前**放好，提醒变化不会让历史缓存失效。没有这样的消息时，才放到最终请求的最后一条 user 消息上。
3. 最后一个工具定义。

默认使用 5 分钟有效期。模型配置打开 `anthropic_cache_ttl_1h` 后，三个断点都使用 1 小时有效期。

断点规则来自公开文档 [Prompt caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)：缓存只在断点处写入；读取时最多向前查找 20 个块。因此每一步都把断点移到历史末尾。

## 验收

缓存是否命中只看服务返回的 usage（`cache_read` / `cache_creation`）。没有返回时记为未知，不显示成零。请求前缀相同只说明具备命中条件，不能当作已经命中。
