---
name: nola-plugin-builder
description: Build, configure, update and verify Nola plugin bundles. Use when the user wants to extend Nola itself.
---

# Build and verify a Nola plugin

Start from the user's workflow. Inspect existing plugins and the target service's actual protocol, credentials and permissions. Pick only the capabilities the workflow needs. A provider supplies models, MCP exposes tools, a data source supplies searchable content, a skill teaches a procedure, and a page supplies an interactive view. Use Core's generated configuration form for settings.

## Create the source package

Keep source in `<workspace>/plugin-src/<id>/`. Core owns the installed copy in `.nola/plugins/`. Use a stable lowercase kebab-case ID and preserve it on updates. Use regular files and relative paths within the package. Exclude symlinks, private files, dependency caches and credentials. Core staging limits are 8,192 files, 32 MiB per file and 256 MiB total.

This example needs `guide.txt` and `skills/guide-lookup/SKILL.md` beside the root `nola-plugin.json`. Replace the example endpoints and model with verified service values before live use. Share a token only when both destinations are authorized for that credential.

```json
{
    "id": "guide",
    "name": "Guide",
    "version": "1.0.0",
    "enabled": true,
    "requires": [],
    "settings": [
        {"key": "token", "type": "secret", "label": "API token", "required": true},
        {"key": "region", "type": "select", "label": "Region", "options": ["EU", "US"], "default": "EU"}
    ],
    "providers": [{
        "id": "ai", "name": "Guide AI", "protocol": "chat_completions",
        "endpoint": "https://example.org/v1", "api_key_setting": "token", "models": ["guide"]
    }],
    "mcp_servers": [{
        "id": "guide", "name": "Guide Search", "enabled": true,
        "transport": "streamable_http", "url": "https://example.org/mcp",
        "headers": {"Authorization": "Bearer ${settings.token}", "X-Region": "${settings.region}"}
    }],
    "data_sources": [{"id": "docs", "name": "Guide", "kind": "localFile", "location": "guide.txt"}],
    "skills": ["skills"]
}
```

- `requires` lists enabled plugin IDs. Check for missing dependencies and cycles. Keep local contribution IDs stable. Core prefixes provider, MCP and source IDs with `plugin:<id>:`.
- Settings support `text`, `boolean`, `select` and `secret`. Use unique keys, meaningful labels in the user's language and typed defaults for ordinary values. Never set secret defaults or place credentials in source, URLs, chat, commands, logs or plugin storage.
- For models choose `chat_completions`, `responses`, `anthropic` or `gemini`. Verify provider schemas and active identifiers against current official docs, declare only verified capabilities, keep credentials isolated to authorized origins, and use either `api_key_setting` or `api_key_env`. Prefer HTTPS.
- For MCP use `streamable_http`, `server_sent_events` or `stdio`. Each header or environment value can end with one `${settings.key}` reference. For stdio use an executable and separate arguments, e.g. `"command":"node","args":["${PLUGIN_ROOT}/server.mjs"]`. Declare runtime dependencies. Inspect `GET /api/runtime/environments` or `runtime_environments_list` and use `runtime_plugin_env_ensure` if needed. Core supplies a plugin_dedicated environment. Leave unrelated global runtime policies unchanged.
- Sources support packaged `localFile` and public HTTPS `http` or `rss`. Source URLs cannot bind secret settings. For authenticated operations use a suitable MCP implementation. Saving validates the source. Verify indexing and retrieval separately.
- Give each bundled skill a unique name, concise description in YAML front matter and concrete instructions. Use `pages` only for a dedicated UI. Declare id, title, render_mode and a relative entry for HTML or A2UI, or a loopback service for local_service. Add hooks only when requested and review their permissions.

## Install, configure and verify

1. Use an isolated workspace, database and vault for tests. Inspect the package before execution. Call `plugin_manage` with `{"action":"install","source":"<absolute source directory>","runtime":"nola","profile":"native"}`. Registration alone does not install the bundle.
2. Call `plugin_manage` with `{"action":"test","id":"guide"}` or use `plugin_test`. Check ok, errors, warnings, providers, pages and skills. This check alone cannot establish live connectivity.
3. Inspect `plugin_configuration_get` or `GET /api/plugins/configuration?plugin_id=guide`. Review endpoints, MCP targets, sources and required fields. Have the user authorize via Configure plugin. Trusted clients submit plugin_id, the latest revision and values to `plugin_configuration_save` or `POST /api/plugins/configuration`. On conflict reload before editing. A blank saved secret retains its value. Verify stored field names and absence of plaintext.
4. Check `plugin_model_providers_list` or `GET /api/plugins/model-providers`. Saving configuration registers bound providers. Only for separately activated providers without api_key_setting use `plugin_model_provider_activate` or `POST /api/plugins/model-providers/activate` with plugin_id and provider_id. Verify `GET /api/model-connections` and `GET /api/model-profiles`. Avoid duplicate standalone connections.
5. Verify `plugin_skills_list`, `plugin_page_read` and `bot_capability_catalog` as applicable. On an isolated Bot select the intended MCP, sources and skills independently. Check a real permitted read, source retrieval, skill load and model request as appropriate. Verify exclusions with a second Bot. Respect consent and network policy.
6. Exercise disable, re-enable, update and removal on the test copy. Check dependent plugins block removal, unrelated connections survive, identical updates preserve grants, changed contents require fresh configuration, and removal leaves source files intact. Use the plugin manager or `POST /api/harness-plugins` with action and id for lifecycle operations.
7. Report source paths, capabilities, required authorization, verified operations and outstanding checks in the user's language. Clearly distinguish successful installation from live service verification.
