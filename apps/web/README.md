> **发布兼容约束：Nola 2.0.0（v2 精简 8-crate 架构）是受支持基线，SQLite `user_version = 2`，单一二进制 `nola` 与统一 FFI 库 `nola-app`；不保留 v1 开发格式兼容或静默转换。从 2.0.0 起维护已发布接口与数据兼容，破坏性变更须有版本协商与升级说明；数据库迁移须可验证、可回滚并保护原始数据。未知或旧版 v1 格式明确拒绝，不得自动删除、重建或静默改写用户数据。外部服务标准协议沿用其自身版本。**

# Nola Web Assets

`apps/web/` contains the Web UI assets served by the Rust `nola` Web Host. The
runtime backend lives under `crates/nola-app/src/web_server/`; there is no Flask
Web backend in this directory anymore.

Start the normal development stack from the repository root:

```bash
./dev.sh
```

Or build and run the Rust Web Host from the repository root:

```bash
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run check
npm --prefix apps/web/frontend run build
cargo run --locked -p nola-app --bin nola -- web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

The Web UI uses Svelte 5 + TypeScript + Vite. All workspace pages (`/chat`,
`/models`, `/model-test`, `/capabilities`, `/results`, `/dashboard`, `/data-sources`,
`/settings`, `/scheduled-actions`) and `/login` serve the compiled Svelte shell.
`frontend/src/lib/pageRoutes.ts` selects explicit, lazy-loaded page components;
URL input never becomes a dynamic module path. These routes do not render or
fall back to the old templates. `frontend/` owns UI source and tests; generated assets in
`app/static/ui/` are not committed. The Rust host still owns authentication,
CSRF verification, APIs, permissions, and durable state.

The login page posts to the existing `/api/web/login` endpoint. Anonymous clients
can fetch `/ui/assets/` via GET/HEAD to load the login UI; that exception does not
grant access to workspace pages or APIs. Build the frontend before launching the
Rust host; missing assets produce an explicit 503 instead of a legacy-page fallback.

Use `cd apps/web/frontend && npm run dev` for UI development (API requests proxy to
the Rust host on port 5001). Production and LAN serving use the Rust host and
same-origin assets; a Node server is not needed in production.

Source migration is not runtime acceptance: an existing `app/static/ui/` build
may predate the source changes. The final verification must rebuild the frontend
and Rust host together, then exercise authentication, navigation, chat streaming,
permission decisions, reconnect/recovery and persisted conversation cache usage
through the served application. Old template tests do not verify Svelte behavior.

## Structure

```text
web/
├── frontend/               # Svelte pages, components, typed API projections and tests
├── app/static/ui/          # Generated Vite single-entry shell and assets (not committed)
├── app/static/             # Shared runtime assets (icons, Mermaid bundle, SSE frame decoder)
├── app/locales/            # Shared localization catalog
├── tests/                  # Web localization, Playwright helper and real-host integration tests
├── native_browser/         # Chrome extension + native messaging host
└── native_app/             # Desktop/computer-use native host
```

## Backend Ownership

Add or change Web API behavior in Rust, not Python:

- Rust Web backend: `crates/nola-app/src/web_server/`
- CLI command/config entrypoint: `crates/nola-app/src/config.rs`, `crates/nola-app/src/main.rs`
- Web UI: `apps/web/frontend/`; generated output: `apps/web/app/static/ui/`

The Rust backend serves the Svelte build and implements the `/api/*`
surface for chat, agent streaming, conversations, context reports, scheduled
actions, run results, settings, native host bridges, and mobile clients.

## Native Hosts

The Chrome and desktop native hosts remain Python scripts because they are
installed as OS/browser native messaging helpers.

```bash
cd apps/web/native_browser
./install_host.sh --server-url http://127.0.0.1:5001

cd ../native_app
./install_host.sh --server-url http://127.0.0.1:5001
```
