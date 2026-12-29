// SPDX-License-Identifier: AGPL-3.0-only
import type { DesktopStrings } from "./i18n";
import { DARK_THEME_TOKENS, LIGHT_THEME_TOKENS } from "./themeTokens.ts";

export function startupPageHtml(strings: DesktopStrings, mode: "starting" | "failed", detail = ""): string {
    const failed = mode === "failed";
    const title = failed ? strings.failedTitle : strings.startingTitle;
    const body = failed ? strings.failedBody : strings.startingBody;
    const safeDetail = detail.replace(/[&<>"']/g, (character) => ({
        "&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;", "'": "&#39;",
    })[character] ?? character);
    const diagnostic = safeDetail.trim() ? `<details><summary>${strings.technicalDetails}</summary><div class="detail" tabindex="0">${safeDetail}</div></details>` : "";
    const content = failed
        ? `<div class="actions">
            <button id="nola-open-logs">${strings.openLogs}</button>
            <button class="primary" id="nola-retry-host">${strings.retry}</button>
        </div><p role="status" id="nola-action-status"></p>${diagnostic}`
        : `<div class="pulse" aria-hidden="true"><i></i><i></i><i></i></div>`;
    return `<!doctype html><html data-appearance="auto"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:"><title>${title}</title><style>
        :root{color-scheme:light dark;font-family:"Segoe UI Variable","Segoe UI","Microsoft YaHei UI","PingFang SC","Noto Sans CJK SC",sans-serif;--canvas:${LIGHT_THEME_TOKENS.canvas};--surface:${LIGHT_THEME_TOKENS.surface};--card-surface:${LIGHT_THEME_TOKENS.surface};--card-border:${LIGHT_THEME_TOKENS.border};--card-shadow:none;--btn-bg:${LIGHT_THEME_TOKENS.surface};--btn-border:${LIGHT_THEME_TOKENS.border};--btn-hover-bg:${LIGHT_THEME_TOKENS.surfaceSubtle};--btn-hover-border:${LIGHT_THEME_TOKENS.outline};--ink:${LIGHT_THEME_TOKENS.ink};--muted:${LIGHT_THEME_TOKENS.inkSecondary};--border:${LIGHT_THEME_TOKENS.border};--outline:${LIGHT_THEME_TOKENS.outline};--accent:${LIGHT_THEME_TOKENS.accent};--on-accent:${LIGHT_THEME_TOKENS.onAccent};--accent-subtle:${LIGHT_THEME_TOKENS.accentSubtle};--panel:${LIGHT_THEME_TOKENS.surfaceSubtle};background:var(--canvas);color:var(--ink)}
        *{box-sizing:border-box}body{margin:0;min-height:100vh;display:grid;place-items:start center;padding-block:0 16px;background:var(--canvas);-webkit-font-smoothing:antialiased}
        /* The mark keeps one height on every startup page, so text that appears later only grows downwards. */
        main{--inset:0px;width:min(480px,calc(100vw - 40px));margin-top:calc(max(56px,30vh) - var(--inset));text-align:center}
        .startup-copy{min-width:0;overflow-wrap:anywhere}
        :lang(ko){word-break:keep-all}
        .card{--inset:33px;padding:32px;border:1px solid var(--card-border);border-radius:22px;background:var(--card-surface);box-shadow:var(--card-shadow)}
        .mark{width:48px;height:48px;margin:0 auto 24px;display:grid;place-items:center;border-radius:12px;background:var(--accent);color:var(--on-accent);font:italic 600 30px/1 Georgia,serif}
        h1{margin:0;font-size:1.3125rem;line-height:1.35;font-weight:600;letter-spacing:-.015em;text-wrap:balance;overflow-wrap:anywhere}p{margin:8px auto 0;max-width:40ch;color:var(--ink);font-size:.9375rem;line-height:1.55;text-wrap:pretty;text-autospace:normal}
        .pulse{display:flex;justify-content:center;gap:4px;margin:24px auto 0;color:var(--muted)}
        .pulse i{width:4px;height:4px;border-radius:50%;background:currentColor}
        .pulse i{animation:waiting 1.26s ease-in-out infinite}
        .pulse i:nth-child(2){animation-delay:.16s}
        .pulse i:nth-child(3){animation-delay:.32s}
        @keyframes waiting{0%,60%,100%{opacity:.5}30%{opacity:1;transform:translateY(-2px)}}
        details{margin-top:1rem;border-top:1px solid var(--border);text-align:start}
        summary{cursor:pointer;display:flex;align-items:center;justify-content:space-between;gap:1rem;width:100%;min-height:44px;color:var(--ink);font-weight:500;font-size:.9375rem}
        summary::after{content:"";margin-inline-end:4px;width:.45rem;height:.45rem;flex:none;border-right:1.5px solid;border-bottom:1.5px solid;transform:rotate(45deg);transition:transform 150ms ease}
        details[open] summary::after{transform:rotate(225deg)}
        .detail{max-height:min(28vh,220px);overflow:auto;padding:12px;border-radius:8px;background:var(--panel);color:var(--ink);font:.875rem/1.55 Consolas,monospace;font-variant-numeric:tabular-nums;white-space:pre-wrap;overflow-wrap:anywhere;text-align:start;scrollbar-width:thin;scrollbar-color:var(--border) transparent}
        .detail::-webkit-scrollbar{width:6px;height:6px}.detail::-webkit-scrollbar-track{background:transparent}.detail::-webkit-scrollbar-thumb{background:var(--border);border-radius:999px}.detail::-webkit-scrollbar-thumb:hover{background:var(--outline)}
        .actions{display:flex;justify-content:center;gap:8px;margin-top:24px;flex-wrap:wrap}button{min-height:44px;padding:10px 16px;border:1px solid var(--btn-border);border-radius:999px;background:var(--btn-bg);color:var(--ink);font:inherit;font-size:.9375rem;font-weight:600;cursor:pointer;-webkit-tap-highlight-color:transparent;transition:transform 100ms ease}button:enabled:active{transform:scale(.98)}button:disabled{cursor:progress}
        button.primary{border-color:var(--accent);background:var(--accent);color:var(--on-accent)}@media(hover:hover){button:not(.primary):hover{background:var(--btn-hover-bg);border-color:var(--btn-hover-border)}button.primary:hover{background:color-mix(in srgb,var(--accent) 88%,var(--canvas))}}button:not(.primary):active{background:var(--accent-subtle)}button.primary:active{background:color-mix(in srgb,var(--accent) 82%,var(--canvas))}button:focus-visible,summary:focus-visible,.detail:focus-visible{outline:2px solid var(--accent);outline-offset:3px}
        @media(prefers-color-scheme:dark){:root:not([data-appearance="light"]){--canvas:${DARK_THEME_TOKENS.canvas};--surface:${DARK_THEME_TOKENS.surface};--card-surface:${DARK_THEME_TOKENS.surface};--card-border:rgba(255,255,255,.09);--card-shadow:0 8px 24px rgba(0,0,0,.35);--btn-bg:rgba(255,255,255,.05);--btn-border:rgba(255,255,255,.10);--btn-hover-bg:rgba(255,255,255,.10);--btn-hover-border:rgba(255,255,255,.18);--ink:${DARK_THEME_TOKENS.ink};--muted:${DARK_THEME_TOKENS.inkSecondary};--border:${DARK_THEME_TOKENS.border};--outline:${DARK_THEME_TOKENS.outline};--accent:${DARK_THEME_TOKENS.accent};--on-accent:${DARK_THEME_TOKENS.onAccent};--accent-subtle:${DARK_THEME_TOKENS.accentSubtle};--panel:${DARK_THEME_TOKENS.surfaceSubtle}}}
        :root[data-appearance="dark"]{color-scheme:dark;--canvas:${DARK_THEME_TOKENS.canvas};--surface:${DARK_THEME_TOKENS.surface};--card-surface:${DARK_THEME_TOKENS.surface};--card-border:rgba(255,255,255,.09);--card-shadow:0 8px 24px rgba(0,0,0,.35);--btn-bg:rgba(255,255,255,.05);--btn-border:rgba(255,255,255,.10);--btn-hover-bg:rgba(255,255,255,.10);--btn-hover-border:rgba(255,255,255,.18);--ink:${DARK_THEME_TOKENS.ink};--muted:${DARK_THEME_TOKENS.inkSecondary};--border:${DARK_THEME_TOKENS.border};--outline:${DARK_THEME_TOKENS.outline};--accent:${DARK_THEME_TOKENS.accent};--on-accent:${DARK_THEME_TOKENS.onAccent};--accent-subtle:${DARK_THEME_TOKENS.accentSubtle};--panel:${DARK_THEME_TOKENS.surfaceSubtle}}
        :root[data-appearance="light"]{color-scheme:light}
        #nola-action-status{overflow-wrap:anywhere}#nola-action-status:empty{margin:0}
        @media(max-width:500px){.card{--inset:calc(clamp(16px,5vw,24px) + 1px);padding:clamp(16px,5vw,24px)}}
        @media(max-width:380px){.actions button{flex:1 1 100%}.actions{margin-top:16px}.card>.mark{margin-bottom:16px}}
        @media(forced-colors:active){.pulse i{background:CanvasText}button:focus-visible{outline-color:Highlight}.card,button{border:1px solid ButtonText}}
    </style></head><body><main class="${failed ? "card" : "starting"}"${failed ? "" : ' role="status"'}><div class="mark" aria-hidden="true">n</div><div class="startup-copy"><h1>${title}</h1><p>${body}</p>${content}</div></main></body></html>`;
}
