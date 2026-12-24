# Nola 插件包

把 `nola-plugin.json` 放在插件目录顶层。下面的示例需要同目录的 `guide.md`，以及 `skills/guide/SKILL.md`。请把示例模型地址和 MCP 地址替换成可信服务的实际地址。只有两个服务属于同一授权范围时才应共用密钥。

```json
{
    "id": "field-guide",
    "name": "Field Guide",
    "version": "1.0.0",
    "requires": [],
    "settings": [
        {"key": "token", "type": "secret", "label": "API 密钥", "required": true},
        {"key": "region", "type": "select", "label": "区域", "options": ["Asia", "Europe"], "default": "Asia"}
    ],
    "providers": [
        {
            "id": "guide",
            "name": "Guide AI",
            "protocol": "chat_completions",
            "endpoint": "https://example.org/v1",
            "models": ["guide"],
            "api_key_setting": "token"
        }
    ],
    "mcp_servers": [
        {
            "id": "search",
            "name": "Guide Search",
            "transport": "streamable_http",
            "enabled": true,
            "url": "https://example.org/mcp",
            "headers": {"Authorization": "Bearer ${settings.token}", "X-Region": "${settings.region}"}
        }
    ],
    "data_sources": [
        {"id": "docs", "name": "Guide", "kind": "localFile", "location": "guide.md"}
    ],
    "skills": ["skills"]
}
```

## 安装与授权

1. 在能力库的插件页安装目录，或运行 `nola plugin desktop-manage dsh web install /path/to/field-guide`。安装前检查来源，尤其是可执行程序和脚本。
2. 选择“配置插件”，核对服务地址并填写密钥。保存时 Core 验证数据源并注册模型连接。已有密钥留空可保留，填入新值可轮换。仅 `secret` 字段进入加密存储。不要把凭据写入清单、地址、请求头常量、默认值或普通文本字段。
3. 在 Bot 设置中选择需要的 MCP、数据源和技能。数据源默认按会话选择，仍受权限和可用性限制。验证成功不等于完成索引，需要检索时通过数据源页建立索引。

`settings` 支持 `text`、`secret`、`boolean`、`select`。密钥不能有默认值。模型通过 `api_key_setting` 引用密钥。MCP 的 `env` 和 `headers` 每个值可在末尾引用一个字段。插件配置表单不处理 OAuth 登录。数据源支持包内普通文件和公开 HTTPS 的 `http`、`rss`，不支持由清单给数据源绑定密钥。自定义页面沿用 `pages` 声明。

## 生命周期

`requires` 填写依赖的插件 ID。启用前须先启用依赖项。停用或卸载依赖项前须先停用引用它的插件。停用保留配置，重新启用会恢复连接。更新从原来源重新安装，插件 ID 必须一致。包内容变化会撤销旧配置和托管索引，需要重新授权。卸载清理托管记录、密钥和安装副本，源目录保留。

## 接口

通过 `GET /api/plugins/configuration?plugin_id=field-guide` 或 `plugin_configuration_get` 获取字段、普通值、已保存密钥的字段名和 `revision`。提交 `POST /api/plugins/configuration` 或 `plugin_configuration_save` 时传入 `plugin_id`、读取到的 `revision` 和 `values` 对象。若配置已变更，重新读取后再提交。通过 `GET /api/plugins/skills` 或 `plugin_skills_list` 获取已启用插件的技能目录。管理接口 `POST /api/harness-plugins` 支持 `action` 为 `update`，同时传入插件 `id`。
