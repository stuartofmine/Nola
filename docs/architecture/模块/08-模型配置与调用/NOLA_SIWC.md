> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../总体设计/VERSION_COMPATIBILITY.md)

# 使用 ChatGPT 登录

状态：2027-01-01 按当前源码重写。自动化测试使用本机的替身服务；真实 ChatGPT 账户的完整登录需要人工验收。

Nola 可以使用用户自己的 ChatGPT Plus 或 Pro 计划。登录遵循 OpenAI 公开的[开源应用流程](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)和[条款](https://openai.com/policies/sign-in-with-chatgpt-terms/)：Nola 以自己的名字注册，不读取其他应用的登录信息，也不使用其他应用的身份。

## 一套实现

| 位置 | 职责 |
| --- | --- |
| `crates/nola-app/src/model_control/chatgpt_sign_in.rs` | 登录地址、回调、换取和刷新令牌、撤销、模型目录、身份校验。所有客户端共用 |
| `crates/nola-app/src/model_control/chatgpt_plan.rs` | Web、Windows、iPhone、Android 和 CLI 使用的账户状态与模型路线 |
| `crates/nola-app/src/cli/model_siwc.rs` | Mac 应用使用的 JSONL 桥：同一套登录，加上 Mac 的账户列表 |
| `crates/nola-llm/src/siwc.rs` | 计划模型的请求格式 |

## 登录

1. Core 在 `127.0.0.1` 的任意空闲端口等待回调，生成 `state`、`nonce` 和 PKCE，然后给出 `https://auth.openai.com/api/accounts/authorize` 地址。首次登录使用 `client_id=dynamic_agent_client` 和 `agent_name_hint=Nola`。
2. 用户在系统浏览器中同意。回调带回 OpenAI 为这台设备上的 Nola 签发的 client ID，以后的请求都使用它。
3. `state` 不对的回调返回 400，并且不影响正在进行的登录；拒绝授权不会换取令牌。
4. Core 换取令牌，校验 ID token 的签名、签发者、受众、有效期和 `nonce`，并确认授予了使用计划的权限。重新登录同一账户时，账户不一致会被拒绝。
5. 同一邮箱再次登录会保留原来的连接 ID，已保存的模型选择继续有效。

令牌只保存在本机加密的凭据库中，不进入日志、界面、会话数据，也不会发给配对设备。

## 使用与刷新

- 模型目录来自 `GET https://api.openai.com/v1/models`，只显示 `visibility` 为 `list` 的模型。
- 推理使用 `POST https://api.openai.com/v1/responses`，固定 `stream: true`、`store: false`，每次发送完整历史。不发送计划不支持的字段，例如 `max_output_tokens`、`temperature` 和 `previous_response_id`。
- Nola 的工具放在 `nola` 命名空间中。返回未知命名空间或未知工具时拒绝执行；执行权限仍由 Core 决定。
- 每次请求前检查令牌。长任务中令牌快到期时会先刷新，任务不中断。刷新失败时提示重新登录，不会换用其他账户或按量计费的 API key。
- 请求使用 `User-Agent: Nola`。

## 退出

退出时先撤销远端令牌，再删除本机令牌。撤销没有得到确认时，本机令牌仍会删除，界面会提示用户到 ChatGPT 设置中检查。

## 旧版本的登录

Nola 0.1.9 及更早版本使用 Codex CLI 的 client 登录。已有的这类登录可以继续使用到下一次登录；新的登录一律使用上面的流程，旧身份不再用于新的授权。

## 验收

`crates/nola-app/tests/real_runtime_e2e/chatgpt_sign_in.rs` 启动真实的 `nola web` 和 Mac 桥，连接本机替身服务，检查：地址参数、错误的 `state`、签名校验、模型选择保持有效、工具往返、任务中途刷新令牌、请求中没有其他应用的名字、退出时撤销。替身服务只在调试构建中可用。
