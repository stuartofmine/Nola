// SPDX-License-Identifier: Apache-2.0
// Real-browser Chrome CDP end-to-end test suite against a live `nola web` binary.
// Zero mocks: verifies real rendered DOM, fullscreen layout geometry, IME composition
// Enter guard, draft persistence across page reload, external agents Model Center cards,
// Settings agent preferences & live zh-Hans locale switching, mobile bottom-bar
// non-occlusion & zero horizontal overflow, and 0 uncaught runtime errors.

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '../../..');
const CHROME_BIN = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

function findNolaBin() {
    for (const rel of ['target/debug/nola', 'target/release/nola']) {
        const p = path.join(REPO_ROOT, rel);
        if (fs.existsSync(p)) return p;
    }
    throw new Error('Compiled nola binary not found in target/debug/nola or target/release/nola');
}

function getFreePort() {
    return new Promise((resolve, reject) => {
        const srv = net.createServer();
        srv.listen(0, '127.0.0.1', () => {
            const addr = srv.address();
            const port = typeof addr === 'object' && addr ? addr.port : 0;
            srv.close(() => resolve(port));
        });
        srv.on('error', reject);
    });
}

async function waitForHttp(url, timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
        try {
            const res = await fetch(url);
            if (res.ok) return res;
        } catch {
            // retry
        }
        await new Promise((r) => setTimeout(r, 120));
    }
    throw new Error(`Timed out waiting for ${url}`);
}

class CdpClient {
    constructor(ws) {
        this.ws = ws;
        this.nextId = 1;
        this.pending = new Map();
        this.exceptions = [];
        this.consoleErrors = [];
        ws.addEventListener('message', (ev) => {
            const msg = JSON.parse(String(ev.data));
            if (msg.id && this.pending.has(msg.id)) {
                const { resolve, reject } = this.pending.get(msg.id);
                this.pending.delete(msg.id);
                if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
                else resolve(msg.result);
                return;
            }
            if (msg.method === 'Runtime.exceptionThrown') {
                this.exceptions.push(msg.params?.exceptionDetails?.text || 'Runtime exception');
            } else if (msg.method === 'Runtime.consoleAPICalled' && msg.params?.type === 'error') {
                const text = (msg.params.args || []).map((a) => a.value ?? a.description ?? '').join(' ');
                this.consoleErrors.push(text);
            }
        });
    }

    static async connect(wsUrl) {
        const ws = new WebSocket(wsUrl);
        await new Promise((resolve, reject) => {
            ws.addEventListener('open', resolve, { once: true });
            ws.addEventListener('error', reject, { once: true });
        });
        const client = new CdpClient(ws);
        await client.send('Page.enable');
        await client.send('Runtime.enable');
        return client;
    }

    send(method, params = {}) {
        const id = this.nextId++;
        return new Promise((resolve, reject) => {
            this.pending.set(id, { resolve, reject });
            this.ws.send(JSON.stringify({ id, method, params }));
        });
    }

    async navigate(url) {
        await this.send('Page.navigate', { url });
        await new Promise((r) => setTimeout(r, 900));
    }

    async reload() {
        await this.send('Page.reload', { ignoreCache: false });
        await new Promise((r) => setTimeout(r, 900));
    }

    async evalJson(expression) {
        const res = await this.send('Runtime.evaluate', {
            expression,
            awaitPromise: true,
            returnByValue: true,
        });
        if (res.exceptionDetails) {
            throw new Error(`Eval error: ${res.exceptionDetails.text}`);
        }
        return res.result?.value;
    }

    async waitFor(expression, predicate, timeoutMs = 10000, intervalMs = 200) {
        const deadline = Date.now() + timeoutMs;
        let lastValue = null;
        while (Date.now() < deadline) {
            lastValue = await this.evalJson(expression);
            if (predicate(lastValue)) return lastValue;
            await new Promise((r) => setTimeout(r, intervalMs));
        }
        return lastValue;
    }

    close() {
        try {
            this.ws.close();
        } catch {
            // ignore
        }
    }
}

test('Real Chrome E2E against live nola web (chat IME & draft, model center, settings & locale, mobile layout)', async (t) => {
    if (!fs.existsSync(CHROME_BIN)) {
        t.skip('Google Chrome not installed');
        return;
    }

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-web-e2e-'));
    const dbPath = path.join(tmpDir, 'e2e.db');
    const wsDir = path.join(tmpDir, 'ws');
    const chromeProfile = path.join(tmpDir, 'chrome-profile');
    fs.mkdirSync(wsDir, { recursive: true });
    fs.mkdirSync(chromeProfile, { recursive: true });

    const webPort = await getFreePort();
    const cdpPort = await getFreePort();
    const baseUrl = `http://127.0.0.1:${webPort}`;

    const nolaProc = spawn(
        findNolaBin(),
        ['web', '--host', '127.0.0.1', '--port', String(webPort), '--web-root', path.join(REPO_ROOT, 'apps/web')],
        {
            env: {
                ...process.env,
                NOLA_DB_PATH: dbPath,
                NOLA_PROJECT_ROOT: wsDir,
                NOLA_CLI_PROJECT_ROOT: wsDir,
            },
            stdio: ['ignore', 'ignore', 'pipe'],
        },
    );

    const chromeProc = spawn(
        CHROME_BIN,
        [
            '--headless=new',
            '--disable-gpu',
            '--no-first-run',
            '--no-default-browser-check',
            `--user-data-dir=${chromeProfile}`,
            `--remote-debugging-port=${cdpPort}`,
            'about:blank',
        ],
        { stdio: ['ignore', 'ignore', 'ignore'] },
    );

    let cdp = null;
    try {
        await waitForHttp(`${baseUrl}/api/health`);
        const targetsRes = await waitForHttp(`http://127.0.0.1:${cdpPort}/json`);
        const targets = await targetsRes.json();
        const pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);

        // =========================================================================
        // 1. Desktop Fullscreen (1680x1000) Chat (/):
        //    - Composer renders with maxWidth >= 960px
        //    - IME composition Enter guard (isComposing: true, keyCode: 229)
        //    - Draft persistence across Page.reload
        // =========================================================================
        await cdp.send('Emulation.setDeviceMetricsOverride', {
            width: 1680,
            height: 1000,
            deviceScaleFactor: 1,
            mobile: false,
        });
        await cdp.navigate(`${baseUrl}/`);

        const chatMetrics = await cdp.waitFor(
            `(() => {
                const composer = document.querySelector('.composer-wrap');
                const textarea = document.querySelector('#chat-composer');
                const cs = composer ? getComputedStyle(composer) : null;
                return {
                    hasComposer: !!composer,
                    hasTextarea: !!textarea && !textarea.disabled,
                    composerMaxWidth: cs ? parseFloat(cs.maxWidth) : 0,
                    bodyTextLen: document.body.innerText.trim().length,
                };
            })()`,
            (v) => v && v.hasComposer && v.hasTextarea,
        );
        assert.equal(chatMetrics.hasComposer, true, 'Chat composer must render in real Chrome');
        assert.equal(chatMetrics.hasTextarea, true, 'Chat composer textarea must be ready for input');
        assert.ok(
            chatMetrics.composerMaxWidth >= 960,
            `Expected expanded desktop composer max-width >= 960px, got ${chatMetrics.composerMaxWidth}`,
        );

        // Type draft via real Chrome Input.insertText, then dispatch IME composing Enter.
        const draftSample = '测试 IME 组合输入与草稿持久化 draft-e2e-2026';
        await cdp.evalJson(`(() => {
            const ta = document.querySelector('#chat-composer');
            ta.focus();
            return document.activeElement === ta;
        })()`);
        await cdp.send('Input.insertText', { text: draftSample });

        const afterImeEnter = await cdp.evalJson(`(() => {
            const ta = document.querySelector('#chat-composer');
            const ev = new KeyboardEvent('keydown', {
                key: 'Enter',
                code: 'Enter',
                isComposing: true,
                bubbles: true,
                cancelable: true,
            });
            Object.defineProperty(ev, 'keyCode', { value: 229 });
            Object.defineProperty(ev, 'which', { value: 229 });
            ta.dispatchEvent(ev);
            return {
                value: ta.value,
                userBubbles: document.querySelectorAll('.msg.user, [data-role="user"]').length,
            };
        })()`);
        assert.equal(
            afterImeEnter.value,
            draftSample,
            'IME composition Enter (isComposing: true, keyCode: 229) must NOT clear or submit the composer text',
        );
        assert.equal(
            afterImeEnter.userBubbles,
            0,
            'IME composition Enter must NOT submit a user message bubble',
        );

        // Wait for debounced draft staging (200ms) / runtime sync (350ms), then reload and assert draft survives.
        await new Promise((r) => setTimeout(r, 600));
        await cdp.reload();

        const afterReload = await cdp.waitFor(
            `(() => {
                const ta = document.querySelector('#chat-composer');
                const storageKeys = Object.keys(localStorage).filter((k) => k.includes('draft'));
                const storageHasDraft = storageKeys.some((k) => (localStorage.getItem(k) || '').includes(${JSON.stringify(draftSample)}));
                return {
                    hasTextarea: !!ta && !ta.disabled,
                    value: ta ? ta.value : '',
                    storageHasDraft,
                };
            })()`,
            (v) => v && v.hasTextarea && (v.value === draftSample || v.storageHasDraft),
            8000,
        );
        assert.equal(
            afterReload.value,
            draftSample,
            `Expected draft to survive Page.reload in #chat-composer (got "${afterReload.value}", storageHasDraft=${afterReload.storageHasDraft})`,
        );

        // =========================================================================
        // 2. Desktop Model Center (/models & /models?tab=external):
        //    - .models-content maxWidth >= 1200px on both /models and /models?tab=external
        //    - All 4 supported external agents render in real DOM
        // =========================================================================
        await cdp.navigate(`${baseUrl}/models`);
        const baseModelsMetrics = await cdp.waitFor(
            `(() => {
                const content = document.querySelector('.models-content');
                const cs = content ? getComputedStyle(content) : null;
                return {
                    hasContent: !!content,
                    maxWidth: cs ? parseFloat(cs.maxWidth) : 0,
                    textLen: document.body.innerText.trim().length,
                };
            })()`,
            (v) => v && v.hasContent && v.maxWidth >= 1200,
        );
        assert.equal(baseModelsMetrics.hasContent, true, '/models must render .models-content');
        assert.ok(
            baseModelsMetrics.maxWidth >= 1200,
            `Expected /models .models-content max-width >= 1200px, got ${baseModelsMetrics.maxWidth}`,
        );

        await cdp.navigate(`${baseUrl}/models?tab=external`);
        const externalModelsMetrics = await cdp.waitFor(
            `(() => {
                const content = document.querySelector('.models-content');
                const cs = content ? getComputedStyle(content) : null;
                const text = document.body.innerText;
                return {
                    maxWidth: cs ? parseFloat(cs.maxWidth) : 0,
                    hasCodex: text.includes('Codex'),
                    hasClaude: text.includes('Claude Code'),
                    hasAntigravity: text.includes('Antigravity'),
                    hasOpenCode: text.includes('OpenCode'),
                };
            })()`,
            (v) => v && v.hasCodex && v.hasClaude && v.hasAntigravity && v.hasOpenCode,
            10000,
            250,
        );
        assert.ok(
            externalModelsMetrics.maxWidth >= 1200,
            `Expected expanded Model Center max-width >= 1200px, got ${externalModelsMetrics.maxWidth}`,
        );
        assert.equal(externalModelsMetrics.hasCodex, true, 'Model Center must render Codex card');
        assert.equal(externalModelsMetrics.hasClaude, true, 'Model Center must render Claude Code card');
        assert.equal(externalModelsMetrics.hasAntigravity, true, 'Model Center must render Antigravity card');
        assert.equal(externalModelsMetrics.hasOpenCode, true, 'Model Center must render OpenCode card');

        // =========================================================================
        // 3. Desktop Settings (/settings) + Agent Preferences + Live Locale Switch:
        //    - Send shortcut control in General panel
        //    - Agent preference controls (execution backend, reasoning, response style, auto-compact)
        //    - Live switch to zh-Hans updates rendered UI copy cleanly with 0 errors
        // =========================================================================
        await cdp.navigate(`${baseUrl}/settings`);
        const generalSettings = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector('#settings-panel-general, [data-workspace-id="settings-panel-general"]');
                if (!panel) return null;
                const selects = Array.from(panel.querySelectorAll('select'));
                const sendShortcut = selects.find((s) =>
                    Array.from(s.options).some((o) => o.value === 'enter') &&
                    Array.from(s.options).some((o) => o.value === 'mod_enter')
                );
                const langSelect = panel.querySelector('.language-preference select');
                return {
                    hasSendShortcut: !!sendShortcut,
                    hasLangSelect: !!langSelect,
                };
            })()`,
            (v) => v && v.hasSendShortcut && v.hasLangSelect,
        );
        assert.ok(generalSettings, 'General settings panel must render on /settings');
        assert.equal(generalSettings.hasSendShortcut, true, 'General settings must render send shortcut preference');
        assert.equal(generalSettings.hasLangSelect, true, 'General settings must render language preference select');

        // Switch to Agent tab and verify Agent preference controls (response style, auto-compact, etc.).
        await cdp.evalJson(`(() => {
            const tab = document.querySelector('#settings-tab-agent, [data-workspace-id="settings-tab-agent"]');
            if (tab) tab.click();
            return !!tab;
        })()`);

        const agentSettings = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector('#settings-panel-agent, [data-workspace-id="settings-panel-agent"]');
                if (!panel || panel.hidden) return null;
                const selects = Array.from(panel.querySelectorAll('select'));
                const hasBackend = selects.some((s) =>
                    Array.from(s.options).some((o) => o.value === 'codex') &&
                    Array.from(s.options).some((o) => o.value === 'antigravity')
                );
                const responseStyle = selects.find((s) =>
                    Array.from(s.options).some((o) => o.value === 'concise') &&
                    Array.from(s.options).some((o) => o.value === 'balanced') &&
                    Array.from(s.options).some((o) => o.value === 'detailed')
                );
                const autoCompact = selects.find((s) =>
                    Array.from(s.options).some((o) => o.value === '70') &&
                    Array.from(s.options).some((o) => o.value === '80') &&
                    Array.from(s.options).some((o) => o.value === '90')
                );
                return {
                    hasBackend,
                    hasResponseStyle: !!responseStyle,
                    hasAutoCompact: !!autoCompact,
                };
            })()`,
            (v) => v && v.hasBackend && v.hasResponseStyle && v.hasAutoCompact,
        );
        assert.ok(agentSettings, 'Agent settings panel must render when Agent tab is selected');
        assert.equal(agentSettings.hasBackend, true, 'Agent settings must render execution backend control');
        assert.equal(agentSettings.hasResponseStyle, true, 'Agent settings must render response style control');
        assert.equal(agentSettings.hasAutoCompact, true, 'Agent settings must render auto-compact threshold control');

        // Mutate response style & auto-compact and verify localStorage persistence.
        const persistedPrefs = await cdp.evalJson(`(() => {
            const panel = document.querySelector('#settings-panel-agent, [data-workspace-id="settings-panel-agent"]');
            const selects = Array.from(panel.querySelectorAll('select'));
            const responseStyle = selects.find((s) =>
                Array.from(s.options).some((o) => o.value === 'concise')
            );
            const autoCompact = selects.find((s) =>
                Array.from(s.options).some((o) => o.value === '85')
            );
            responseStyle.value = 'concise';
            responseStyle.dispatchEvent(new Event('change', { bubbles: true }));
            autoCompact.value = '85';
            autoCompact.dispatchEvent(new Event('change', { bubbles: true }));
            return JSON.parse(localStorage.getItem('nola.web.preferences.v1') || '{}');
        })()`);
        assert.equal(persistedPrefs.responseStyle, 'concise', 'Response style preference must persist to web preferences');
        assert.equal(persistedPrefs.autoCompactTriggerPercent, 85, 'Auto-compact threshold must persist to web preferences');

        // Switch back to General tab and perform live locale switch to zh-Hans.
        await cdp.evalJson(`(() => {
            const tab = document.querySelector('#settings-tab-general, [data-workspace-id="settings-tab-general"]');
            if (tab) tab.click();
            const langSelect = document.querySelector('.language-preference select');
            langSelect.value = 'zh-Hans';
            langSelect.dispatchEvent(new Event('change', { bubbles: true }));
            return true;
        })()`);

        const zhLocaleState = await cdp.waitFor(
            `(() => {
                const heading = document.querySelector('#settings-mobile-title, [data-workspace-id="settings-mobile-title"]')?.textContent?.trim() || '';
                const body = document.body.innerText;
                return {
                    heading,
                    docLang: document.documentElement.lang,
                    hasChineseUi: /[\u4e00-\u9fff]/.test(heading) && body.includes('设置'),
                };
            })()`,
            (v) => v && v.hasChineseUi,
            5000,
        );
        assert.equal(
            zhLocaleState.hasChineseUi,
            true,
            `Expected zh-Hans Chinese UI copy after live locale switch (heading="${zhLocaleState.heading}", docLang="${zhLocaleState.docLang}")`,
        );

        // =========================================================================
        // 4. Mobile Viewport (390x844):
        //    - Zero horizontal overflow (scrollWidth <= innerWidth + 2)
        //    - .mobile-primary-navigation visible
        //    - Scrolling to bottom keeps last content card above floating nav
        //      on BOTH /settings and /models (plus /models?tab=external)
        // =========================================================================
        await cdp.send('Emulation.setDeviceMetricsOverride', {
            width: 390,
            height: 844,
            deviceScaleFactor: 2,
            mobile: true,
        });

        async function verifyMobileViewportLayout(routePath, extraWaitSelector = null) {
            await cdp.navigate(`${baseUrl}${routePath}`);
            if (extraWaitSelector) {
                await cdp.waitFor(
                    `!!document.querySelector(${JSON.stringify(extraWaitSelector)})`,
                    (v) => v === true,
                    8000,
                );
            }
            const layout = await cdp.evalJson(`(async () => {
                const scroller = document.scrollingElement || document.documentElement;
                let prevHeight = -1;
                for (let i = 0; i < 6; i++) {
                    const h = scroller.scrollHeight;
                    if (h === prevHeight) break;
                    prevHeight = h;
                    await new Promise((r) => setTimeout(r, 150));
                }
                window.scrollTo({ top: scroller.scrollHeight, behavior: 'instant' });
                scroller.scrollTop = scroller.scrollHeight;
                await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
                // Re-scroll once more in case layout settled during the frame.
                scroller.scrollTop = scroller.scrollHeight;
                const nav = document.querySelector('.mobile-primary-navigation');
                const navRect = nav ? nav.getBoundingClientRect() : null;
                const candidates = Array.from(
                    document.querySelectorAll('main .card, main section, main article, main .settings-overview')
                ).filter((el) => {
                    if (typeof el.checkVisibility === 'function' && !el.checkVisibility()) return false;
                    if (el.closest('dialog:not([open]), details:not([open]), [hidden], [aria-hidden="true"]')) return false;
                    const r = el.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return false;
                    const cs = getComputedStyle(el);
                    if (cs.visibility === 'hidden' || cs.display === 'none') return false;
                    return true;
                });
                let maxBottom = 0;
                let maxTag = '';
                for (const el of candidates) {
                    const r = el.getBoundingClientRect();
                    if (r.bottom > maxBottom) {
                        maxBottom = r.bottom;
                        maxTag = el.tagName + '.' + (el.className || '');
                    }
                }
                return {
                    scrollWidth: document.documentElement.scrollWidth,
                    innerWidth: window.innerWidth,
                    innerHeight: window.innerHeight,
                    scrollY: window.scrollY,
                    scrollHeight: scroller.scrollHeight,
                    hasNav: !!navRect && navRect.height > 0,
                    navTop: navRect ? navRect.top : 0,
                    lastBottom: maxBottom,
                    maxTag,
                    candidateCount: candidates.length,
                };
            })()`);

            assert.ok(
                layout.scrollWidth <= layout.innerWidth + 2,
                `${routePath} on 390x844 has horizontal overflow (scrollWidth=${layout.scrollWidth}, innerWidth=${layout.innerWidth})`,
            );
            assert.equal(
                layout.hasNav,
                true,
                `${routePath}: mobile floating bottom bar (.mobile-primary-navigation) must render on 390px viewport`,
            );
            assert.ok(
                layout.candidateCount > 0,
                `${routePath}: expected visible content cards/sections on mobile viewport`,
            );
            assert.ok(
                layout.lastBottom <= layout.navTop + 4,
                `${routePath}: bottom floating bar occludes last content card (lastBottom=${layout.lastBottom}, navTop=${layout.navTop}, maxTag=${layout.maxTag}, scrollY=${layout.scrollY}, scrollHeight=${layout.scrollHeight}, innerHeight=${layout.innerHeight})`,
            );
        }

        await verifyMobileViewportLayout('/settings');
        await verifyMobileViewportLayout('/models');
        await verifyMobileViewportLayout('/models?tab=external', '.external-agent-card:not(.skeleton-card)');

        // =========================================================================
        // 5. Zero uncaught Runtime.exceptionThrown across the entire session
        // =========================================================================
        assert.deepEqual(cdp.exceptions, [], `Uncaught runtime exceptions in Chrome: ${cdp.exceptions.join('; ')}`);
    } finally {
        if (cdp) cdp.close();
        nolaProc.kill('SIGKILL');
        chromeProc.kill('SIGKILL');
        try {
            fs.rmSync(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
        } catch {
            // Chrome helper processes may still be flushing profile files briefly after SIGKILL.
        }
    }
});
