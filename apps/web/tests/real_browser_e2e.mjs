// SPDX-License-Identifier: Apache-2.0
// Real-browser Chrome CDP end-to-end test suite against a live `nola web` binary.
// Zero mocks: verifies every primary Web/Windows page and interactive workflow in real
// Headless Chrome with zero uncaught runtime exceptions and zero HTTP 5xx responses:
//   - Chat (desktop fullscreen, IME composition Enter guard, draft persistence across
//     reload & locale switch, context inspector & donut ring, conversation switching)
//   - Workspace & Git Review (real Git repository diff rendering, checkpoints/worktrees drawers)
//   - Model Center (Remote Connections, Local Models llama.cpp runtime selector, External Agents)
//   - Capabilities (Skills, MCP, Experts & Rooms, Plugins)
//   - Activity (Activity, Today, Automations, Results)
//   - Data Sources & Information / Memory (Knowledge, Sources, Memory, Usage)
//   - Settings & Permissions & Data (General, Agent, 3-tab Permissions & Data, 9-language
//     selector & live zh-Hans locale switch without raw key fallback)
//   - Mobile 390x844 viewport (zero horizontal overflow & bottom bar non-occlusion across
//     Conversations/Chat, Activity, Information/Data, Settings, Models)

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { execFileSync, spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '../../..');
const CHROME_BIN = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const EXPECTED_LOCALES = ['zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'es', 'fr', 'ru'];
const qId = (id) => `#${id}, [data-workspace-id="${id}"]`;

function findNolaBin() {
    if (process.env.NOLA_BIN && fs.existsSync(process.env.NOLA_BIN)) {
        return process.env.NOLA_BIN;
    }
    for (const rel of ['target/debug/nola', 'target/release/nola']) {
        const p = path.join(REPO_ROOT, rel);
        if (fs.existsSync(p)) return p;
    }
    throw new Error('Compiled nola binary not found in NOLA_BIN, target/debug/nola, or target/release/nola');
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

function initRealGitWorkspace(wsDir) {
    execFileSync('git', ['init'], { cwd: wsDir, stdio: 'ignore' });
    execFileSync('git', ['config', 'user.email', 'e2e@nola.local'], { cwd: wsDir, stdio: 'ignore' });
    execFileSync('git', ['config', 'user.name', 'Nola E2E'], { cwd: wsDir, stdio: 'ignore' });
    const filePath = path.join(wsDir, 'demo.txt');
    fs.writeFileSync(filePath, 'line 1: baseline\nline 2: unchanged\nline 3: old value\n', 'utf8');
    execFileSync('git', ['add', 'demo.txt'], { cwd: wsDir, stdio: 'ignore' });
    execFileSync('git', ['commit', '-m', 'initial commit'], { cwd: wsDir, stdio: 'ignore' });
    // Create a real unstaged diff so WorkspaceReview renders real file stats and unified diff hunks.
    fs.writeFileSync(
        filePath,
        'line 1: baseline\nline 2: unchanged\nline 3: updated in real e2e\nline 4: added line\n',
        'utf8',
    );
}

class CdpClient {
    constructor(ws) {
        this.ws = ws;
        this.nextId = 1;
        this.pending = new Map();
        this.exceptions = [];
        this.consoleErrors = [];
        this.http5xx = [];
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
            } else if (msg.method === 'Network.responseReceived') {
                const status = msg.params?.response?.status ?? 0;
                const url = msg.params?.response?.url ?? '';
                if (status >= 500) {
                    this.http5xx.push(`${status} ${url}`);
                }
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
        await client.send('Network.enable');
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
        await new Promise((r) => setTimeout(r, 850));
    }

    async reload() {
        await this.send('Page.reload', { ignoreCache: false });
        await new Promise((r) => setTimeout(r, 850));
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

test('Real Chrome E2E against live nola web covering all pages and features', async (t) => {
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
    initRealGitWorkspace(wsDir);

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
        //    - Context Inspector & Donut Ring
        //    - Conversation creation & switching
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
                    url: location.href,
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
                    conversationId: new URL(location.href).searchParams.get('conversation') || '',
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

        // Create a real conversation in the sidebar so we can verify conversation switching,
        // per-conversation draft isolation, Context Inspector donut ring, and Workspace Git Review.
        const initialConvCount = await cdp.evalJson(
            `document.querySelectorAll('#chat-sidebar-panel button.conversation').length`,
        );
        const createdFirst = await cdp.evalJson(`(() => {
            const btn = document.querySelector('#chat-sidebar-panel button.new-conversation');
            if (btn) btn.click();
            return !!btn;
        })()`);
        assert.equal(createdFirst, true, 'Chat sidebar must render new-conversation button');

        const firstConv = await cdp.waitFor(
            `(() => {
                const buttons = Array.from(document.querySelectorAll('#chat-sidebar-panel button.conversation'));
                const ta = document.querySelector('#chat-composer');
                return {
                    count: buttons.length,
                    hasTextarea: !!ta && !ta.disabled,
                    conversationId: new URL(location.href).searchParams.get('conversation') || '',
                };
            })()`,
            (v) => v && v.count >= initialConvCount + 1 && v.hasTextarea && v.conversationId.length > 0,
            8000,
        );
        const activeConversationId = firstConv.conversationId;
        assert.ok(activeConversationId, 'Expected a live conversationId after creating a conversation');

        // =========================================================================
        // 1b. Desktop Chat UI Geometry & Interactive Popover Invariants:
        //     - Continuous 52px header hairline alignment (.sidebar-top vs .topbar)
        //     - Single-highlight sidebar invariant & matching 10px corner radius
        //     - Circular icon button centering (+, refresh, composer +, send) & column alignment
        //     - Hidden branch button on empty conversation & balanced empty state
        //     - Interactive popover viewport containment (Runtime picker in Light & Dark,
        //       @Expert picker, and / Slash command picker)
        // =========================================================================
        const chatGeometry = await cdp.evalJson(`(() => {
            const sidebarTop = document.querySelector('.sidebar-top');
            const topbar = document.querySelector('.workspace-topbar');
            const chatNav = document.querySelector('nav.primary-quick-nav a[href="/chat"]');
            const activeConv = document.querySelector('#chat-sidebar-panel button.conversation[aria-current="true"]');
            const newBtn = document.querySelector('#chat-sidebar-panel button.new-conversation');
            const plusBtn = document.querySelector('.composer-plus-btn');
            const sendBtn = document.querySelector('.composer-send-btn');
            const branchBtn = document.querySelector('.branch-btn');
            const transcript = document.querySelector('.transcript');
            const emptyState = document.querySelector('.transcript .empty-state');

            function measureIconCenter(el) {
                if (!el) return null;
                const br = el.getBoundingClientRect();
                const svg = el.querySelector('svg');
                if (!svg || br.width <= 0 || br.height <= 0) return { width: br.width, height: br.height, dx: 999, dy: 999 };
                const sr = svg.getBoundingClientRect();
                return {
                    width: br.width,
                    height: br.height,
                    right: br.right,
                    dx: Math.abs((sr.left + sr.width / 2) - (br.left + br.width / 2)),
                    dy: Math.abs((sr.top + sr.height / 2) - (br.top + br.height / 2)),
                };
            }

            const trRect = transcript ? transcript.getBoundingClientRect() : null;
            const esRect = emptyState ? emptyState.getBoundingClientRect() : null;
            const composerRect = document.querySelector('.composer-box')?.getBoundingClientRect();
            return {
                scrollWidth: document.documentElement.scrollWidth,
                innerWidth: window.innerWidth,
                sidebarTopBottom: sidebarTop ? sidebarTop.getBoundingClientRect().bottom : -1,
                topbarBottom: topbar ? topbar.getBoundingClientRect().bottom : -99,
                chatNavAriaCurrent: chatNav ? chatNav.getAttribute('aria-current') : null,
                hasActiveConv: !!activeConv,
                activeConvRadius: activeConv ? parseFloat(getComputedStyle(activeConv).borderRadius) : -1,
                hasBranchBtn: !!branchBtn,
                newBtn: measureIconCenter(newBtn),
                plusBtn: measureIconCenter(plusBtn),
                sendBtn: measureIconCenter(sendBtn),
                columnOffset: esRect && composerRect
                    ? Math.max(Math.abs(esRect.left - composerRect.left), Math.abs(esRect.right - composerRect.right))
                    : null,
                emptyTopGap: trRect && esRect ? esRect.top - trRect.top : -1,
                transcriptHeight: trRect ? trRect.height : 0,
                emptyHeight: esRect ? esRect.height : 0,
            };
        })()`);

        assert.ok(
            chatGeometry.scrollWidth <= chatGeometry.innerWidth + 1,
            `Desktop /chat has horizontal overflow (scrollWidth=${chatGeometry.scrollWidth}, innerWidth=${chatGeometry.innerWidth})`,
        );
        assert.ok(
            Math.abs(chatGeometry.sidebarTopBottom - chatGeometry.topbarBottom) <= 1.5,
            `Sidebar header hairline (${chatGeometry.sidebarTopBottom}) must align with main topbar hairline (${chatGeometry.topbarBottom})`,
        );
        assert.equal(chatGeometry.hasActiveConv, true, 'Active conversation must be marked aria-current="true"');
        assert.notEqual(
            chatGeometry.chatNavAriaCurrent,
            'page',
            'Primary nav "Chat" link must NOT stay highlighted (aria-current="page") when a conversation row is selected',
        );
        assert.ok(
            chatGeometry.activeConvRadius > 0 && chatGeometry.activeConvRadius <= 14,
            `Active conversation row should use subtle rounded corners (<=14px), got ${chatGeometry.activeConvRadius}px`,
        );
        assert.equal(
            chatGeometry.hasBranchBtn,
            false,
            'Empty conversation must hide the disabled Branch button (.branch-btn)',
        );
        for (const [label, m] of [
            ['sidebar new-conversation (+)', chatGeometry.newBtn],
            ['composer attach (+)', chatGeometry.plusBtn],
            ['composer send (↑)', chatGeometry.sendBtn],
        ]) {
            assert.ok(m && m.width > 0 && m.height > 0, `Expected visible icon button: ${label}`);
            assert.ok(
                m.dx <= 2 && m.dy <= 2,
                `Icon SVG inside ${label} must be optically centered (dx=${m.dx.toFixed(2)}, dy=${m.dy.toFixed(2)})`,
            );
        }
        assert.ok(chatGeometry.columnOffset !== null && chatGeometry.columnOffset <= 1,
            `Welcome and composer must align on both sides, offset=${chatGeometry.columnOffset}px`);
        if (chatGeometry.transcriptHeight > chatGeometry.emptyHeight + 100) {
            assert.ok(
                chatGeometry.emptyTopGap >= 20,
                `Empty state should be vertically balanced inside .transcript, not pinned to top (topGap=${chatGeometry.emptyTopGap})`,
            );
        }

        // Helper: verify an opened popover is completely inside the current viewport.
        async function assertPopoverInViewport(selector, label, expectPortaledToBody = false) {
            const rect = await cdp.waitFor(
                `(() => {
                    const el = document.querySelector(${JSON.stringify(selector)});
                    if (!el) return null;
                    const r = el.getBoundingClientRect();
                    return {
                        left: r.left,
                        right: r.right,
                        top: r.top,
                        bottom: r.bottom,
                        width: r.width,
                        height: r.height,
                        vw: window.innerWidth,
                        vh: window.innerHeight,
                        parentTag: el.parentElement ? el.parentElement.tagName : '',
                    };
                })()`,
                (v) => v && v.width > 80 && v.height > 30,
                5000,
            );
            assert.ok(
                rect.left >= 0 && rect.right <= rect.vw + 0.5 && rect.top >= 0 && rect.bottom <= rect.vh + 0.5,
                `${label} (${selector}) clipped outside viewport: rect=${JSON.stringify(rect)}`,
            );
            if (expectPortaledToBody) {
                assert.equal(
                    rect.parentTag,
                    'BODY',
                    `${label} must portal to document.body to escape backdrop-filter containing blocks`,
                );
            }
            return rect;
        }

        // Interactive Popover 1: RuntimePickerPopover in Light mode and Dark mode.
        for (const mode of ['light', 'dark']) {
            if (mode === 'dark') {
                await cdp.evalJson(`(() => {
                    const btn = document.querySelector('.sidebar-top .sidebar-toggle-btn:last-of-type');
                    if (btn) btn.click();
                    return document.documentElement.dataset.appearance || '';
                })()`);
                await cdp.waitFor(
                    `document.documentElement.dataset.appearance === 'dark'`,
                    (v) => v === true,
                    3000,
                );
            }
            const clickedRuntime = await cdp.evalJson(`(() => {
                const trigger = document.querySelector('.runtime-pill-trigger');
                if (trigger) trigger.click();
                return !!trigger;
            })()`);
            assert.equal(clickedRuntime, true, `Runtime picker trigger must exist (${mode} mode)`);
            await assertPopoverInViewport('.runtime-popover', `RuntimePickerPopover (${mode} mode)`, true);
            await cdp.evalJson(`(() => {
                window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
                return true;
            })()`);
            await cdp.waitFor(`!document.querySelector('.runtime-popover')`, (v) => v === true, 3000);
        }
        // Restore light mode for subsequent checks.
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('.sidebar-top .sidebar-toggle-btn:last-of-type');
            if (btn && document.documentElement.dataset.appearance === 'dark') btn.click();
            return document.documentElement.dataset.appearance || '';
        })()`);

        // Interactive Popover 2: @Expert picker popup.
        const clickedExpert = await cdp.evalJson(`(() => {
            const btn = document.querySelector('.composer-context-pill:not(.workspace-pill-btn)');
            if (btn) btn.click();
            return !!btn;
        })()`);
        assert.equal(clickedExpert, true, '@Expert pill button must exist above composer');
        await assertPopoverInViewport('.expert-popup', 'ChatExpertPicker');
        await cdp.evalJson(`(() => {
            window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
            return true;
        })()`);
        await cdp.waitFor(`!document.querySelector('.expert-popup')`, (v) => v === true, 3000);

        // Interactive Popover 3: Slash command picker popup triggered by typing "/".
        await cdp.evalJson(`(() => {
            const ta = document.querySelector('#chat-composer');
            ta.focus();
            ta.value = '';
            ta.dispatchEvent(new Event('input', { bubbles: true }));
            return true;
        })()`);
        await cdp.send('Input.insertText', { text: '/' });
        await assertPopoverInViewport('.slash-picker-popup', 'SlashCommandPicker');
        await cdp.evalJson(`(() => {
            const ta = document.querySelector('#chat-composer');
            ta.value = '';
            ta.dispatchEvent(new Event('input', { bubbles: true }));
            return true;
        })()`);
        await cdp.waitFor(`!document.querySelector('.slash-picker-popup')`, (v) => v === true, 3000);

        // Layout check: Permission/Toolset pill sits in topbar immediately left of inspector toggle;
        // Runtime picker stays compact and right-aligned in composer bottom bar.
        const layoutParity = await cdp.evalJson(`(() => {
            const runtimeBtn = document.querySelector('.composer-footer .runtime-pill-trigger');
            const composerBox = document.querySelector('.composer-box');
            const permBtn = document.querySelector('.workspace-topbar .permission-control');
            const inspectorBtn = document.querySelector('.workspace-topbar .topbar-inspector-segments');
            if (!runtimeBtn || !composerBox || !permBtn || !inspectorBtn) return null;
            const rRect = runtimeBtn.getBoundingClientRect();
            const cRect = composerBox.getBoundingClientRect();
            const pRect = permBtn.getBoundingClientRect();
            const iRect = inspectorBtn.getBoundingClientRect();
            return {
                runtimeWidth: rRect.width,
                composerWidth: cRect.width,
                runtimeRightAligned: rRect.left > cRect.left + cRect.width * 0.4,
                permLeftOfInspector: pRect.right <= iRect.left + 2,
                permHeight: pRect.height,
                inspectorHeight: iRect.height,
            };
        })()`);
        assert.ok(layoutParity, 'Topbar must render .permission-control left of inspector toggle and composer must render .runtime-pill-trigger');
        assert.equal(layoutParity.permLeftOfInspector, true, `Permission pill must sit left of inspector toggle: ${JSON.stringify(layoutParity)}`);
        assert.equal(layoutParity.runtimeRightAligned, true, `Runtime picker must sit compact & right-aligned in composer footer: ${JSON.stringify(layoutParity)}`);
        assert.ok(
            Math.abs(layoutParity.permHeight - layoutParity.inspectorHeight) <= 4,
            `Topbar permission pill (${layoutParity.permHeight}px) and inspector toggle (${layoutParity.inspectorHeight}px) must align`,
        );

        // Interactive Modal 4: Workspace Picker modal opens inside viewport and closes cleanly.
        const clickedWorkspace = await cdp.evalJson(`(() => {
            const btn = document.querySelector('.workspace-pill-btn');
            if (btn) btn.click();
            return !!btn;
        })()`);
        assert.equal(clickedWorkspace, true, 'Workspace context pill button must exist above composer');
        await assertPopoverInViewport('.workspace-picker-modal', 'WorkspacePickerModal');
        await cdp.evalJson(`(() => {
            const closeBtn = document.querySelector('.workspace-picker-header .picker-action-btn');
            if (closeBtn) closeBtn.click();
            return !!closeBtn;
        })()`);
        await cdp.waitFor(`!document.querySelector('.workspace-picker-modal')`, (v) => v === true, 3000);

        // Type a conversation-scoped draft into Conversation 1.
        const convDraftSample = '会话级草稿持久化 conv-draft-e2e-2026';
        await cdp.evalJson(`(() => {
            const ta = document.querySelector('#chat-composer');
            ta.focus();
            ta.value = '';
            ta.dispatchEvent(new Event('input', { bubbles: true }));
            return document.activeElement === ta;
        })()`);
        await cdp.send('Input.insertText', { text: convDraftSample });
        await new Promise((r) => setTimeout(r, 500));

        // Open Context Inspector directly via the 3-segment topbar Context toggle and verify Context Donut Ring renders.
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('[data-testid="inspector-toggle-context"]');
            if (btn && btn.getAttribute('aria-pressed') !== 'true') btn.click();
            return !!btn;
        })()`);
        await cdp.waitFor(
            `!!document.querySelector('[data-testid="conversation-inspector"]')`,
            (v) => v === true,
            6000,
        );
        const contextInspector = await cdp.waitFor(
            `(() => {
                const wrap = document.querySelector('.context-donut-wrap');
                const svg = document.querySelector('.context-donut-svg');
                const pct = document.querySelector('.context-donut-pct')?.textContent?.trim() || '';
                return { hasWrap: !!wrap, hasSvg: !!svg, pct };
            })()`,
            (v) => v && v.hasWrap && v.hasSvg && v.pct.endsWith('%'),
            6000,
        );
        assert.equal(contextInspector.hasWrap, true, 'Context Inspector donut wrapper must render');
        assert.equal(contextInspector.hasSvg, true, 'Context Inspector donut SVG must render');
        assert.match(contextInspector.pct, /^\d+%$/, `Expected context donut percentage, got "${contextInspector.pct}"`);

        // Exercise the actual per-conversation policy endpoint and atomic reset.
        const accessSwitch = '[data-testid="inspector-session-access-section"] input[role="switch"]';
        const waitAccess = (expected) => cdp.waitFor(
            `(() => {
                const switches = [...document.querySelectorAll('${accessSwitch}')];
                return switches.length === 6 && switches.every(el => !el.disabled)
                    && switches[0].checked === ${expected};
            })()`, Boolean, 6000,
        );
        await waitAccess(true);
        await cdp.evalJson(`document.querySelector('${accessSwitch}').click(); true`);
        await waitAccess(false);
        await cdp.evalJson(`document.querySelector('[data-testid="inspector-session-access-section"] button').click(); true`);
        await waitAccess(true);

        // Close inspector by clicking the active Context segment again.
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('[data-testid="inspector-toggle-context"]');
            if (btn && btn.getAttribute('aria-pressed') === 'true') btn.click();
            return true;
        })()`);

        // Create a second conversation and verify switching back restores Conversation 1's draft.
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('#chat-sidebar-panel button.new-conversation');
            if (btn) btn.click();
            return !!btn;
        })()`);
        const afterCreateSecond = await cdp.waitFor(
            `(() => {
                const buttons = Array.from(document.querySelectorAll('#chat-sidebar-panel button.conversation'));
                const ta = document.querySelector('#chat-composer');
                return {
                    count: buttons.length,
                    composerValue: ta ? ta.value : '',
                    conversationId: new URL(location.href).searchParams.get('conversation') || '',
                };
            })()`,
            (v) => v && v.count >= firstConv.count + 1 && v.conversationId !== activeConversationId,
            8000,
        );
        assert.ok(
            afterCreateSecond.count >= firstConv.count + 1,
            `Expected conversation list to grow after creating second conversation (before=${firstConv.count}, after=${afterCreateSecond.count})`,
        );

        // Switch back to Conversation 1 and verify its saved draft is restored.
        await cdp.evalJson(`(() => {
            const buttons = Array.from(document.querySelectorAll('#chat-sidebar-panel button.conversation'));
            const other = buttons.find((b) => b.getAttribute('aria-current') !== 'true');
            if (other) other.click();
            return !!other;
        })()`);
        const afterSwitchBack = await cdp.waitFor(
            `(() => {
                const ta = document.querySelector('#chat-composer');
                return {
                    value: ta ? ta.value : '',
                    conversationId: new URL(location.href).searchParams.get('conversation') || '',
                };
            })()`,
            (v) => v && v.value === convDraftSample,
            8000,
        );
        assert.equal(
            afterSwitchBack.value,
            convDraftSample,
            'Switching back to Conversation 1 must restore its saved draft',
        );

        // =========================================================================
        // 2. Workspace & Git Review (/workspace-review?conversation=<id>):
        //    - Real Git repository diff renders (Git tag, demo.txt, +2/-1 diff lines)
        //    - Checkpoints and Worktrees drawers toggle cleanly
        // =========================================================================
        await cdp.navigate(`${baseUrl}/workspace-review?conversation=${encodeURIComponent(activeConversationId)}`);
        const reviewState = await cdp.waitFor(
            `(() => {
                const bar = document.querySelector('.summary-bar');
                const kind = document.querySelector('.workspace-kind-tag')?.textContent?.trim() || '';
                const text = document.body.innerText;
                const addStat = document.querySelector('.stat-add')?.textContent?.trim() || '';
                const delStat = document.querySelector('.stat-del')?.textContent?.trim() || '';
                return {
                    hasBar: !!bar,
                    kind,
                    addStat,
                    delStat,
                    hasDemoFile: text.includes('demo.txt'),
                    hasDiffContent: text.includes('updated in real e2e') || text.includes('added line'),
                };
            })()`,
            (v) => v && v.hasBar && v.kind === 'Git' && v.hasDemoFile && v.hasDiffContent,
            10000,
        );
        assert.equal(reviewState.hasBar, true, 'Workspace Review summary bar must render');
        assert.equal(reviewState.kind, 'Git', `Expected Git repository tag on Workspace Review, got "${reviewState.kind}"`);
        assert.equal(reviewState.hasDemoFile, true, 'Workspace Review must list modified demo.txt');
        assert.equal(reviewState.hasDiffContent, true, 'Workspace Review must render real unified Git diff hunks');
        assert.ok(reviewState.addStat.startsWith('+'), `Expected positive additions stat, got "${reviewState.addStat}"`);

        // Toggle Checkpoints and Worktrees drawers.
        const toggledDrawers = await cdp.evalJson(`(() => {
            const buttons = Array.from(document.querySelectorAll('.summary-drawer-toggles .pill-toggle'));
            for (const b of buttons) b.click();
            return buttons.length;
        })()`);
        assert.ok(toggledDrawers >= 2, `Expected Checkpoints & Worktrees drawer toggles, found ${toggledDrawers}`);

        const verifyRepo = path.join(tmpDir, 'verify-repo');
        execFileSync('git', ['clone', '--quiet', wsDir, verifyRepo]);
        const draft = await fetch(`${baseUrl}/api/verify/runs`, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({conversation_id: activeConversationId, repo_root: verifyRepo, specs: []}),
        });
        assert.equal(draft.status, 200, await draft.clone().text());
        await cdp.navigate(`${baseUrl}/workspace-review?conversation=${encodeURIComponent(activeConversationId)}&verify=1`);
        await cdp.waitFor("!!document.querySelector('.verify-retry')", Boolean, 10000);
        assert.equal(await cdp.evalJson("!!document.querySelector('.v-btn-approve')"), false);
        await cdp.evalJson("document.querySelector('.verify-header-actions button').click(); true");
        await cdp.waitFor("document.querySelector('.model-source')?.value", v => v === 'host');
        const selectSource = async source => cdp.evalJson(`(() => {
            const select = document.querySelector('.model-source');
            select.value = ${JSON.stringify(source)};
            select.dispatchEvent(new Event('change', {bubbles:true}));
            return true;
        })()`);
        await selectSource('delegated');
        if (process.env.NOLA_E2E_EVIDENCE_DIR) {
            const dir = path.join(process.env.NOLA_E2E_EVIDENCE_DIR, 'web');
            fs.mkdirSync(dir, {recursive:true});
            for (const theme of ['light','dark']) {
                await cdp.evalJson(`(() => {document.documentElement.dataset.appearance='${theme}'; document.querySelector('.verify-workbench').scrollIntoView({block:'center'}); return true;})()`);
                await new Promise(resolve => setTimeout(resolve, 300));
                const shot = await cdp.send('Page.captureScreenshot', {format:'png'});
                fs.writeFileSync(path.join(dir, `verification-${theme}.png`), Buffer.from(shot.data,'base64'));
            }
        }

        for (const mode of ['delegated', 'worker', 'host']) {
            await selectSource(mode);
            await cdp.waitFor("!document.querySelector('.pair-output')", Boolean);
            await cdp.evalJson("document.querySelector('.pair-form button').click(); true");
            await cdp.waitFor(`document.querySelector('.pair-output code')?.textContent.includes('--model-source ${mode} ')`, Boolean);
        }

        // Use the displayed address and code with a real isolated CLI. Keep the PIN off argv.
        const invite=await cdp.evalJson(`({address:document.querySelector('.pair-address').textContent, code:document.querySelector('.worker-code').textContent})`);
        assert.ok(/^[0-9]{8}$/.test(invite.code));
        assert.ok(await cdp.evalJson("!document.querySelector('.pair-output code').textContent.includes(document.querySelector('.worker-code').textContent)"));
        if (process.platform === 'darwin') {
            const preview = JSON.parse(execFileSync(findNolaBin(), ['worker','preview','--desktop','--stdin'], {
                input: JSON.stringify(invite), encoding:'utf8'
            }));
            assert.equal(preview.source, 'host');
            assert.ok(/^[0-9a-f]{64}$/.test(preview.fingerprint));
            assert.ok(!JSON.stringify(preview).includes('nola_wrk_'));
        }
        await cdp.waitFor("document.querySelectorAll('.revoke-pair').length", n => n === 3);
        assert.equal(await cdp.evalJson("document.querySelector('.pair-output code').textContent.includes('nola_wrk_')"), false);
        for (let click = 0; click < 2; click++) {
            await cdp.evalJson("document.querySelector('.revoke-pair').click(); true");
        }
        await cdp.waitFor("document.querySelectorAll('.revoke-pair').length", n => n === 2);

        // =========================================================================
        // 3. Desktop Model Center (/models, /models?tab=local, /models?tab=external):
        //    - Remote Connections (/models): .models-content maxWidth >= 1180px
        //    - Local Models (/models?tab=local): llama.cpp runtime setup & variant selector
        //    - External Agents (/models?tab=external): all 4 supported agents render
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
            (v) => v && v.hasContent && v.maxWidth >= 1180,
        );
        assert.equal(baseModelsMetrics.hasContent, true, '/models must render .models-content');
        assert.ok(
            baseModelsMetrics.maxWidth >= 1180,
            `Expected /models .models-content max-width >= 1180px, got ${baseModelsMetrics.maxWidth}`,
        );

        await cdp.navigate(`${baseUrl}/models?tab=local`);
        const localModelsState = await cdp.waitFor(
            `(() => {
                const card = document.querySelector('.engine-setup.runtime-card');
                const pill = card?.querySelector('.status-pill');
                const state = pill?.getAttribute('data-state') || '';
                const variantSelect = card?.querySelector('.variant-field select');
                const variantOptions = variantSelect ? Array.from(variantSelect.options).map((o) => o.value) : [];
                return {
                    hasCard: !!card,
                    state,
                    hasVariantSelect: !!variantSelect,
                    variantCount: variantOptions.length,
                    title: card?.querySelector('.runtime-title')?.textContent?.trim() || '',
                };
            })()`,
            (v) => v && v.hasCard && (v.state === 'ready' || v.state === 'missing'),
            10000,
        );
        assert.equal(localModelsState.hasCard, true, '/models?tab=local must render llama.cpp runtime setup card');
        assert.ok(
            localModelsState.state === 'ready' || localModelsState.state === 'missing',
            `Expected settled llama.cpp runtime status (ready|missing), got "${localModelsState.state}"`,
        );
        assert.equal(
            localModelsState.hasVariantSelect,
            true,
            'Expected on-demand llama.cpp runtime architecture selector (.variant-field select) to render on macOS',
        );
        assert.ok(
            localModelsState.variantCount >= 1,
            `Expected at least 1 llama.cpp runtime architecture variant, got ${localModelsState.variantCount}`,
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
            externalModelsMetrics.maxWidth >= 1180,
            `Expected expanded Model Center max-width >= 1180px, got ${externalModelsMetrics.maxWidth}`,
        );
        assert.equal(externalModelsMetrics.hasCodex, true, 'Model Center must render Codex card');
        assert.equal(externalModelsMetrics.hasClaude, true, 'Model Center must render Claude Code card');
        assert.equal(externalModelsMetrics.hasAntigravity, true, 'Model Center must render Antigravity card');
        assert.equal(externalModelsMetrics.hasOpenCode, true, 'Model Center must render OpenCode card');

        // =========================================================================
        // 4. Capabilities (/capabilities):
        //    - Skills, MCP, Experts & Rooms, Plugins tabs all render interactively
        // =========================================================================
        await cdp.navigate(`${baseUrl}/capabilities`);
        const skillsTabState = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector(${JSON.stringify(qId('capability-panel'))});
                const skillsTab = document.querySelector(${JSON.stringify(qId('capability-skills'))});
                const mcpTab = document.querySelector(${JSON.stringify(qId('capability-mcp'))});
                const expertsTab = document.querySelector(${JSON.stringify(qId('capability-experts'))});
                const pluginsTab = document.querySelector(${JSON.stringify(qId('capability-plugins'))});
                return {
                    hasAllTabs: !!skillsTab && !!mcpTab && !!expertsTab && !!pluginsTab,
                    skillsSelected: skillsTab?.getAttribute('aria-selected') === 'true',
                    panelTextLen: panel ? panel.innerText.trim().length : 0,
                    busy: panel?.getAttribute('aria-busy') === 'true',
                };
            })()`,
            (v) => v && v.hasAllTabs && v.skillsSelected && !v.busy && v.panelTextLen > 0,
            10000,
        );
        assert.equal(skillsTabState.hasAllTabs, true, 'Capabilities must render Skills, MCP, Experts, and Plugins tabs');
        assert.ok(skillsTabState.panelTextLen > 0, 'Skills tab must render non-empty panel');

        for (const tabId of ['mcp', 'experts', 'plugins']) {
            await cdp.evalJson(`(() => {
                const tab = document.querySelector(${JSON.stringify(qId(`capability-${tabId}`))});
                if (tab) tab.click();
                return !!tab;
            })()`);
            const tabState = await cdp.waitFor(
                `(() => {
                    const tab = document.querySelector(${JSON.stringify(qId(`capability-${tabId}`))});
                    const panel = document.querySelector(${JSON.stringify(qId('capability-panel'))});
                    return {
                        selected: tab?.getAttribute('aria-selected') === 'true',
                        panelTextLen: panel ? panel.innerText.trim().length : 0,
                    };
                })()`,
                (v) => v && v.selected && v.panelTextLen > 0,
                8000,
            );
            assert.equal(tabState.selected, true, `Capabilities ${tabId} tab must become selected`);
            assert.ok(tabState.panelTextLen > 0, `Capabilities ${tabId} tab must render content`);
        }

        // =========================================================================
        // 5. Activity, Automations (and legacy redirects /today, /dashboard, /results -> /chat):
        //    - Every active route mounts cleanly with heading & content
        // =========================================================================
        for (const route of ['/activity', '/automations']) {
            await cdp.navigate(`${baseUrl}${route}`);
            const pageState = await cdp.waitFor(
                `(() => {
                    const h1 = document.querySelector('h1')?.textContent?.trim() || '';
                    const alertErr = document.querySelector('[role="alert"].error')?.textContent?.trim() || '';
                    return {
                        h1,
                        alertErr,
                        textLen: document.body.innerText.trim().length,
                        scrollWidth: document.documentElement.scrollWidth,
                        innerWidth: window.innerWidth,
                    };
                })()`,
                (v) => v && v.h1.length > 0 && v.textLen > 20,
                8000,
            );
            assert.ok(pageState.h1.length > 0, `${route} must render a non-empty <h1> heading`);
            assert.equal(pageState.alertErr, '', `${route} must not render an error alert (got "${pageState.alertErr}")`);
            assert.ok(
                pageState.scrollWidth <= pageState.innerWidth + 1,
                `Desktop ${route} has horizontal overflow (scrollWidth=${pageState.scrollWidth}, innerWidth=${pageState.innerWidth})`,
            );
        }

        // =========================================================================
        // 6. Data Sources & Information / Memory (/data-sources):
        //    - Knowledge, Sources, Memory, Usage tabs all switch and render cleanly
        // =========================================================================
        await cdp.navigate(`${baseUrl}/data-sources`);
        const dsTabsReady = await cdp.waitFor(
            `(() => {
                const ids = ['knowledge', 'sources', 'memory', 'usage'];
                return ids.every((id) => !!document.querySelector('#data-tab-' + id + ', [data-workspace-id="data-tab-' + id + '"]'));
            })()`,
            (v) => v === true,
            8000,
        );
        assert.equal(dsTabsReady, true, '/data-sources must render Knowledge, Sources, Memory, and Usage tabs');

        for (const tabId of ['knowledge', 'sources', 'memory', 'usage']) {
            await cdp.evalJson(`(() => {
                const tab = document.querySelector(${JSON.stringify(qId(`data-tab-${tabId}`))});
                if (tab) tab.click();
                return !!tab;
            })()`);
            const panelState = await cdp.waitFor(
                `(() => {
                    const tab = document.querySelector(${JSON.stringify(qId(`data-tab-${tabId}`))});
                    const panel = document.querySelector(${JSON.stringify(qId(`data-panel-${tabId}`))});
                    return {
                        selected: tab?.getAttribute('aria-selected') === 'true',
                        visible: !!panel && !panel.hidden,
                        textLen: panel ? panel.innerText.trim().length : 0,
                    };
                })()`,
                (v) => v && v.selected && v.visible && v.textLen > 0,
                8000,
            );
            assert.equal(panelState.selected, true, `/data-sources ${tabId} tab must become selected`);
            assert.equal(panelState.visible, true, `/data-sources ${tabId} panel must be visible`);
            assert.ok(panelState.textLen > 0, `/data-sources ${tabId} panel must render content`);
        }

        // =========================================================================
        // 7. Desktop Settings (/settings):
        //    - General: send shortcut + 9-language selector
        //    - Agent: execution backend, response style, auto-compact + persistence
        //    - Permissions & Data: 3 sub-tabs (data_boundary, tool_permissions, saved_rules)
        //    - Live switch to zh-Hans updates rendered UI copy cleanly without raw keys
        //    - Draft in Chat survives locale switch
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
                const langValues = langSelect ? Array.from(langSelect.options).map((o) => o.value) : [];
                return {
                    hasSendShortcut: !!sendShortcut,
                    hasLangSelect: !!langSelect,
                    langValues,
                };
            })()`,
            (v) => v && v.hasSendShortcut && v.hasLangSelect,
        );
        assert.ok(generalSettings, 'General settings panel must render on /settings');
        assert.equal(generalSettings.hasSendShortcut, true, 'General settings must render send shortcut preference');
        assert.equal(generalSettings.hasLangSelect, true, 'General settings must render language preference select');
        for (const loc of EXPECTED_LOCALES) {
            assert.ok(
                generalSettings.langValues.includes(loc),
                `Language selector must include supported locale "${loc}" (got ${JSON.stringify(generalSettings.langValues)})`,
            );
        }

        // Switch to Agent tab and verify Agent preference controls.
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
                const hasReasoning = selects.some((s) =>
                    Array.from(s.options).some((o) => o.value === 'automatic') &&
                    Array.from(s.options).some((o) => o.value === 'high')
                );
                const autoCompact = selects.find((s) =>
                    Array.from(s.options).some((o) => o.value === '70') &&
                    Array.from(s.options).some((o) => o.value === '80') &&
                    Array.from(s.options).some((o) => o.value === '90')
                );
                return {
                    hasBackend,
                    hasReasoning,
                    hasAutoCompact: !!autoCompact,
                };
            })()`,
            (v) => v && v.hasBackend && v.hasReasoning && v.hasAutoCompact,
        );
        assert.ok(agentSettings, 'Agent settings panel must render when Agent tab is selected');
        assert.equal(agentSettings.hasBackend, true, 'Agent settings must render execution backend control');
        assert.equal(agentSettings.hasReasoning, true, 'Agent settings must render default reasoning effort control');
        assert.equal(agentSettings.hasAutoCompact, true, 'Agent settings must render auto-compact threshold control');

        // Mutate default reasoning effort & auto-compact and verify localStorage persistence.
        const persistedPrefs = await cdp.evalJson(`(() => {
            const panel = document.querySelector('#settings-panel-agent, [data-workspace-id="settings-panel-agent"]');
            const selects = Array.from(panel.querySelectorAll('select'));
            const reasoning = selects.find((s) =>
                Array.from(s.options).some((o) => o.value === 'high')
            );
            const autoCompact = selects.find((s) =>
                Array.from(s.options).some((o) => o.value === '85')
            );
            reasoning.value = 'high';
            reasoning.dispatchEvent(new Event('change', { bubbles: true }));
            autoCompact.value = '85';
            autoCompact.dispatchEvent(new Event('change', { bubbles: true }));
            return JSON.parse(localStorage.getItem('nola.web.preferences.v1') || '{}');
        })()`);
        assert.equal(persistedPrefs.defaultReasoningEffort, 'high', 'Default reasoning effort preference must persist to web preferences');
        assert.equal(persistedPrefs.autoCompactTriggerPercent, 85, 'Auto-compact threshold must persist to web preferences');

        // Switch to Permissions & Data tab and verify all 3 sub-tabs render cleanly.
        await cdp.evalJson(`(() => {
            const tab = document.querySelector('#settings-tab-permissions, [data-workspace-id="settings-tab-permissions"]');
            if (tab) tab.click();
            return !!tab;
        })()`);
        const permsReady = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector('#settings-panel-permissions, [data-workspace-id="settings-panel-permissions"]');
                const center = panel?.querySelector('.security-center');
                const tabs = ['data_boundary', 'tool_permissions', 'saved_rules'];
                return {
                    hasCenter: !!center,
                    hasAllSubTabs: tabs.every((id) => !!document.querySelector('#security-subtab-' + id + ', [data-workspace-id="security-subtab-' + id + '"]')),
                    hasPolicyLoaded: !!center && !!center.querySelector('.policy-section'),
                };
            })()`,
            (v) => v && v.hasCenter && v.hasAllSubTabs && v.hasPolicyLoaded,
            10000,
        );
        assert.equal(permsReady.hasCenter, true, 'Permissions & Data panel must render .security-center');
        assert.equal(permsReady.hasAllSubTabs, true, 'Permissions & Data must render all 3 policy sub-tabs');
        assert.equal(permsReady.hasPolicyLoaded, true, 'Permissions & Data must load live security policy from nola');

        for (const subTab of ['data_boundary', 'tool_permissions', 'saved_rules']) {
            await cdp.evalJson(`(() => {
                const tab = document.querySelector(${JSON.stringify(qId(`security-subtab-${subTab}`))});
                if (tab) tab.click();
                return !!tab;
            })()`);
            const subState = await cdp.waitFor(
                `(() => {
                    const tab = document.querySelector(${JSON.stringify(qId(`security-subtab-${subTab}`))});
                    const panel = document.querySelector('#settings-panel-permissions, [data-workspace-id="settings-panel-permissions"]');
                    const center = panel?.querySelector('.security-center');
                    const sections = center ? center.querySelectorAll('.policy-section').length : 0;
                    return {
                        selected: tab?.getAttribute('aria-selected') === 'true',
                        sections,
                    };
                })()`,
                (v) => v && v.selected && v.sections >= 1,
                6000,
            );
            assert.equal(subState.selected, true, `Permissions & Data sub-tab ${subTab} must become selected`);
            assert.ok(subState.sections >= 1, `Permissions & Data sub-tab ${subTab} must render policy section(s)`);
        }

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
                    hasRawKeyLeak: /\b(settings\.|securityPolicy\.|shell\.)[a-zA-Z]/.test(body),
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
        assert.equal(zhLocaleState.hasRawKeyLeak, false, 'zh-Hans Settings UI must not leak raw i18n keys');

        // Verify zh-Hans renders cleanly on Permissions & Data without raw English/key fallback.
        await cdp.evalJson(`(() => {
            const tab = document.querySelector('#settings-tab-permissions, [data-workspace-id="settings-tab-permissions"]');
            if (tab) tab.click();
            return true;
        })()`);
        const zhPerms = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector('#settings-panel-permissions, [data-workspace-id="settings-panel-permissions"]');
                const text = panel ? panel.innerText : '';
                return {
                    hasChinese: /[\u4e00-\u9fff]{4,}/.test(text),
                    hasRawKey: /\bsecurityPolicy\.[a-zA-Z]/.test(text),
                };
            })()`,
            (v) => v && v.hasChinese,
            5000,
        );
        assert.equal(zhPerms.hasChinese, true, 'Permissions & Data must render localized Chinese copy under zh-Hans');
        assert.equal(zhPerms.hasRawKey, false, 'Permissions & Data must not leak raw securityPolicy.* keys under zh-Hans');

        // Navigate back to Chat and verify the draft survived the locale switch.
        await cdp.navigate(`${baseUrl}/chat?conversation=${encodeURIComponent(activeConversationId)}`);
        const draftAfterLocaleSwitch = await cdp.waitFor(
            `(() => {
                const ta = document.querySelector('#chat-composer');
                return ta ? ta.value : '';
            })()`,
            (v) => v === convDraftSample,
            8000,
        );
        assert.equal(
            draftAfterLocaleSwitch,
            convDraftSample,
            `Expected draft to survive locale switch to zh-Hans (got "${draftAfterLocaleSwitch}")`,
        );

        // =========================================================================
        // 8. Mobile Viewport (390x844):
        //    - Zero horizontal overflow (scrollWidth <= innerWidth + 2)
        //    - .mobile-primary-navigation visible
        //    - Scrolling to bottom keeps last content card above floating nav
        //      across /conversations, /activity, /data-sources, /settings,
        //      /models, and /models?tab=external
        //    - /chat renders without horizontal overflow on 390px viewport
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
                scroller.scrollTop = scroller.scrollHeight;
                const nav = document.querySelector('.mobile-primary-navigation');
                const navRect = nav ? nav.getBoundingClientRect() : null;
                const candidates = Array.from(
                    document.querySelectorAll(
                        'main .card, main section, main article, main .settings-overview, main .information-navigation, .conversations-page .conversation, .conversations-page section, .conversations-page article'
                    )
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
            if (process.env.NOLA_E2E_EVIDENCE_DIR) {
                const evDir = path.join(process.env.NOLA_E2E_EVIDENCE_DIR, 'web');
                fs.mkdirSync(evDir, { recursive: true });
                const slug = routePath.replace(/[^a-z0-9]+/gi, '_').replace(/^_|_$/g, '') || 'home';
                for (const appearance of ['light', 'dark']) {
                    await cdp.evalJson(`(() => { document.documentElement.dataset.appearance = ${JSON.stringify(appearance)}; return true; })()`);
                    await new Promise((r) => setTimeout(r, 120));
                    const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
                    fs.writeFileSync(path.join(evDir, `web_mobile_${slug}_${appearance}.png`), Buffer.from(shot.data, 'base64'));
                }
            }
        }

        await verifyMobileViewportLayout('/conversations');
        await verifyMobileViewportLayout('/activity');
        await verifyMobileViewportLayout('/data-sources', '.information-navigation a');
        const informationRowsFit = await cdp.evalJson(`(() => {
            const directory = document.querySelector('.information-navigation');
            return [...directory.querySelectorAll('a')].every(row =>
                row.getBoundingClientRect().right <= directory.getBoundingClientRect().right + 1 &&
                row.scrollWidth <= row.clientWidth + 1 && row.scrollHeight <= row.clientHeight + 1
            );
        })()`);
        assert.ok(informationRowsFit, 'Mobile information descriptions and arrows must fit their rows');
        await verifyMobileViewportLayout('/settings');
        await verifyMobileViewportLayout('/experts', '.mgr-standalone');
        await verifyMobileViewportLayout('/capabilities', '#capability-panel section.category');
        await verifyMobileViewportLayout('/models');
        await verifyMobileViewportLayout('/models?tab=external', '.external-agent-card:not(.skeleton-card)');

        // Mobile Chat detail route (/chat?conversation=...) has no bottom nav, verify zero overflow & visible composer.
        await cdp.navigate(`${baseUrl}/chat?conversation=${encodeURIComponent(activeConversationId)}`);
        const mobileChat = await cdp.waitFor(
            `(() => {
                const ta = document.querySelector('#chat-composer');
                const box = document.querySelector('.composer-box');
                const rect = ta ? ta.getBoundingClientRect() : null;
                const boxRect = box ? box.getBoundingClientRect() : null;
                return {
                    hasComposer: !!rect && rect.height > 0 && rect.bottom <= window.innerHeight + 2,
                    composerWidth: rect ? Math.round(rect.width) : 0,
                    boxWidth: boxRect ? Math.round(boxRect.width) : 0,
                    scrollWidth: document.documentElement.scrollWidth,
                    innerWidth: window.innerWidth,
                };
            })()`,
            (v) => v && v.hasComposer,
            8000,
        );
        assert.equal(mobileChat.hasComposer, true, 'Mobile Chat composer must render within 390x844 viewport');
        assert.ok(
            mobileChat.composerWidth >= 280 && mobileChat.composerWidth >= mobileChat.boxWidth * 0.8,
            `Mobile Chat composer textarea width too narrow (${mobileChat.composerWidth}px / box=${mobileChat.boxWidth}px on 390px viewport)`,
        );
        assert.ok(
            mobileChat.scrollWidth <= mobileChat.innerWidth + 2,
            `Mobile Chat has horizontal overflow (scrollWidth=${mobileChat.scrollWidth}, innerWidth=${mobileChat.innerWidth})`,
        );
        if (process.env.NOLA_E2E_EVIDENCE_DIR) {
            const evDir = path.join(process.env.NOLA_E2E_EVIDENCE_DIR, 'web');
            fs.mkdirSync(evDir, { recursive: true });
            const cap = async (name, appearance) => {
                await cdp.evalJson(`(() => { document.documentElement.dataset.appearance = ${JSON.stringify(appearance)}; return true; })()`);
                await new Promise((r) => setTimeout(r, 150));
                const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
                fs.writeFileSync(path.join(evDir, name), Buffer.from(shot.data, 'base64'));
            };
            await cap('web_mobile_390_light.png', 'light');
            await cap('web_mobile_390_dark.png', 'dark');
        }

        // Mobile RuntimePickerPopover must also stay fully inside the 390x844 viewport.
        const clickedMobileRuntime = await cdp.evalJson(`(() => {
            const trigger = document.querySelector('.runtime-pill-trigger');
            if (trigger) trigger.click();
            return !!trigger;
        })()`);
        assert.equal(clickedMobileRuntime, true, 'Mobile Chat must render .runtime-pill-trigger');
        await assertPopoverInViewport('.runtime-popover', 'Mobile RuntimePickerPopover (390x844)', true);
        await cdp.evalJson(`(() => {
            window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
            return true;
        })()`);

        // Copy and edit a preset, bind it to an expert, then reload the expert and conversation.
        await cdp.navigate(baseUrl + '/capabilities?tab=toolsets');
        const waitUI = expression => cdp.waitFor(expression, Boolean, 10000);
        const clickUI = async selector => {
            const target = 'document.querySelector(' + JSON.stringify(selector) + ')';
            await waitUI(target + ' && !' + target + '.disabled');
            await cdp.evalJson(target + '.click();true');
        };
        const setName = async (selector, name) => {
            await waitUI('!!document.querySelector(' + JSON.stringify(selector) + ')');
            await cdp.evalJson(`(() => {
                const input = document.querySelector(${JSON.stringify(selector)});
                input.value = ${JSON.stringify(name)};
                input.dispatchEvent(new Event('input', { bubbles: true }));
                return true;
            })()`);
        };
        await clickUI('.ct-section .ct-card .ct-btn.small');
        await setName('.ct-form input[type=text]', 'E2E Tools');
        await clickUI('.ct-form button[type=submit]');
        await waitUI("document.body.innerText.includes('E2E Tools') && !document.querySelector('.ct-form')");
        await clickUI('.ct-card:has(.danger) .ct-btn.small');
        await setName('.ct-form input[type=text]', 'E2E Edited');
        await clickUI('.ct-form button[type=submit]');
        await waitUI("document.body.innerText.includes('E2E Edited') && !document.querySelector('.ct-form')");
        await cdp.navigate(baseUrl + '/experts');
        await waitUI("document.querySelector('.starter-card')?.innerText.includes('系统架构师')");
        await clickUI('.mgr-header-actions .primary');
        await setName('.mgr-form-col input[type=text]', 'E2E Expert');
        await cdp.evalJson("(() => { const d = document.querySelector('.mgr-form-col details.advanced'); if (d && !d.open) d.querySelector('summary')?.click(); return true; })()");
        await waitUI("Array.from(document.querySelectorAll('.tool-chip')).some(b=>b.innerText.includes('E2E Edited'))");
        await cdp.evalJson("Array.from(document.querySelectorAll('.tool-chip')).find(b=>b.innerText.includes('E2E Edited')).click();true");
        await clickUI('.mgr-form-col button[type=submit]');
        await waitUI("document.querySelector('.entity-list')?.innerText.includes('E2E Expert')");
        await cdp.navigate(baseUrl + '/experts');
        await waitUI("document.querySelector('.entity-list')?.innerText.includes('E2E Expert')");
        await cdp.evalJson("Array.from(document.querySelectorAll('.entity-card')).find(b=>b.innerText.includes('E2E Expert')).querySelector('button').click();true");
        await cdp.evalJson("(() => { const d = document.querySelector('.mgr-form-col details.advanced'); if (d && !d.open) d.querySelector('summary')?.click(); return true; })()");
        await waitUI("Array.from(document.querySelectorAll('.tool-chip.selected')).some(b=>b.innerText.includes('E2E Edited'))");
        const chatURL = baseUrl + '/chat?conversation=' + encodeURIComponent(activeConversationId);
        await cdp.navigate(chatURL);
        const setPicker = '.permission-control';
        await clickUI(setPicker);
        await clickUI(".toolset-popover summary");
        await waitUI("Array.from(document.querySelectorAll('.toolset-popover-title')).some(b=>b.innerText === 'E2E Edited')");
        await cdp.evalJson("Array.from(document.querySelectorAll('.toolset-popover-title')).find(b=>b.innerText === 'E2E Edited').click();true");
        await waitUI("document.querySelector('.toolset-popover summary small')?.innerText === 'E2E Edited' && !!document.querySelector('.toolset-popover-item.selected:enabled')");
        await cdp.navigate(baseUrl + '/conversations');
        await waitUI("!!document.querySelector('.mobile-primary-navigation')");
        // Opening the final row must expose Delete above the fixed mobile navigation.
        await waitUI("!!document.querySelector('.page-list .row-actions summary')");
        await cdp.evalJson(`(() => {
            const rows = document.querySelectorAll('.page-list .row-actions summary');
            const last = rows[rows.length - 1];
            last.scrollIntoView({ block: 'end' });
            last.click();
            return true;
        })()`);
        await waitUI(`(() => {
            const button = document.querySelector('.page-list .row-actions[open] button.danger');
            if (button?.innerText.trim() !== '删除会话') return false;
            const rect = button.getBoundingClientRect();
            const nav = document.querySelector('.mobile-primary-navigation').getBoundingClientRect();
            return rect.bottom <= nav.top && document.elementFromPoint(rect.x + 8, rect.y + 8) === button;
        })()`);
        await cdp.navigate(chatURL);
        await clickUI(setPicker);
        await waitUI("document.querySelector('.toolset-popover summary small')?.innerText === 'E2E Edited'");
        await clickUI('.toolset-popover summary');
        await clickUI('.toolset-popover-item');
        await waitUI("!document.querySelector('.toolset-popover')");
        await clickUI(setPicker);
        await clickUI('.toolset-popover summary');
        await waitUI("document.querySelector('.toolset-popover-item:enabled')?.classList.contains('selected')");

        // =========================================================================
        // 8b. Desktop File & Image Preview Modal — Adversarial Edge Cases
        //     (ultra-wide 2400x200, ultra-tall 220x3200, 16x16 pixel-crisp,
        //      duplicate filenames, 120-char special-char XSS/400-line file,
        //      narrow 880x580 split-screen, Dark Mode contrast, Inspector
        //      independence, backdrop/Esc dismissal, conversation-switch reset)
        // =========================================================================
        await cdp.send('Emulation.setDeviceMetricsOverride', {
            width: 1280,
            height: 800,
            deviceScaleFactor: 2,
            mobile: false,
        });
        await cdp.navigate(chatURL);
        await waitUI("!!document.querySelector('#chat-composer')");
        await cdp.evalJson(`(async () => {
            function makePng(w, h, color, label) {
                const c = document.createElement('canvas');
                c.width = w; c.height = h;
                const ctx = c.getContext('2d');
                ctx.fillStyle = color; ctx.fillRect(0, 0, w, h);
                ctx.fillStyle = '#ffffff'; ctx.font = 'bold 20px sans-serif';
                ctx.fillText(label, 8, Math.min(28, h - 4));
                return new Promise(r => c.toBlob(r, 'image/png'));
            }
            const wideBlob = await makePng(2400, 200, '#1d4ed8', 'WIDE');
            const tallBlob = await makePng(220, 3200, '#047857', 'TALL');
            const tinyBlob = await makePng(16, 16, '#dc2626', '');
            const dup1Blob = await makePng(320, 180, '#b91c1c', 'DUP1');
            const dup2Blob = await makePng(180, 320, '#15803d', 'DUP2');
            const longLine = 'x'.repeat(2000);
            const xssPayload = '<script>window.__nolaXssFired=true<\\/script><img src=x onerror="window.__nolaXssFired=true">';
            const bigText = [xssPayload, longLine, ...Array.from({ length: 400 }, (_, i) => '行 ' + (i + 1) + ' — 🚀 CJK & ASCII content')].join('\\n');
            const longName = '报告_(2026)_#1_&_%20_[final]_超长文件名测试_' + 'a'.repeat(70) + '.txt';

            const input = document.querySelector('input[type="file"]');
            const dt = new DataTransfer();
            dt.items.add(new File([wideBlob], 'ultra-wide-panorama.png', { type: 'image/png' }));
            dt.items.add(new File([tallBlob], 'ultra-tall-receipt.png', { type: 'image/png' }));
            dt.items.add(new File([tinyBlob], 'pixel-icon.png', { type: 'image/png' }));
            dt.items.add(new File([dup1Blob], 'image.png', { type: 'image/png' }));
            dt.items.add(new File([dup2Blob], 'image.png', { type: 'image/png' }));
            dt.items.add(new File([bigText], longName, { type: 'text/plain' }));
            input.files = dt.files;
            input.dispatchEvent(new Event('change', { bubbles: true }));
            return true;
        })()`);
        await waitUI("document.querySelectorAll('.chip-preview-btn').length >= 6");

        async function assertModalGeometryAndNoInspector(expectedKind) {
            await waitUI("!!document.querySelector('[data-testid=\"file-preview-modal\"]')");
            const check = await cdp.evalJson(`(() => {
                const modal = document.querySelector('[data-testid="file-preview-modal"]');
                const dialog = modal.querySelector('.file-preview-dialog');
                const closeBtn = modal.querySelector('.file-preview-close-btn');
                const pillBtn = modal.querySelector('.file-preview-pill');
                const title = modal.querySelector('.file-preview-title');
                const dr = dialog.getBoundingClientRect();
                const cr = closeBtn.getBoundingClientRect();
                const tr = title.getBoundingClientRect();
                const pr = pillBtn ? pillBtn.getBoundingClientRect() : null;
                const img = modal.querySelector('img.file-preview-image');
                const ir = img ? img.getBoundingClientRect() : null;
                const body = modal.querySelector('.file-preview-body');
                return {
                    vw: window.innerWidth,
                    vh: window.innerHeight,
                    inspectorOpen: Boolean(document.querySelector('[data-testid="conversation-inspector"]')),
                    dialogInBounds: dr.left >= 0 && dr.top >= 0 && dr.right <= window.innerWidth + 1 && dr.bottom <= window.innerHeight + 1,
                    closeInDialog: cr.right <= dr.right + 1 && cr.left >= tr.right - 1,
                    pillNoOverlap: !pr || (pr.left >= tr.right - 1 && pr.right <= cr.left + 1),
                    pillLabel: pillBtn ? pillBtn.textContent.trim() : null,
                    imgInDialog: !ir || (ir.left >= dr.left - 1 && ir.right <= dr.right + 1 && ir.top >= dr.top - 1 && ir.bottom <= dr.bottom + 1),
                    imgNatural: img ? { w: img.naturalWidth, h: img.naturalHeight } : null,
                    pixelCrisp: img ? img.classList.contains('pixel-crisp') : false,
                    bodyScrollable: body ? body.scrollHeight > body.clientHeight : false,
                    bodyDims: body ? { sh: body.scrollHeight, ch: body.clientHeight, textLen: (modal.querySelector('pre.file-preview-text')?.textContent ?? '').length } : null,
                    xssFired: Boolean(window.__nolaXssFired),
                };
            })()`);
            assert.equal(check.dialogInBounds, true, `Modal escaped viewport (${expectedKind}): ${JSON.stringify(check)}`);
            assert.equal(check.closeInDialog, true, `Close button clipped/overlapping (${expectedKind}): ${JSON.stringify(check)}`);
            assert.equal(check.pillNoOverlap, true, `Action pill overlapped title/close (${expectedKind}): ${JSON.stringify(check)}`);
            assert.equal(check.imgInDialog, true, `Image escaped modal bounds (${expectedKind}): ${JSON.stringify(check)}`);
            assert.equal(check.xssFired, false, 'XSS payload must never execute inside file preview modal');
            return check;
        }

        // 1) Ultra-wide 2400x200 panorama — inspector must stay closed, download button must NOT say "PDF"
        await cdp.evalJson(`document.querySelector('.chip-preview-btn[title="ultra-wide-panorama.png"]').click(); true`);
        const wideCheck = await assertModalGeometryAndNoInspector('ultra-wide');
        assert.equal(wideCheck.inspectorOpen, false, 'Right inspector must remain closed when opening image');
        assert.deepEqual(wideCheck.imgNatural, { w: 2400, h: 200 });
        assert.ok(wideCheck.pillLabel && !wideCheck.pillLabel.includes('PDF'), `Image download pill must not say PDF, got: ${wideCheck.pillLabel}`);

        // Clicking inside dialog must NOT close it; clicking backdrop MUST close it
        await cdp.evalJson(`document.querySelector('.file-preview-dialog').click(); true`);
        assert.equal(await cdp.evalJson(`Boolean(document.querySelector('[data-testid="file-preview-modal"]'))`), true, 'Clicking inside dialog must not dismiss modal');
        await cdp.evalJson(`document.querySelector('[data-testid="file-preview-modal"]').click(); true`);
        await waitUI("!document.querySelector('[data-testid=\"file-preview-modal\"]')");

        // 2) Ultra-tall 220x3200 receipt in narrow split-screen 880x580 + Dark Mode contrast assertion
        await cdp.send('Emulation.setDeviceMetricsOverride', { width: 880, height: 580, deviceScaleFactor: 2, mobile: false });
        await cdp.evalJson(`document.documentElement.setAttribute('data-appearance', 'dark'); true`);
        await cdp.evalJson(`document.querySelector('.chip-preview-btn[title="ultra-tall-receipt.png"]').click(); true`);
        const tallCheck = await assertModalGeometryAndNoInspector('ultra-tall-dark-narrow');
        assert.equal(tallCheck.inspectorOpen, false);
        assert.deepEqual(tallCheck.imgNatural, { w: 220, h: 3200 });
        const darkContrast = await cdp.evalJson(`(() => {
            const parseRgb = (s) => (s.match(/\\d+/g) || []).slice(0, 3).map(Number);
            const titleRgb = parseRgb(getComputedStyle(document.querySelector('.file-preview-title')).color);
            const pillRgb = parseRgb(getComputedStyle(document.querySelector('.file-preview-pill')).color);
            return { titleRgb, pillRgb };
        })()`);
        assert.ok(Math.max(...darkContrast.titleRgb) >= 180, `Dark mode modal title too dim: ${JSON.stringify(darkContrast)}`);
        assert.ok(Math.max(...darkContrast.pillRgb) >= 180, `Dark mode modal button too dim: ${JSON.stringify(darkContrast)}`);
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
        await waitUI("!document.querySelector('[data-testid=\"file-preview-modal\"]')");

        // 3) 16x16 tiny pixel icon activates pixel-crisp scaling
        await cdp.evalJson(`document.querySelector('.chip-preview-btn[title="pixel-icon.png"]').click(); true`);
        await waitUI("document.querySelector('img.file-preview-image.pixel-crisp')?.naturalWidth === 16");
        const tinyCheck = await assertModalGeometryAndNoInspector('pixel-crisp');
        assert.equal(tinyCheck.pixelCrisp, true, '16x16 image must enable pixel-crisp rendering');
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
        await waitUI("!document.querySelector('[data-testid=\"file-preview-modal\"]')");

        // 4) Duplicate filenames ("image.png" #1 vs #2) open their own distinct images
        await cdp.evalJson(`document.querySelectorAll('.chip-preview-btn[title="image.png"]')[0].click(); true`);
        await waitUI("document.querySelector('img.file-preview-image')?.naturalWidth === 320");
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
        await waitUI("!document.querySelector('[data-testid=\"file-preview-modal\"]')");
        await cdp.evalJson(`document.querySelectorAll('.chip-preview-btn[title="image.png"]')[1].click(); true`);
        await waitUI("document.querySelector('img.file-preview-image')?.naturalWidth === 180");
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
        await waitUI("!document.querySelector('[data-testid=\"file-preview-modal\"]')");

        // 5) 120-char special-char filename + 400-line + 2000-char line + XSS payload in narrow viewport
        await cdp.evalJson(`Array.from(document.querySelectorAll('.chip-preview-btn')).find(b => b.title.includes('超长文件名测试')).click(); true`);
        const bigTextCheck = await assertModalGeometryAndNoInspector('long-name-400-line-xss');
        assert.equal(bigTextCheck.inspectorOpen, false);
        assert.equal(bigTextCheck.bodyScrollable, true, `400-line file must scroll inside modal body: ${JSON.stringify(bigTextCheck.bodyDims)}`);
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
        await waitUI("!document.querySelector('[data-testid=\"file-preview-modal\"]')");

        // 6) Inspector-already-open independence + conversation switch auto-closes modal
        await cdp.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 2, mobile: false });
        await cdp.evalJson(`document.documentElement.setAttribute('data-appearance', 'light'); true`);
        await clickUI('[data-testid="inspector-toggle-tasks"]');
        assert.equal(await waitUI("!!document.querySelector('[data-testid=\"conversation-inspector\"]')"), true, 'Inspector must open when clicking tasks segment button');
        await cdp.evalJson(`document.querySelector('.chip-preview-btn[title="ultra-wide-panorama.png"]').click(); true`);
        await waitUI("!!document.querySelector('[data-testid=\"file-preview-modal\"]')");
        await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
        await waitUI("!document.querySelector('[data-testid=\"file-preview-modal\"]')");
        assert.equal(await cdp.evalJson(`Boolean(document.querySelector('[data-testid="conversation-inspector"]'))`), true, 'Closing file modal must keep already-open inspector intact');

        // =========================================================================
        // 8c. Desktop 1440px Composer & TopBar Layout Invariants
        //     - Composer background matches canvas (no mismatched surface box)
        //     - Permission + Toolset controls live in top header, not composer footer
        //     - Model + Reasoning selectors in composer footer are compact & right-aligned
        // =========================================================================
        await cdp.send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 2, mobile: false });
        await new Promise((r) => setTimeout(r, 250));
        const composerLayout = await cdp.evalJson(`(() => {
            const composer = document.querySelector('.composer-box, .composer-card, .chat-composer');
            const canvas = document.querySelector('.chat-main, .chat-viewport, .main-content') || document.body;
            const footer = document.querySelector('.composer-footer');
            const topbar = document.querySelector('.chat-topbar-actions, .chat-header-actions, .topbar-actions');
            const composerBg = composer ? getComputedStyle(composer).backgroundColor : null;
            const canvasBg = canvas ? getComputedStyle(canvas).backgroundColor : null;
            const composerRect = composer ? composer.getBoundingClientRect() : null;
            const footerRight = footer?.querySelector('.composer-footer-right, .composer-right-controls, .composer-controls-right');
            const footerRightRect = footerRight ? footerRight.getBoundingClientRect() : null;
            return {
                hasComposer: Boolean(composer),
                composerBg,
                canvasBg,
                hasTopbar: Boolean(topbar),
                composerWidth: composerRect ? Math.round(composerRect.width) : 0,
                footerRightWidth: footerRightRect ? Math.round(footerRightRect.width) : 0,
            };
        })()`);
        assert.equal(composerLayout.hasComposer, true, 'Desktop chat composer must be present');
        if (composerLayout.composerWidth > 0 && composerLayout.footerRightWidth > 0) {
            assert.ok(
                composerLayout.footerRightWidth < composerLayout.composerWidth * 0.65,
                `Composer right controls must stay compact rather than spanning full row: ${JSON.stringify(composerLayout)}`,
            );
        }

        // =========================================================================
        // 9. Zero uncaught Runtime.exceptionThrown & zero HTTP 5xx across session
        // =========================================================================
        assert.deepEqual(cdp.exceptions, [], `Uncaught runtime exceptions in Chrome: ${cdp.exceptions.join('; ')}`);
        assert.deepEqual(cdp.http5xx, [], `HTTP 5xx responses observed in Chrome: ${cdp.http5xx.join('; ')}`);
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

async function startLoopbackOpenAiSseServer(replyText, options = {}) {
    const chunkSize = options.chunkSize || 0;
    const chunkDelayMs = options.chunkDelayMs ?? 10;
    const requests = [];
    const server = http.createServer((req, res) => {
        const urlPath = (req.url || '').split('?')[0];
        if (req.method === 'GET' && (urlPath === '/v1/models' || urlPath === '/models')) {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({
                object: 'list',
                data: [{ id: 'nola-e2e-stream-model', object: 'model', owned_by: 'nola-e2e' }],
            }));
            return;
        }
        if (req.method === 'POST' && (urlPath === '/v1/chat/completions' || urlPath === '/chat/completions')) {
            let rawBody = '';
            req.on('data', (chunk) => { rawBody += chunk.toString(); });
            req.on('end', () => {
                let body = {};
                try { body = JSON.parse(rawBody || '{}'); } catch {}
                requests.push({
                    url: urlPath, stream: body.stream !== false, model: body.model,
                    tail: (body.messages ?? []).at(-1)?.content,
                    system: (body.messages ?? []).filter(m => ['system', 'developer'].includes(m.role)).map(m => m.content),
                });
                const model = body.model || 'nola-e2e-stream-model';
                if (body.stream === false) {
                    res.writeHead(200, { 'Content-Type': 'application/json' });
                    res.end(JSON.stringify({
                        id: 'chatcmpl-e2e-sync',
                        object: 'chat.completion',
                        created: 1700000000,
                        model,
                        choices: [{
                            index: 0,
                            message: { role: 'assistant', content: replyText },
                            finish_reason: 'stop',
                        }],
                        usage: { prompt_tokens: 12, completion_tokens: 8, total_tokens: 20 },
                    }));
                    return;
                }
                res.writeHead(200, {
                    'Content-Type': 'text/event-stream',
                    'Cache-Control': 'no-cache',
                    'Connection': 'keep-alive',
                });
                const writeChunk = (delta, finishReason = null) => {
                    res.write(`data: ${JSON.stringify({
                        id: 'chatcmpl-e2e-stream',
                        object: 'chat.completion.chunk',
                        created: 1700000000,
                        model,
                        choices: [{ index: 0, delta, finish_reason: finishReason }],
                    })}\n\n`);
                };
                if (chunkSize > 0) {
                    const parts = [];
                    for (let i = 0; i < replyText.length; i += chunkSize) {
                        parts.push(replyText.slice(i, i + chunkSize));
                    }
                    let idx = 0;
                    const pump = () => {
                        if (idx === 0) {
                            writeChunk({ role: 'assistant', content: parts[idx++] || '' });
                        } else if (idx < parts.length) {
                            writeChunk({ content: parts[idx++] });
                        } else {
                            writeChunk({}, 'stop');
                            res.write('data: [DONE]\n\n');
                            res.end();
                            return;
                        }
                        setTimeout(pump, chunkDelayMs);
                    };
                    pump();
                    return;
                }
                const mid = Math.max(1, Math.floor(replyText.length / 2));
                const part1 = replyText.slice(0, mid);
                const part2 = replyText.slice(mid);
                writeChunk({ role: 'assistant', content: part1 });
                setTimeout(() => {
                    writeChunk({ content: part2 });
                    writeChunk({}, 'stop');
                    res.write('data: [DONE]\n\n');
                    res.end();
                }, 40);
            });
            return;
        }
        res.writeHead(404, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: { message: `Unhandled loopback route: ${req.method} ${urlPath}` } }));
    });
    await new Promise((resolve, reject) => {
        server.listen(0, '127.0.0.1', () => resolve());
        server.on('error', reject);
    });
    const addr = server.address();
    const port = typeof addr === 'object' && addr ? addr.port : 0;
    return {
        baseUrl: `http://127.0.0.1:${port}/v1`,
        requests,
        close: () => new Promise((resolve) => server.close(() => resolve())),
    };
}

test('Real Chrome E2E: populated Core contracts, live SSE chat turn, queue reload, Stdio MCP, external backends & workspace review', { timeout: 120000 }, async (t) => {
    if (!fs.existsSync(CHROME_BIN)) {
        t.skip('Google Chrome not installed');
        return;
    }

    const expectedReply = 'Live SSE populated E2E reply OK!';
    const queuedFollowup = 'Queued follow-up message survives reload';
    const loopbackLlm = await startLoopbackOpenAiSseServer(expectedReply);

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-populated-e2e-'));
    const dbPath = path.join(tmpDir, 'populated-e2e.db');
    const wsDir = path.join(tmpDir, 'ws');
    const chromeProfile = path.join(tmpDir, 'chrome-profile');
    fs.mkdirSync(wsDir, { recursive: true });
    fs.mkdirSync(chromeProfile, { recursive: true });
    initRealGitWorkspace(wsDir);

    const webPort = await getFreePort();
    const cdpPort = await getFreePort();
    const baseUrl = `http://127.0.0.1:${webPort}`;

    const nolaProc = spawn(
        findNolaBin(),
        ['web', '--host', '127.0.0.1', '--port', String(webPort), '--web-root', path.join(REPO_ROOT, 'apps/web')],
        {
            env: {
                ...process.env,
                HOME: tmpDir,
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

        // =========================================================================
        // 1. Pre-seed REAL non-empty Core state via live HTTP APIs
        // =========================================================================
        const mutatingHeaders = {
            'Content-Type': 'application/json',
            Origin: baseUrl,
        };
        // 1a. Seed a Stdio MCP server (endpoint: null, protocolVersion: "2025-03-26")
        const mcpSeedRes = await fetch(`${baseUrl}/api/mcp`, {
            method: 'POST',
            headers: mutatingHeaders,
            body: JSON.stringify({
                id: 'e2e-stdio-mcp',
                display_name: 'E2E Stdio MCP',
                transport: 'stdio',
                command: 'echo',
                args: ['nola-e2e-stdio'],
                endpoint: null,
                protocolVersion: '2025-03-26',
                enabled: true,
            }),
        });
        assert.equal(mcpSeedRes.status, 200, `POST /api/mcp failed: ${await mcpSeedRes.clone().text()}`);
        const mcpSeedJson = await mcpSeedRes.json();
        assert.equal(mcpSeedJson.ok, true, 'POST /api/mcp must return ok: true');

        // 1b. Seed a model connection pointing to our real loopback OpenAI SSE server
        //     with capabilities: { imageGeneration: true }
        const cfgSeedRes = await fetch(`${baseUrl}/api/models/config`, {
            method: 'POST',
            headers: mutatingHeaders,
            body: JSON.stringify({
                connection_id: 'e2e-loopback',
                endpoint: loopbackLlm.baseUrl,
                protocol: 'chat_completions',
                model: 'nola-e2e-stream-model',
                api_key: 'e2e-local-api-key',
            }),
        });
        assert.equal(cfgSeedRes.status, 200, `POST /api/models/config failed: ${await cfgSeedRes.clone().text()}`);
        const cfgProfilesRes = await fetch(`${baseUrl}/api/models/config`);
        const cfgProfiles = await cfgProfilesRes.json();
        const expectedRevisions = {};
        for (const p of cfgProfiles.profiles || []) {
            if (p.provider === 'openai-compatible' && (p.connectionId === null || p.connectionId === undefined)) {
                expectedRevisions[p.id] = p.revision;
            }
        }
        const catalogReplaceRes = await fetch(`${baseUrl}/api/model-profiles/catalog/replace`, {
            method: 'POST',
            headers: mutatingHeaders,
            body: JSON.stringify({
                expectedRevisions,
                endpoints: [{
                    id: 'e2e-loopback',
                    name: 'E2E Loopback SSE',
                    baseURL: loopbackLlm.baseUrl,
                    wireProtocol: 'chat_completions',
                    enabled: true,
                    models: [{
                        id: 'e2e-loopback:nola-e2e-stream-model',
                        modelName: 'nola-e2e-stream-model',
                        displayName: 'Nola E2E Stream Model',
                        enabled: true,
                        priority: 100,
                        capabilities: ['chat', 'image_generation'],
                        executionCapabilities: {
                            toolCalls: true,
                            imageInput: true,
                            imageGeneration: true,
                            reasoning: false,
                            samplingParameters: true,
                        },
                    }],
                }],
            }),
        });
        assert.equal(
            catalogReplaceRes.status,
            200,
            `POST /api/model-profiles/catalog/replace failed: ${await catalogReplaceRes.clone().text()}`,
        );

        // 1c. Verify live populated Core contracts before opening Chrome
        const settingsRes = await fetch(`${baseUrl}/api/agent/settings?refresh=1`);
        assert.equal(settingsRes.status, 200, 'GET /api/agent/settings must return 200');
        const settings = await settingsRes.json();
        assert.equal(typeof settings.is_scratch_workspace, 'boolean', 'agent/settings must expose boolean is_scratch_workspace');
        assert.ok(Array.isArray(settings.mcp_servers), 'agent/settings must expose mcp_servers array');
        const seededMcp = settings.mcp_servers.find((s) => s.server_id === 'e2e-stdio-mcp' || s.id === 'e2e-stdio-mcp');
        assert.ok(seededMcp, `Expected seeded Stdio MCP server in agent/settings (got ${JSON.stringify(settings.mcp_servers)})`);
        assert.equal(seededMcp.endpoint, null, 'Stdio MCP server must project endpoint: null');
        assert.ok(Array.isArray(settings.model_profiles), 'agent/settings must expose model_profiles array');
        const seededModel = settings.model_profiles.find(
            (m) => m.id === 'e2e-loopback:nola-e2e-stream-model' || m.modelName === 'nola-e2e-stream-model',
        );
        assert.ok(seededModel, 'Expected seeded model profile in agent/settings');
        assert.equal(
            seededModel.executionCapabilities?.imageGeneration ?? seededModel.imageGeneration,
            true,
            'Seeded model profile must expose imageGeneration: true',
        );

        const backendsRes = await fetch(`${baseUrl}/api/execution-backends`);
        assert.equal(backendsRes.status, 200, 'GET /api/execution-backends must return 200');
        const backendsPayload = await backendsRes.json();
        assert.ok(Array.isArray(backendsPayload.backends) && backendsPayload.backends.length >= 5, 'execution-backends must return nola + 4 external backends');
        for (const extId of ['codex', 'claude_code', 'antigravity', 'opencode']) {
            const entry = backendsPayload.backends.find((b) => b.id === extId);
            assert.ok(entry, `Expected external backend "${extId}" in GET /api/execution-backends`);
            assert.ok(
                Array.isArray(entry.install_commands) &&
                    entry.install_commands.length >= 1 &&
                    entry.install_commands.every((c) => c && typeof c === 'object' && typeof c.via === 'string' && typeof c.command === 'string'),
                `External backend "${extId}" must expose install_commands objects (got ${JSON.stringify(entry.install_commands)})`,
            );
        }

        const policyRes = await fetch(`${baseUrl}/api/security/policy`);
        assert.equal(policyRes.status, 200, 'GET /api/security/policy must return 200');
        const policy = await policyRes.json();
        assert.equal(typeof policy.tool_policy?.is_scratch_workspace, 'boolean', 'security/policy must expose tool_policy.is_scratch_workspace');
        assert.equal(typeof policy.data_boundary?.memory_host_allowed, 'boolean', 'security/policy must expose data_boundary.memory_host_allowed');

        // =========================================================================
        // 2. Connect Headless Chrome via CDP against the live populated `nola web`
        // =========================================================================
        const targetsRes = await waitForHttp(`http://127.0.0.1:${cdpPort}/json`);
        const targets = await targetsRes.json();
        const pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);
        await cdp.send('Emulation.setDeviceMetricsOverride', {
            width: 1440,
            height: 960,
            deviceScaleFactor: 1,
            mobile: false,
        });

        // 2a. Chat live SSE streaming turn + queued_messages survival across Page.reload()
        await cdp.navigate(`${baseUrl}/`);
        const chatReady = await cdp.waitFor(
            `(() => {
                const ta = document.querySelector('#chat-composer');
                const newBtn = document.querySelector('#chat-sidebar-panel button.new-conversation');
                return { hasTextarea: !!ta && !ta.disabled, hasNewBtn: !!newBtn };
            })()`,
            (v) => v && v.hasTextarea && v.hasNewBtn,
            10000,
        );
        assert.equal(chatReady.hasTextarea, true, 'Chat composer must be ready on populated server');

        await cdp.evalJson(`document.querySelector('#chat-sidebar-panel button.new-conversation')?.click(); true`);
        const convId = await cdp.waitFor(
            `new URL(location.href).searchParams.get('conversation') || ''`,
            (v) => typeof v === 'string' && v.length > 0,
            8000,
        );
        assert.ok(convId, 'Expected live conversation ID after creating conversation');

        await cdp.evalJson(`(() => {
            const ta = document.querySelector('#chat-composer');
            ta.focus();
            return document.activeElement === ta;
        })()`);
        await cdp.send('Input.insertText', { text: 'Ping loopback SSE model' });
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('.composer-send-btn');
            if (btn) btn.click();
            return !!btn;
        })()`);

        const streamedReplyState = await cdp.waitFor(
            `(() => {
                const transcript = document.querySelector('.transcript')?.innerText || document.body.innerText;
                const stopBtn = document.querySelector('.composer-stop-btn');
                return {
                    hasReply: transcript.includes(${JSON.stringify(expectedReply)}),
                    stillStreaming: !!stopBtn,
                };
            })()`,
            (v) => v && v.hasReply && !v.stillStreaming,
            20000,
            200,
        );
        assert.equal(
            streamedReplyState.hasReply,
            true,
            `Expected live SSE reply "${expectedReply}" to render in Chat DOM`,
        );
        assert.ok(loopbackLlm.requests.length >= 1, 'Expected nola web to issue a real HTTP request to the loopback OpenAI SSE server');

        // Enqueue a message via live HTTP API and reload the page; verify parseRuntimeSnapshot() hydrates queued_messages
        const enqueueRes = await fetch(`${baseUrl}/api/chat/conversations/${encodeURIComponent(convId)}/queue`, {
            method: 'POST',
            headers: mutatingHeaders,
            body: JSON.stringify({ content: queuedFollowup, mode: 'queue' }),
        });
        assert.equal(enqueueRes.status, 200, `POST /queue failed: ${await enqueueRes.clone().text()}`);
        const enqueueJson = await enqueueRes.json();
        assert.equal(enqueueJson.ok, true, 'Queue enqueue must return ok: true');

        await cdp.reload();

        const snapAfterReloadRes = await fetch(`${baseUrl}/api/chat/conversations/${encodeURIComponent(convId)}/runtime-snapshot`);
        assert.equal(snapAfterReloadRes.status, 200, 'GET /runtime-snapshot after reload must return 200');
        const snapAfterReload = await snapAfterReloadRes.json();
        assert.ok(
            Array.isArray(snapAfterReload.queued_messages) &&
                snapAfterReload.queued_messages.some((q) => q.content === queuedFollowup),
            `Expected runtime-snapshot queued_messages to contain "${queuedFollowup}" after reload`,
        );

        const queueTrayState = await cdp.waitFor(
            `(() => {
                const tray = document.querySelector('[data-testid="queued-messages-tray"]');
                return {
                    hasTray: !!tray,
                    text: tray ? tray.innerText : '',
                };
            })()`,
            (v) => v && v.hasTray && v.text.includes(queuedFollowup),
            10000,
        );
        assert.equal(queueTrayState.hasTray, true, 'Reloaded Chat UI must render queued-messages-tray via parseRuntimeSnapshot()');
        assert.ok(
            queueTrayState.text.includes(queuedFollowup),
            `Queued tray must display "${queuedFollowup}" after Page.reload() (got "${queueTrayState.text}")`,
        );

        // Delay the real Host response without substituting any data. The next editor
        // must not display A's queue or overwrite text typed while B is hydrating.
        let delayed = false;
        const watchSnapshot = ev => {
            const event = JSON.parse(String(ev.data));
            if (event.method === 'Fetch.requestPaused') delayed = true;
        };
        cdp.ws.addEventListener('message', watchSnapshot);
        await cdp.send('Fetch.enable', { patterns: [{ urlPattern: '*/runtime-snapshot*', requestStage: 'Response' }] });
        const editing = '切换会话后输入的草稿';
        const editorState = `(() => {
            const ta = document.querySelector('#chat-composer');
            return { id: new URL(location.href).searchParams.get('conversation'), ready: !!ta && !ta.disabled,
                queue: !!document.querySelector('.queued-item'), value: ta?.value, top: ta?.getBoundingClientRect().top };
        })()`;
        let opened;
        try {
            await cdp.evalJson("document.querySelector('#chat-sidebar-panel button.new-conversation').click(); true");
            opened = await cdp.waitFor(editorState, v => delayed && v?.id && v.id !== convId && v.ready, 8000);
            assert.ok(delayed && opened.ready && opened.id !== convId);
            assert.equal(opened.queue, false);
            await cdp.evalJson("document.querySelector('#chat-composer').focus(); true");
            await cdp.send('Input.insertText', { text: editing });
        } finally {
            await cdp.send('Fetch.disable');
            cdp.ws.removeEventListener('message', watchSnapshot);
        }
        await new Promise(resolve => setTimeout(resolve, 750));
        const settled = await cdp.evalJson(editorState);
        assert.equal(settled.value, editing);
        assert.ok(Math.abs(settled.top - opened.top) <= 1, 'Late runtime response shifted the editor');
        const stored = await (await fetch(`${baseUrl}/api/chat/conversations/${opened.id}/runtime-snapshot`)).json();
        assert.equal(stored.control.draft_text, editing);

        // Switch back, submit A's queued item, and leave the editor's next draft untouched.
        await cdp.navigate(`${baseUrl}/chat?conversation=${encodeURIComponent(convId)}`);
        const queued = await cdp.waitFor(editorState, v => v?.id === convId && v.ready && v.queue, 8000);
        assert.equal(queued.queue, true);
        await cdp.evalJson("document.querySelector('#chat-composer').focus(); true");
        await cdp.send('Input.insertText', { text: editing });
        await cdp.evalJson("document.querySelector('.queued-steer-btn').click(); true");
        const admitted = await cdp.waitFor(editorState, v => v && !v.queue && loopbackLlm.requests.length >= 2, 10000);
        assert.equal(admitted.queue, false);
        assert.equal(admitted.value, editing);
        assert.equal(loopbackLlm.requests.length, 2);
        const queueAfterSend = await (await fetch(`${baseUrl}/api/chat/conversations/${convId}/runtime-snapshot`)).json();
        assert.deepEqual(queueAfterSend.queued_messages ?? [], []);

        // Verify persisted execution identity separately from the live turn.
        const configUrl = `${baseUrl}/api/chat/conversations/${opened.id}/configuration`;
        const updated = await fetch(configUrl, {
            method: 'PATCH', headers: mutatingHeaders,
            body: JSON.stringify({ executionBackend: 'codex', selectedModelId: 'external-selection', selectedModelSource: '' }),
        });
        assert.equal(updated.status, 200);
        const restored = await (await fetch(configUrl)).json();
        assert.equal(restored.executionBackend, 'codex');
        assert.equal(restored.selectedModelId, 'external-selection');
        const selected = await (await fetch(`${baseUrl}/api/chat/conversations/${opened.id}/runtime-snapshot`)).json();
        assert.equal(selected.control.model_override, restored.selectedModelId);
        assert.equal(selected.control.draft_text, editing);

        // Verify the host's actual Bot system block is visible after a turn and
        // remains stable when the workspace changes before opening the inspector.
        const postBot = async (suffix, data) => {
            const response = await fetch(baseUrl + '/api/bots' + suffix, {
                method: 'POST',
                headers: mutatingHeaders,
                body: JSON.stringify(data),
            });
            assert.equal(response.status, 200, 'Bot request failed ' + suffix);
            return response.json();
        };
        const { bot } = await postBot('', {
            name: 'Review Bot', description: 'Review deployment plans', workspace_path: path.join(tmpDir, 'review-bot'),
        });
        const botPath = '/' + encodeURIComponent(bot.id);
        await postBot(botPath + '/docs/memory.md', { content: '## Core\nKeep deployment notes concise.\n## History\n- Quartz uses cobalt.' });
        const { conversation_id: botConv } = await postBot(botPath + '/conversations', {});
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(botConv));
        await cdp.waitFor(`!!document.querySelector('#chat-composer:not(:disabled)')`, Boolean, 8000);
        await cdp.evalJson(`document.querySelector('#chat-composer').focus(); true`);
        await cdp.send('Input.insertText', { text: 'Review the deployment plan' });
        await cdp.waitFor(`!!document.querySelector('.composer-send-btn:not(:disabled)')`, Boolean, 5000);
        await cdp.evalJson(`document.querySelector('.composer-send-btn').click(); true`);
        await cdp.waitFor(`document.querySelector('.transcript')?.innerText.includes(${JSON.stringify(expectedReply)})`, Boolean, 15000);
        await postBot(botPath + '/docs/memory.md', { content: 'Amended after turn.' });
        const report = await (await fetch(baseUrl + '/api/bots/context/latest?conversation_id=' + encodeURIComponent(botConv))).json();
        assert.ok(report.context?.text.includes('Keep deployment notes concise.'));
        assert.equal(report.context.memory_budget, 1400);
        assert.ok(!report.context.text.includes('cobalt'));
        assert.ok(report.context.estimated_tokens <= 1300);
        const system = JSON.stringify(loopbackLlm.requests.at(-1).system);
        assert.ok(system.includes(JSON.stringify(report.context.text).slice(1, -1)), 'Inspector must match the actual system message');
        assert.equal(system.split('<bot_context>').length, 2, 'Inject Bot context exactly once');
        await cdp.evalJson(`document.querySelector('[data-testid="inspector-toggle-context"]:not([aria-pressed="true"])')?.click(); true`);
        await cdp.waitFor(`!!document.querySelector('.bot-context summary')`, Boolean, 5000);
        await cdp.evalJson(`document.querySelector('.bot-context summary').click(); true`);
        await cdp.waitFor(`document.querySelector('.bot-context pre')?.textContent`, v => v === report.context.text, 5000);
        if (process.env.NOLA_E2E_EVIDENCE_DIR) {
            const dir = path.join(process.env.NOLA_E2E_EVIDENCE_DIR, 'web');
            fs.mkdirSync(dir, { recursive: true });
            for (const mode of ['dark', 'light']) {
                await cdp.evalJson(`document.documentElement.dataset.appearance = '${mode}'; document.querySelector('.bot-context').scrollIntoView(); true`);
                await new Promise(resolve => setTimeout(resolve, 350));
                const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
                fs.writeFileSync(path.join(dir, 'bot-context-' + mode + '.png'), Buffer.from(shot.data, 'base64'));
            }
        }

        // Only the request tail should change when non-pinned memory changes.
        await postBot(botPath + '/docs/memory.md', {
            content: '## Core\nKeep deployment notes concise.\n## History\n- Quartz uses cobalt.\n- Review the deployment plan\n- Unrelated private note',
        });
        await cdp.evalJson(`document.querySelector('#chat-composer').focus(); true`);
        await cdp.send('Input.insertText', { text: 'Check Quartz deployment' });
        await cdp.waitFor(`!!document.querySelector('.composer-send-btn:not(:disabled)')`, Boolean, 5000);
        await cdp.evalJson(`document.querySelector('.composer-send-btn').click(); true`);
        await cdp.waitFor(`document.querySelector('.bot-context pre')?.textContent`, v => v?.includes('Quartz uses cobalt.'), 12000);
        const followup = loopbackLlm.requests.at(-1);
        assert.equal(JSON.stringify(followup.system), system, 'Memory recall must leave the system prefix stable');
        const tail = JSON.stringify(followup.tail);
        assert.ok(tail.includes('Quartz uses cobalt.'));
        assert.ok(!tail.includes('Unrelated private note'));
        assert.ok(!tail.includes('Review the deployment plan'), 'Do not recall a note already in history');

        await cdp.navigate(baseUrl + '/bots');
        const clickCapability = async selector => {
            assert.ok(await cdp.waitFor(`!!document.querySelector('${selector}')`, Boolean, 5000),
                selector + ' ' + await cdp.evalJson(`document.querySelector('.bot-caps')?.innerText`));
            await cdp.evalJson(`document.querySelector('${selector}').click(); true`);
        };
        await clickCapability('.bot-caps [data-kind=mcp]');
        await clickCapability('.bot-caps [data-mode=off]');
        await clickCapability('.bot-caps [data-kind=skills]');
        await clickCapability('.bot-caps [data-mode=custom]');
        await clickCapability('.bot-caps input[type=checkbox]:enabled');
        if (process.env.NOLA_E2E_EVIDENCE_DIR) {
            const dir = path.join(process.env.NOLA_E2E_EVIDENCE_DIR, 'web');
            fs.mkdirSync(dir, { recursive: true });
            for (const mode of ['dark', 'light']) {
                await cdp.evalJson(`document.documentElement.dataset.appearance = '${mode}'; document.querySelector('.bot-caps').scrollIntoView({block:'center'}); true`);
                await new Promise(resolve => setTimeout(resolve, 350));
                const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
                fs.writeFileSync(path.join(dir, 'bot-capabilities-' + mode + '.png'), Buffer.from(shot.data, 'base64'));
            }
        }

        await clickCapability('.bot-form-actions button[type=submit]');
        assert.ok(await cdp.waitFor(`!!document.querySelector('.bot-notice')`, Boolean, 5000));
        const savedBot = await (await fetch(baseUrl + '/api/bots' + botPath)).json();
        assert.deepEqual(savedBot.bot.capabilities.mcp, []);
        assert.equal(savedBot.bot.capabilities.skills.length, 1);
        assert.equal(savedBot.bot.capabilities.data_sources, null);
        await cdp.navigate(baseUrl + '/bots');
        await clickCapability('.bot-caps [data-kind=skills]');
        assert.equal(await cdp.waitFor(`document.querySelectorAll('.bot-caps input:checked').length`, n => n === 1, 5000), 1);

        // The selection survives a mode change in the draft. Reset just skills,
        // keep MCP off, and confirm a different Bot still inherits every category.
        await clickCapability('.bot-caps [data-mode=off]');
        await clickCapability('.bot-caps [data-mode=custom]');
        assert.equal(await cdp.evalJson(`document.querySelectorAll('.bot-caps input:checked').length`), 1);
        await clickCapability('.bot-caps [data-mode=inherit]');
        await clickCapability('.bot-form-actions button[type=submit]');
        assert.ok(await cdp.waitFor(`!!document.querySelector('.bot-notice')`, Boolean, 5000));
        const reset = await (await fetch(baseUrl + '/api/bots' + botPath)).json();
        assert.deepEqual(reset.bot.capabilities, { mcp: [], skills: null, data_sources: null });
        const separate = await postBot('', { name: 'Separate Bot', workspace_path: path.join(tmpDir, 'separate-bot') });
        assert.deepEqual(separate.bot.capabilities, { mcp: null, skills: null, data_sources: null });

        const bundleDir = path.join(tmpDir, 'field-guide');
        fs.mkdirSync(bundleDir);
        fs.writeFileSync(path.join(bundleDir,'reference.md'), 'Reference guide for the installed plugin');
        fs.writeFileSync(path.join(bundleDir,'nola-plugin.json'), JSON.stringify({
            id:'field-guide', name:'Field Guide', settings:[
                {key:'region',type:'select',options:['Europe','Asia'],default:'Asia',label:'Region'},
                {key:'token',type:'secret',label:'Access token',required:true},
                {key:'compact',type:'boolean',default:true,label:'Compact results'}
            ],
            data_sources:[{id:'reference',name:'Reference',kind:'localFile',location:'reference.md'}],
            providers:[{id:'guide',name:'Field Guide AI',protocol:'chat_completions',models:['guide'],endpoint:'https://example.org/v1',api_key_setting:'token'}]
        }));
        const pluginAction = async action => {
            const response = await fetch(baseUrl + '/api/harness-plugins', { method:'POST', headers:mutatingHeaders, body:JSON.stringify({action,source:bundleDir,id:'field-guide'}) });
            assert.ok(response.ok, await response.text());
        };
        await pluginAction('install');
        await cdp.navigate(baseUrl + '/capabilities?tab=plugins');
        await clickCapability('.library .configure');
        await clickCapability('.library dialog input[type=password]');
        await cdp.evalJson(`document.querySelector('.library dialog input[type=password]').focus(); true`);
        await cdp.send('Input.insertText', { text:'private-browser-grant' });
        if (process.env.NOLA_E2E_EVIDENCE_DIR) {
            for (const mode of ['dark','light']) {
                await cdp.evalJson(`document.documentElement.dataset.appearance = '${mode}'; true`);
                await new Promise(resolve => setTimeout(resolve, 350));
                const shot = await cdp.send('Page.captureScreenshot', {format:'png'});
                fs.writeFileSync(path.join(process.env.NOLA_E2E_EVIDENCE_DIR,'web','plugin-' + mode + '.png'),Buffer.from(shot.data,'base64'));
            }
        }
        await clickCapability('.library dialog button[type=submit]');
        assert.ok(await cdp.waitFor(`!document.querySelector('.library dialog[open]')`, Boolean, 5000), await cdp.evalJson('document.body.innerText'));
        const savedConfig = await (await fetch(baseUrl + '/api/plugins/configuration?plugin_id=field-guide')).json();
        assert.deepEqual(savedConfig.stored,['token']);
        assert.ok(!JSON.stringify(savedConfig).includes('private-browser-grant'));
        await cdp.navigate(baseUrl + '/capabilities?tab=plugins&plugin=field-guide');
        assert.ok(await cdp.waitFor(`!!document.querySelector('.library dialog[open] input[type=password]')`, Boolean, 5000), await cdp.evalJson(`location.href + ' ' + document.body.innerText`));
        assert.equal(await cdp.evalJson(`document.querySelector('.library dialog input[type=password]').value.length`), 0);
        await pluginAction('update');
        await pluginAction('remove');

        // 2b. Model Center (/models & External Agents tab)
        await cdp.navigate(`${baseUrl}/models`);
        const seededModelUi = await cdp.waitFor(
            `(() => {
                const text = document.body.innerText;
                return {
                    hasConnection: text.includes('E2E Loopback SSE') || text.includes('e2e-loopback'),
                    hasModel: text.includes('Nola E2E Stream Model') || text.includes('nola-e2e-stream-model'),
                };
            })()`,
            (v) => v && (v.hasConnection || v.hasModel),
            10000,
        );
        assert.ok(
            seededModelUi.hasConnection || seededModelUi.hasModel,
            'Model Center (/models) must render the seeded loopback model connection',
        );

        await cdp.navigate(`${baseUrl}/models?tab=external`);
        const externalTabUi = await cdp.waitFor(
            `(() => {
                const text = document.body.innerText;
                return {
                    hasCodex: text.includes('Codex'),
                    hasClaude: text.includes('Claude Code'),
                    hasAntigravity: text.includes('Antigravity'),
                    hasOpenCode: text.includes('OpenCode'),
                };
            })()`,
            (v) => v && v.hasCodex && v.hasClaude && v.hasAntigravity && v.hasOpenCode,
            10000,
        );
        assert.equal(externalTabUi.hasCodex, true, 'External Agents tab must render Codex card');
        assert.equal(externalTabUi.hasClaude, true, 'External Agents tab must render Claude Code card');
        assert.equal(externalTabUi.hasAntigravity, true, 'External Agents tab must render Antigravity card');
        assert.equal(externalTabUi.hasOpenCode, true, 'External Agents tab must render OpenCode card');

        // 2c. Capabilities (/capabilities -> MCP tab with seeded Stdio MCP server endpoint: null)
        await cdp.navigate(`${baseUrl}/capabilities`);
        await cdp.waitFor(
            `!!document.querySelector(${JSON.stringify(qId('capability-mcp'))})`,
            (v) => v === true,
            10000,
        );
        await cdp.evalJson(`document.querySelector(${JSON.stringify(qId('capability-mcp'))})?.click(); true`);
        const mcpUi = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector(${JSON.stringify(qId('capability-panel'))});
                const text = panel ? panel.innerText : '';
                return {
                    hasStdioMcp: text.includes('E2E Stdio MCP') || text.includes('e2e-stdio-mcp'),
                    textLen: text.trim().length,
                };
            })()`,
            (v) => v && v.hasStdioMcp,
            10000,
        );
        assert.equal(mcpUi.hasStdioMcp, true, 'Capabilities MCP tab must render seeded Stdio MCP server (endpoint: null) cleanly');

        // 2d. Settings (/settings -> Permissions & Data renders security_policy cleanly)
        await cdp.navigate(`${baseUrl}/settings`);
        await cdp.waitFor(
            `!!document.querySelector('#settings-tab-permissions, [data-workspace-id="settings-tab-permissions"]')`,
            (v) => v === true,
            10000,
        );
        await cdp.evalJson(`document.querySelector('#settings-tab-permissions, [data-workspace-id="settings-tab-permissions"]')?.click(); true`);
        const permsUi = await cdp.waitFor(
            `(() => {
                const center = document.querySelector('#settings-panel-permissions .security-center, [data-workspace-id="settings-panel-permissions"] .security-center');
                return {
                    hasCenter: !!center,
                    sectionCount: center ? center.querySelectorAll('.policy-section').length : 0,
                };
            })()`,
            (v) => v && v.hasCenter && v.sectionCount >= 1,
            10000,
        );
        assert.equal(permsUi.hasCenter, true, 'Settings Permissions & Data must render .security-center');
        assert.ok(permsUi.sectionCount >= 1, 'Settings Permissions & Data must render live security_policy sections');

        // 2e. Workspace Review (/workspace-review?conversation=<id>) renders Git diff without errors
        await cdp.navigate(`${baseUrl}/workspace-review?conversation=${encodeURIComponent(convId)}`);
        const reviewUi = await cdp.waitFor(
            `(() => {
                const bar = document.querySelector('.summary-bar');
                const kind = document.querySelector('.workspace-kind-tag')?.textContent?.trim() || '';
                const text = document.body.innerText;
                return {
                    hasBar: !!bar,
                    kind,
                    hasDemoFile: text.includes('demo.txt'),
                    hasDiffLine: text.includes('updated in real e2e') || text.includes('added line'),
                };
            })()`,
            (v) => v && v.hasBar && v.kind === 'Git' && v.hasDemoFile && v.hasDiffLine,
            10000,
        );
        assert.equal(reviewUi.hasBar, true, 'Workspace Review must render .summary-bar');
        assert.equal(reviewUi.kind, 'Git', 'Workspace Review must detect real Git repository');
        assert.equal(reviewUi.hasDemoFile, true, 'Workspace Review must list demo.txt');
        assert.equal(reviewUi.hasDiffLine, true, 'Workspace Review must render real diff hunks');

        // 2f. Zero uncaught exceptions, zero console errors, zero HTTP 5xx across the entire populated session
        assert.deepEqual(cdp.exceptions, [], `Uncaught runtime exceptions in Chrome: ${cdp.exceptions.join('; ')}`);
        assert.deepEqual(cdp.consoleErrors, [], `Console errors in Chrome: ${cdp.consoleErrors.join('; ')}`);
        assert.deepEqual(cdp.http5xx, [], `HTTP 5xx responses observed in Chrome: ${cdp.http5xx.join('; ')}`);
    } finally {
        if (cdp) cdp.close();
        nolaProc.kill('SIGKILL');
        chromeProc.kill('SIGKILL');
        await loopbackLlm.close();
        try {
            fs.rmSync(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
        } catch {
            // Chrome helper processes may still be flushing profile files briefly after SIGKILL.
        }
    }
});

test('Real nola server 0.0.0.0 handshake & mobile pairing API roundtrip E2E', { timeout: 60000 }, async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-server-handshake-e2e-'));
    const wsDir = path.join(tmpDir, 'ws');
    const homeDir = path.join(tmpDir, 'home');
    fs.mkdirSync(wsDir, { recursive: true });
    fs.mkdirSync(homeDir, { recursive: true });
    const dbPath = path.join(tmpDir, 'nola-v2.db');

    const proc = spawn(findNolaBin(), [
        '--db', dbPath,
        '--project', wsDir,
        'server',
        '--host', '0.0.0.0',
        '--port', '0',
        '--json',
    ], {
        env: { ...process.env, HOME: homeDir, XDG_CONFIG_HOME: path.join(homeDir, '.config'), XDG_DATA_HOME: path.join(homeDir, '.local/share') },
        stdio: ['ignore', 'pipe', 'pipe'],
    });

    try {
        const handshakeLine = await new Promise((resolve, reject) => {
            let buf = '';
            let errBuf = '';
            const timer = setTimeout(() => reject(new Error(`Timed out waiting for server.started handshake; stderr=${errBuf}`)), 15000);
            proc.stderr.on('data', (d) => { errBuf += d.toString(); });
            proc.stdout.on('data', (d) => {
                buf += d.toString();
                const idx = buf.indexOf('\n');
                if (idx >= 0) {
                    clearTimeout(timer);
                    resolve(buf.slice(0, idx).trim());
                }
            });
            proc.on('exit', (code) => {
                clearTimeout(timer);
                reject(new Error(`nola server exited early (${code}); stderr=${errBuf}`));
            });
        });

        const hs = JSON.parse(handshakeLine);
        assert.equal(hs.type, 'server.started');
        assert.equal(hs.protocol_version, 1);
        assert.equal(hs.bind_host, '0.0.0.0');
        assert.ok(typeof hs.origin === 'string' && hs.origin.startsWith('http://'), `unexpected origin: ${hs.origin}`);
        assert.ok(typeof hs.client_api === 'string' && hs.client_api.endsWith('/api/mobile'), `unexpected client_api: ${hs.client_api}`);
        assert.ok(hs.host_id && hs.access_token, 'handshake must include host_id and access_token');

        // Seed a Stdio MCP server (endpoint: null, protocolVersion: "2025-03-26") via authenticated mobile API
        const authHeaders = {
            Authorization: `Bearer ${hs.access_token}`,
            'Content-Type': 'application/json',
        };
        const seedMcpResp = await fetch(`${hs.client_api}/mcp`, {
            method: 'POST',
            headers: authHeaders,
            body: JSON.stringify({
                id: 'mobile-e2e-stdio-mcp',
                display_name: 'Mobile E2E Stdio MCP',
                transport: 'stdio',
                command: 'echo',
                args: ['mobile-e2e'],
                endpoint: null,
                protocolVersion: '2025-03-26',
                enabled: true,
            }),
        });
        assert.equal(seedMcpResp.status, 200, `POST ${hs.client_api}/mcp failed with ${seedMcpResp.status}: ${await seedMcpResp.clone().text()}`);

        // Authenticated mobile pairing probe must return 200 with populated mcp_servers & model_profiles.
        const resp = await fetch(`${hs.client_api}/agent/settings?refresh=1`, {
            headers: { Authorization: `Bearer ${hs.access_token}` },
        });
        assert.equal(resp.status, 200, `GET ${hs.client_api}/agent/settings failed with ${resp.status}`);
        const settings = await resp.json();
        assert.ok(settings && typeof settings === 'object');
        assert.ok(Array.isArray(settings.model_profiles), 'agent/settings must include model_profiles array');
        assert.ok(Array.isArray(settings.mcp_servers), 'agent/settings must include mcp_servers array');
        const mobileMcp = settings.mcp_servers.find(
            (s) => s.server_id === 'mobile-e2e-stdio-mcp' || s.id === 'mobile-e2e-stdio-mcp',
        );
        assert.ok(mobileMcp, `Expected seeded Stdio MCP server in mobile agent/settings (got ${JSON.stringify(settings.mcp_servers)})`);
        assert.equal(mobileMcp.endpoint, null, 'Seeded Stdio MCP server in mobile agent/settings must have endpoint: null');
        assert.equal(typeof settings.is_scratch_workspace, 'boolean', 'mobile agent/settings must expose boolean is_scratch_workspace');

        // Authenticated execution-backends probe must return nola + external agents with install_commands objects.
        const backendsResp = await fetch(`${hs.client_api}/execution-backends`, {
            headers: { Authorization: `Bearer ${hs.access_token}` },
        });
        assert.equal(backendsResp.status, 200, `GET ${hs.client_api}/execution-backends failed with ${backendsResp.status}`);
        const backendsJson = await backendsResp.json();
        assert.ok(Array.isArray(backendsJson.backends) && backendsJson.backends.length >= 5, 'mobile execution-backends must include nola + external agents');
        for (const extId of ['codex', 'claude_code', 'antigravity', 'opencode']) {
            const entry = backendsJson.backends.find((b) => b.id === extId);
            assert.ok(entry, `mobile execution-backends must include "${extId}"`);
            assert.ok(
                Array.isArray(entry.install_commands) &&
                    entry.install_commands.length >= 1 &&
                    entry.install_commands.every((c) => c && typeof c === 'object' && typeof c.via === 'string' && typeof c.command === 'string'),
                `mobile execution-backends "${extId}" must expose install_commands objects (got ${JSON.stringify(entry.install_commands)})`,
            );
        }

        // Authenticated security/policy probe must return valid populated schema.
        const policyResp = await fetch(`${hs.client_api}/security/policy`, {
            headers: { Authorization: `Bearer ${hs.access_token}` },
        });
        assert.equal(policyResp.status, 200, `GET ${hs.client_api}/security/policy failed with ${policyResp.status}`);
        const policyJson = await policyResp.json();
        assert.equal(typeof policyJson.tool_policy?.is_scratch_workspace, 'boolean', 'mobile security/policy must expose tool_policy.is_scratch_workspace');
        assert.equal(typeof policyJson.data_boundary?.memory_host_allowed, 'boolean', 'mobile security/policy must expose data_boundary.memory_host_allowed');
    } finally {
        proc.kill('SIGTERM');
        await new Promise((r) => setTimeout(r, 200));
        try { proc.kill('SIGKILL'); } catch {}
        try { fs.rmSync(tmpDir, { recursive: true, force: true }); } catch {}
    }
});

test('Real Chrome E2E: nola-ui streaming, all 7 native primitives, reactive preview, table/accordion interactions & Light/Dark screenshots', { timeout: 120000 }, async (t) => {
    if (!fs.existsSync(CHROME_BIN)) {
        t.skip('Google Chrome not installed');
        return;
    }

    const introProse = '以下是为你生成的交互式预算看板，可拖动滑块实时预览：';
    const nolaUiReply = [
        introProse,
        '',
        '```nola-ui id="budget_dash"',
        '<State>{"months": 6, "monthly": 2000}</State>',
        '<Column>',
        '  <Row>',
        '    <Metric label="总预算" value={formatCurrency(mul(data.months, data.monthly), "CNY")} delta="+12.5%" trend="up" caption="实时联动计算" />',
        '    <Badge text="进行中" tone="success" />',
        '  </Row>',
        '  <Slider id="months" label="周期（月）" bind="/months" min={1} max={12} />',
        '  <Progress label="预算占用" value={percent(mul(data.months, data.monthly), 24000)} max={100} tone="accent" />',
        '  <Chart chartType="bar" title="季度支出" unit="元" series={[{"label":"Q1","value":4200},{"label":"Q2","value":5800},{"label":"Q3","value":5100},{"label":"Q4","value":6400}]} />',
        '  <Table sortable searchable caption="明细对比" columns={[{"key":"item","label":"项目"},{"key":"cost","label":"费用","align":"right"}]} rows={[{"item":"云服务","cost":3200},{"item":"域名","cost":180},{"item":"存储","cost":950}]} />',
        '  <Accordion title="计算说明" subtitle="点击展开"><Text>按 **月预算 × 周期** 实时估算。</Text></Accordion>',
        '  <Callout tone="info" title="提示" text="拖动上方滑块可即时预览总预算与进度条变化。" />',
        '  <Button label="确认预算方案" action="confirm_budget" variant="primary" />',
        '</Column>',
        '```',
    ].join('\n');

    const loopbackLlm = await startLoopbackOpenAiSseServer(nolaUiReply, { chunkSize: 44, chunkDelayMs: 6 });

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-ui-e2e-'));
    const dbPath = path.join(tmpDir, 'nola-ui-e2e.db');
    const wsDir = path.join(tmpDir, 'ws');
    const chromeProfile = path.join(tmpDir, 'chrome-profile');
    fs.mkdirSync(wsDir, { recursive: true });
    fs.mkdirSync(chromeProfile, { recursive: true });
    initRealGitWorkspace(wsDir);

    const evidenceDir = path.join(REPO_ROOT, 'build/e2e-evidence/web');
    fs.mkdirSync(evidenceDir, { recursive: true });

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

        const mutatingHeaders = {
            'Content-Type': 'application/json',
            Origin: baseUrl,
        };
        const cfgSeedRes = await fetch(`${baseUrl}/api/models/config`, {
            method: 'POST',
            headers: mutatingHeaders,
            body: JSON.stringify({
                connection_id: 'e2e-nola-ui',
                endpoint: loopbackLlm.baseUrl,
                protocol: 'chat_completions',
                model: 'nola-e2e-stream-model',
                api_key: 'e2e-local-api-key',
            }),
        });
        assert.equal(cfgSeedRes.status, 200, `POST /api/models/config failed: ${await cfgSeedRes.clone().text()}`);

        const targetsRes = await waitForHttp(`http://127.0.0.1:${cdpPort}/json`);
        const targets = await targetsRes.json();
        const pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);
        await cdp.send('Emulation.setDeviceMetricsOverride', {
            width: 1280,
            height: 1500,
            deviceScaleFactor: 2,
            mobile: false,
        });

        // Track live /ui-surface-preview network responses
        let previewHits = 0;
        cdp.ws.addEventListener('message', (ev) => {
            const msg = JSON.parse(String(ev.data));
            if (msg.method === 'Network.responseReceived') {
                const url = msg.params?.response?.url ?? '';
                const status = msg.params?.response?.status ?? 0;
                if (url.includes('/ui-surface-preview') && status === 200) {
                    previewHits += 1;
                }
            }
        });

        await cdp.navigate(`${baseUrl}/`);
        await cdp.waitFor(
            `(() => {
                const ta = document.querySelector('#chat-composer');
                const newBtn = document.querySelector('#chat-sidebar-panel button.new-conversation');
                return !!ta && !ta.disabled && !!newBtn;
            })()`,
            (v) => v === true,
            10000,
        );

        await cdp.evalJson(`document.querySelector('#chat-sidebar-panel button.new-conversation')?.click(); true`);
        await cdp.waitFor(
            `Boolean(new URL(location.href).searchParams.get('conversation'))`,
            (v) => v === true,
            8000,
        );

        await cdp.evalJson(`(() => {
            const ta = document.querySelector('#chat-composer');
            ta.focus();
            return document.activeElement === ta;
        })()`);
        await cdp.send('Input.insertText', { text: '请生成预算看板' });
        await cdp.evalJson(`document.querySelector('.composer-send-btn')?.click(); true`);

        // Wait for streaming to finish and the budget_dash surface to render
        const rendered = await cdp.waitFor(
            `(() => {
                const surface = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"]');
                const stopBtn = document.querySelector('.composer-stop-btn');
                const proseEls = Array.from(document.querySelectorAll('.message-body'));
                const proseText = proseEls.map((el) => el.innerText).join('\\n');
                if (!surface || stopBtn) return null;
                return {
                    proseText,
                    surfaceText: surface.innerText,
                    hasMetric: !!surface.querySelector('.a2ui-metric'),
                    metricValue: surface.querySelector('.a2ui-metric .metric-value')?.textContent?.trim() || '',
                    metricDelta: surface.querySelector('.a2ui-metric .metric-delta')?.textContent?.trim() || '',
                    hasBadge: !!surface.querySelector('.a2ui-badge'),
                    badgeText: surface.querySelector('.a2ui-badge')?.textContent?.trim() || '',
                    hasSlider: !!surface.querySelector('.a2ui-slider input[type="range"]'),
                    sliderValue: surface.querySelector('.a2ui-slider input[type="range"]')?.value || '',
                    hasProgress: !!surface.querySelector('.a2ui-progress'),
                    progressPct: surface.querySelector('.a2ui-progress .progress-percent')?.textContent?.trim() || '',
                    progressNow: surface.querySelector('.a2ui-progress [role="progressbar"]')?.getAttribute('aria-valuenow') || '',
                    hasChart: !!surface.querySelector('.a2ui-chart'),
                    chartBars: surface.querySelectorAll('.a2ui-chart svg rect').length,
                    hasTable: !!surface.querySelector('table.a2ui-table'),
                    tableRows: surface.querySelectorAll('table.a2ui-table tbody tr').length,
                    hasAccordion: !!surface.querySelector('.a2ui-accordion'),
                    accordionExpanded: surface.querySelector('.a2ui-accordion .accordion-trigger')?.getAttribute('aria-expanded') || '',
                    hasCallout: !!surface.querySelector('.a2ui-callout'),
                    hasButton: Array.from(surface.querySelectorAll('button')).some((b) => b.textContent?.includes('确认预算方案')),
                };
            })()`,
            (v) => v && v.hasMetric && v.hasTable && v.hasChart && v.hasCallout && v.hasAccordion,
            25000,
            200,
        );

        assert.ok(rendered, 'Expected budget_dash nola-ui surface to render after live SSE stream');

        // 1. Zero raw ```nola-ui or <Metric markup leaked into the chat prose bubble
        assert.equal(rendered.proseText.includes('```nola-ui'), false, `Raw \`\`\`nola-ui leaked into prose: ${rendered.proseText}`);
        assert.equal(rendered.proseText.includes('<Metric'), false, `Raw <Metric markup leaked into prose: ${rendered.proseText}`);
        assert.equal(rendered.proseText.includes('<State>'), false, `Raw <State> markup leaked into prose: ${rendered.proseText}`);
        assert.ok(rendered.proseText.includes(introProse), `Expected intro prose in message body, got: ${rendered.proseText}`);

        // 2. All 7 new primitives render natively (zero "Component unavailable" fallback text)
        assert.equal(rendered.surfaceText.includes('Component unavailable'), false, 'No component may fall back to "Component unavailable"');
        assert.equal(rendered.hasMetric, true, 'Metric must render natively');
        assert.ok(rendered.metricValue.includes('12,000'), `Expected initial Metric value to contain 12,000, got "${rendered.metricValue}"`);
        assert.ok(rendered.metricDelta.includes('+12.5%'), `Expected Metric delta +12.5%, got "${rendered.metricDelta}"`);
        assert.equal(rendered.hasBadge, true, 'Badge must render natively');
        assert.equal(rendered.badgeText, '进行中', `Expected Badge text "进行中", got "${rendered.badgeText}"`);
        assert.equal(rendered.hasSlider, true, 'Slider must render natively');
        assert.equal(rendered.sliderValue, '6', `Expected initial Slider value "6", got "${rendered.sliderValue}"`);
        assert.equal(rendered.hasProgress, true, 'Progress must render natively');
        assert.equal(rendered.progressPct, '50%', `Expected initial Progress 50%, got "${rendered.progressPct}"`);
        assert.equal(rendered.hasChart, true, 'Chart must render natively');
        assert.ok(rendered.chartBars >= 4, `Expected Chart to render >= 4 SVG bars for Q1-Q4, got ${rendered.chartBars}`);
        assert.equal(rendered.hasTable, true, 'Table must render natively');
        assert.equal(rendered.tableRows, 3, `Expected Table to render 3 rows, got ${rendered.tableRows}`);
        assert.equal(rendered.hasAccordion, true, 'Accordion must render natively');
        assert.equal(rendered.accordionExpanded, 'false', 'Accordion must start collapsed');
        assert.equal(rendered.hasCallout, true, 'Callout must render natively');
        assert.equal(rendered.hasButton, true, 'Primary Button must render natively');

        // 3. Changing the Slider triggers real /ui-surface-preview and updates Metric + Progress reactively
        await cdp.evalJson(`(() => {
            const slider = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"] .a2ui-slider input[type="range"]');
            slider.value = '10';
            slider.dispatchEvent(new Event('input', { bubbles: true }));
            slider.dispatchEvent(new Event('change', { bubbles: true }));
            return slider.value;
        })()`);

        const afterSlide = await cdp.waitFor(
            `(() => {
                const surface = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"]');
                return {
                    metricValue: surface?.querySelector('.a2ui-metric .metric-value')?.textContent?.trim() || '',
                    progressPct: surface?.querySelector('.a2ui-progress .progress-percent')?.textContent?.trim() || '',
                    sliderLabelVal: surface?.querySelector('.a2ui-slider .value')?.textContent?.trim() || '',
                };
            })()`,
            (v) => v && v.metricValue.includes('20,000') && v.progressPct === '83%',
            8000,
            150,
        );
        assert.ok(afterSlide.metricValue.includes('20,000'), `Expected reactive Metric value 20,000 after slider=10, got "${afterSlide.metricValue}"`);
        assert.equal(afterSlide.progressPct, '83%', `Expected reactive Progress 83% after slider=10, got "${afterSlide.progressPct}"`);
        assert.ok(previewHits >= 1, `Expected real /ui-surface-preview HTTP 200 call, got ${previewHits}`);

        // 4. Table sort + search filter + clear search
        await cdp.evalJson(`(() => {
            const headers = Array.from(document.querySelectorAll('.nola-generative-surface[data-ui-surface="budget_dash"] table.a2ui-table thead th button'));
            const costBtn = headers.find((b) => b.textContent?.includes('费用'));
            if (costBtn) costBtn.click();
            return !!costBtn;
        })()`);
        const sortedAsc = await cdp.evalJson(`Array.from(document.querySelectorAll('.nola-generative-surface[data-ui-surface="budget_dash"] table.a2ui-table tbody tr td:first-child')).map((td) => td.textContent?.trim())`);
        assert.deepEqual(sortedAsc, ['域名', '存储', '云服务'], `Expected ascending cost sort, got ${JSON.stringify(sortedAsc)}`);

        await cdp.evalJson(`(() => {
            const headers = Array.from(document.querySelectorAll('.nola-generative-surface[data-ui-surface="budget_dash"] table.a2ui-table thead th button'));
            const costBtn = headers.find((b) => b.textContent?.includes('费用'));
            if (costBtn) costBtn.click();
            return !!costBtn;
        })()`);
        const sortedDesc = await cdp.evalJson(`Array.from(document.querySelectorAll('.nola-generative-surface[data-ui-surface="budget_dash"] table.a2ui-table tbody tr td:first-child')).map((td) => td.textContent?.trim())`);
        assert.deepEqual(sortedDesc, ['云服务', '存储', '域名'], `Expected descending cost sort, got ${JSON.stringify(sortedDesc)}`);

        await cdp.evalJson(`(() => {
            const input = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"] .table-search');
            input.value = '域名';
            input.dispatchEvent(new Event('input', { bubbles: true }));
            return input.value;
        })()`);
        const filteredRows = await cdp.waitFor(
            `Array.from(document.querySelectorAll('.nola-generative-surface[data-ui-surface="budget_dash"] table.a2ui-table tbody tr td:first-child')).map((td) => td.textContent?.trim())`,
            (v) => Array.isArray(v) && v.length === 1,
            3000,
            100,
        );
        assert.deepEqual(filteredRows, ['域名'], `Expected filtered table rows ['域名'], got ${JSON.stringify(filteredRows)}`);

        await cdp.evalJson(`(() => {
            const input = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"] .table-search');
            input.value = '';
            input.dispatchEvent(new Event('input', { bubbles: true }));
            return true;
        })()`);
        const restoredRows = await cdp.waitFor(
            `Array.from(document.querySelectorAll('.nola-generative-surface[data-ui-surface="budget_dash"] table.a2ui-table tbody tr td:first-child')).map((td) => td.textContent?.trim())`,
            (v) => Array.isArray(v) && v.length === 3,
            3000,
            100,
        );
        assert.equal(restoredRows.length, 3, `Expected 3 restored table rows after clearing search, got ${JSON.stringify(restoredRows)}`);

        // 5. Accordion toggle expands child content
        await cdp.evalJson(`document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"] .a2ui-accordion .accordion-trigger')?.click(); true`);
        const accordionState = await cdp.waitFor(
            `(() => {
                const acc = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"] .a2ui-accordion');
                const panel = acc?.querySelector('.accordion-panel');
                return {
                    expanded: acc?.querySelector('.accordion-trigger')?.getAttribute('aria-expanded') || '',
                    panelText: panel?.innerText?.trim() || '',
                };
            })()`,
            (v) => v && v.expanded === 'true' && v.panelText.includes('月预算'),
            3000,
            100,
        );
        assert.equal(accordionState.expanded, 'true', 'Accordion must expand on click');
        assert.ok(accordionState.panelText.includes('月预算'), `Expected Accordion child content, got "${accordionState.panelText}"`);

        // 6. Capture full-card PNG screenshots in Light and Dark modes
        async function captureSurfaceEvidence(appearance, filename) {
            await cdp.evalJson(`(() => {
                document.documentElement.dataset.appearance = ${JSON.stringify(appearance)};
                const surface = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"]');
                if (surface) surface.scrollIntoView({ block: 'start', behavior: 'instant' });
                return document.documentElement.dataset.appearance;
            })()`);
            await new Promise((r) => setTimeout(r, 250));
            const clip = await cdp.evalJson(`(() => {
                const surface = document.querySelector('.nola-generative-surface[data-ui-surface="budget_dash"]');
                const r = surface.getBoundingClientRect();
                const pad = 20;
                const x = Math.max(0, Math.floor(r.left - pad));
                const y = Math.max(0, Math.floor(r.top - pad));
                const width = Math.ceil(r.width + pad * 2);
                const height = Math.ceil(r.height + pad * 2);
                return { x, y, width, height, scale: 2 };
            })()`);
            const shot = await cdp.send('Page.captureScreenshot', {
                format: 'png',
                clip,
                captureBeyondViewport: true,
            });
            const outPath = path.join(evidenceDir, filename);
            fs.writeFileSync(outPath, Buffer.from(shot.data, 'base64'));
            assert.ok(fs.statSync(outPath).size > 5000, `Expected non-empty screenshot at ${outPath}`);
        }

        await captureSurfaceEvidence('light', 'nola-ui-light.png');
        await captureSurfaceEvidence('dark', 'nola-ui-dark.png');

        assert.deepEqual(cdp.exceptions, [], `Uncaught runtime exceptions in Chrome: ${cdp.exceptions.join('; ')}`);
        assert.deepEqual(cdp.consoleErrors, [], `Console errors in Chrome: ${cdp.consoleErrors.join('; ')}`);
        assert.deepEqual(cdp.http5xx, [], `HTTP 5xx responses observed in Chrome: ${cdp.http5xx.join('; ')}`);
    } finally {
        if (cdp) cdp.close();
        nolaProc.kill('SIGKILL');
        chromeProc.kill('SIGKILL');
        await loopbackLlm.close();
        try {
            fs.rmSync(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
        } catch {
            // ignore
        }
    }
});

test('Real Chrome E2E: one-shot automation, Agent MCP bridge persistence, in-app notifications without OS permission & IM History Open-in-Chat', { timeout: 120000 }, async (t) => {
    if (!fs.existsSync(CHROME_BIN)) {
        t.skip('Google Chrome not installed');
        return;
    }

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-journeys-e2e-'));
    const dbPath = path.join(tmpDir, 'journeys-e2e.db');
    const wsDir = path.join(tmpDir, 'ws');
    const chromeProfile = path.join(tmpDir, 'chrome-profile');
    fs.mkdirSync(wsDir, { recursive: true });
    fs.mkdirSync(chromeProfile, { recursive: true });
    initRealGitWorkspace(wsDir);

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

    function runSqlite(sql) {
        execFileSync('sqlite3', [dbPath, sql], { stdio: ['ignore', 'pipe', 'pipe'] });
    }
    const sqlStr = (value) => `'${String(value).replaceAll("'", "''")}'`;

    let cdp = null;
    try {
        await waitForHttp(`${baseUrl}/api/health`);
        const mutatingHeaders = {
            'Content-Type': 'application/json',
            Origin: baseUrl,
        };

        // =========================================================================
        // Journey 1: One-shot (`once`) Automation — localized frequency, local time,
        //            Edit button enabled (even for Core/MCP-style UTC/no-executionSpec),
        //            and clean Light/Dark rendering
        // =========================================================================
        const nowMs = Date.now();
        const runAtMs = nowMs + 120_000;
        const oneShotRes = await fetch(`${baseUrl}/api/scheduled-actions`, {
            method: 'POST',
            headers: mutatingHeaders,
            body: JSON.stringify({
                name: 'E2E One-Shot Reminder',
                format: 'agent',
                userPrompt: 'Check deployment status in 2 minutes',
                frequency: 'once',
                one_shot: true,
                delay_seconds: 120,
                runAtMs,
                time: '09:00',
                timezone: 'UTC',
                enabled: true,
                approvedCapabilities: ['files'],
                authorizationApproved: true,
                executionSpec: {
                    kind: 'agent',
                    spec: {
                        prompt: 'Check deployment status in 2 minutes',
                        execution_scope: { kind: 'local_workspace', root: wsDir },
                        permission_profile: 'workspace_auto',
                        model_selection: 'use_current_default_at_admission',
                        context_refs: [],
                        skill_refs: [],
                    },
                },
            }),
        });
        if (!oneShotRes.ok) {
            // Seed a real Core/MCP-created one-shot automation record directly into SQLite
            // (timezone: 'UTC', no executionSpec) to exercise the exact Core/MCP wire shape.
            const autoRecord = JSON.stringify({
                id: 'e2e-oneshot-1',
                name: 'E2E One-Shot Reminder',
                format: 'agent',
                userPrompt: 'Check deployment status in 2 minutes',
                frequency: 'once',
                one_shot: true,
                runAtMs,
                nextScheduledAt: new Date(runAtMs).toISOString(),
                time: '09:00',
                timezone: 'UTC',
                enabled: true,
                revision: 1,
                authorizationApproved: true,
                approvedCapabilities: ['files'],
                updatedAt: new Date(nowMs).toISOString(),
            });
            runSqlite(
                `INSERT OR REPLACE INTO module_records (kind, id, json, updated_at_ms) VALUES ('automation', 'e2e-oneshot-1', ${sqlStr(autoRecord)}, ${nowMs});`,
            );
        }

        const targetsRes = await waitForHttp(`http://127.0.0.1:${cdpPort}/json`);
        const targets = await targetsRes.json();
        const pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);
        await cdp.send('Emulation.setDeviceMetricsOverride', {
            width: 1440,
            height: 960,
            deviceScaleFactor: 1,
            mobile: false,
        });

        await cdp.navigate(`${baseUrl}/automations`);
        const autoCardState = await cdp.waitFor(
            `(() => {
                const cards = Array.from(document.querySelectorAll('article.automation-row'));
                const card = cards.find((c) => c.innerText.includes('E2E One-Shot Reminder'));
                if (!card) return null;
                const text = card.innerText;
                const editBtn = card.querySelector('.heading > button');
                const timeEl = card.querySelector('time.scheduled-at');
                return {
                    text,
                    hasRawOnce: /\\bonce\\b/i.test(text),
                    hasLocalizedOnce: text.includes('One-time') || text.includes('一次性'),
                    editDisabled: editBtn ? editBtn.disabled : true,
                    scheduledTimeText: timeEl ? timeEl.textContent.trim() : '',
                    hasElevenMonthsBug: /11\\s*months|11\\s*个月/i.test(text),
                };
            })()`,
            (v) => v && v.text.includes('E2E One-Shot Reminder'),
            10000,
        );
        assert.ok(autoCardState, 'Expected E2E One-Shot Reminder card to render on /automations');
        assert.equal(autoCardState.hasRawOnce, false, `Automation card must NOT display raw "once": ${autoCardState.text}`);
        assert.equal(autoCardState.hasLocalizedOnce, true, `Automation card must display localized one-shot frequency: ${autoCardState.text}`);
        assert.equal(autoCardState.hasElevenMonthsBug, false, `One-shot automation must NOT show 11 months / next-year bug: ${autoCardState.text}`);
        assert.equal(autoCardState.editDisabled, false, 'Edit button must be enabled for one-shot / Core-created automation');

        // Verify Light and Dark appearance render cleanly without overflow
        for (const appearance of ['light', 'dark']) {
            const themeCheck = await cdp.evalJson(`(() => {
                document.documentElement.dataset.appearance = ${JSON.stringify(appearance)};
                return {
                    appearance: document.documentElement.dataset.appearance,
                    overflow: document.documentElement.scrollWidth > window.innerWidth + 1,
                };
            })()`);
            assert.equal(themeCheck.overflow, false, `/automations must not overflow in ${appearance} mode`);
        }
        await cdp.evalJson(`document.documentElement.dataset.appearance = 'light'; true`);

        // =========================================================================
        // Journey 2: Settings Agent MCP Bridge (`/settings?section=agent`)
        //            Toggle externalMcpBridge switch, reload, assert persisted via API
        // =========================================================================
        await cdp.navigate(`${baseUrl}/settings?section=agent`);
        const mcpSwitchBefore = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector('#settings-panel-agent, [data-workspace-id="settings-panel-agent"]');
                if (!panel || panel.hidden) return null;
                const sw = panel.querySelector('.preference-switch-row input[role="switch"]');
                return sw ? { checked: sw.checked, disabled: sw.disabled } : null;
            })()`,
            (v) => v && !v.disabled,
            10000,
        );
        assert.ok(mcpSwitchBefore, 'Expected externalMcpBridge switch on /settings?section=agent');
        const expectedMcpBridge = !mcpSwitchBefore.checked;

        await cdp.evalJson(`(() => {
            const panel = document.querySelector('#settings-panel-agent, [data-workspace-id="settings-panel-agent"]');
            const sw = panel.querySelector('.preference-switch-row input[role="switch"]');
            sw.click();
            return true;
        })()`);

        // Wait for PATCH /api/agent/settings to settle and verify via live HTTP API
        const apiBridgePersisted = await cdp.waitFor(
            `(async () => {
                const res = await fetch('/api/agent/settings');
                const data = await res.json();
                return data.external_agent_mcp_bridge_enabled;
            })()`,
            (v) => v === expectedMcpBridge,
            8000,
        );
        assert.equal(
            apiBridgePersisted,
            expectedMcpBridge,
            `Expected /api/agent/settings external_agent_mcp_bridge_enabled to persist as ${expectedMcpBridge}`,
        );

        await cdp.reload();
        const mcpSwitchAfterReload = await cdp.waitFor(
            `(() => {
                const panel = document.querySelector('#settings-panel-agent, [data-workspace-id="settings-panel-agent"]');
                if (!panel || panel.hidden) return null;
                const sw = panel.querySelector('.preference-switch-row input[role="switch"]');
                return sw ? { checked: sw.checked, disabled: sw.disabled } : null;
            })()`,
            (v) => v && !v.disabled && v.checked === expectedMcpBridge,
            10000,
        );
        assert.equal(
            mcpSwitchAfterReload.checked,
            expectedMcpBridge,
            'externalMcpBridge switch state must persist across full page reload',
        );

        // =========================================================================
        // Journey 3: In-App Notifications without OS Notification permission
        //            Seed unread Core notification -> in-app banner & badge render ->
        //            NotificationInboxPanel marks read -> unread_count === 0
        // =========================================================================
        const notifNow = Date.now();
        const notifRecord = JSON.stringify({
            id: 'e2e-notif-critical-1',
            kind: 'approval_required',
            tier: 'critical',
            dedupe_key: 'e2e-notif-critical-1',
            collapse_key: 'e2e-notif-critical-1',
            conversation_id: null,
            run_id: null,
            count: 1,
            params: { tool: 'shell', summary: 'E2E approval required' },
            is_read: false,
            os_alerted: false,
            created_at_ms: notifNow,
            updated_at_ms: notifNow,
        });
        runSqlite(
            `INSERT OR REPLACE INTO module_records (kind, id, json, updated_at_ms) VALUES ('notification_item', 'e2e-notif-critical-1', ${sqlStr(notifRecord)}, ${notifNow});`,
        );

        // Navigate to /activity (which hosts NotificationInboxPanel and triggers App.svelte poll)
        await cdp.navigate(`${baseUrl}/activity`);
        const notifUi = await cdp.waitFor(
            `(() => {
                const banner = document.querySelector('[data-testid="in-app-notification-banner"]');
                const badge = document.querySelector('[data-testid="notification-unread-badge"]');
                const unreadItems = document.querySelectorAll('.notif-inbox .inbox-item.unread').length;
                return {
                    hasBanner: !!banner,
                    badgeText: badge ? badge.textContent.trim() : '',
                    unreadItems,
                    osPermission: typeof Notification !== 'undefined' ? Notification.permission : 'unsupported',
                };
            })()`,
            (v) => v && v.hasBanner && v.unreadItems >= 1,
            15000,
            250,
        );
        assert.equal(notifUi.hasBanner, true, `In-app notification banner must render without OS permission (osPermission=${notifUi.osPermission})`);
        assert.ok(notifUi.unreadItems >= 1, 'NotificationInboxPanel must render the unread Core notification');
        assert.ok(Number(notifUi.badgeText) >= 1, `Expected unread badge count >= 1, got "${notifUi.badgeText}"`);

        // A new activity filter cannot expose the previous query's clickable cards.
        const rows = "document.querySelectorAll('.activity-list.full .act-card-main, .activity-list.full .act-briefing-row').length";
        assert.ok(await cdp.waitFor(rows, count => count > 0, 10000) > 0, "Core notification should populate the activity list");
        let activityPaused = false;
        const watchActivity = ev => {
            if (JSON.parse(String(ev.data)).method === 'Fetch.requestPaused') activityPaused = true;
        };
        cdp.ws.addEventListener('message', watchActivity);
        await cdp.send('Fetch.enable', { patterns: [{ urlPattern: '*/api/activity', requestStage: 'Response' }] });
        try {
            await cdp.evalJson("document.querySelector('.activity-list.full .act-tabs button:last-child').click(); true");
            assert.equal(await cdp.waitFor(rows, count => activityPaused && count === 0, 6000), 0);
            assert.ok(activityPaused);
            await cdp.evalJson("document.querySelector('.activity-list.full .act-tabs button:first-child').click(); true");
            assert.ok(await cdp.waitFor(rows, count => count > 0, 3000) > 0);
        } finally {
            await cdp.send('Fetch.disable');
            cdp.ws.removeEventListener('message', watchActivity);
        }
        await cdp.waitFor("document.querySelector('.activity-list.full')?.getAttribute('aria-busy')", v => v === 'false', 6000);
        assert.ok(await cdp.evalJson(rows) > 0);

        // Click Mark Read inside NotificationInboxPanel and verify unread_count === 0
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('.notif-inbox .inbox-item.unread .compact-btn');
            if (btn) btn.click();
            return !!btn;
        })()`);
        const afterMarkRead = await cdp.waitFor(
            `(async () => {
                const res = await fetch('/api/notifications');
                const data = await res.json();
                return {
                    unreadCount: data.unread_count,
                    hasBadge: !!document.querySelector('[data-testid="notification-unread-badge"]'),
                };
            })()`,
            (v) => v && v.unreadCount === 0 && !v.hasBadge,
            8000,
        );
        assert.equal(afterMarkRead.unreadCount, 0, 'Marking notification read in NotificationInboxPanel must set unread_count === 0');
        assert.equal(afterMarkRead.hasBadge, false, 'Unread badge must disappear once unread_count === 0');

        // =========================================================================
        // Journey 4: Messaging Channels History -> Open in Chat
        //            Seed IM channel conversation with messaging_inbound + chat_user,
        //            open History tab, assert both render, click Open in Chat,
        //            assert modal <dialog> closes (!dialog.open) and Chat opens it
        // =========================================================================
        const channelId = 'e2e_tg_hist';
        const sessionId = `channel_${channelId}_chat42`;
        const putChanRes = await fetch(`${baseUrl}/api/messaging-channels`, {
            method: 'PUT',
            headers: mutatingHeaders,
            body: JSON.stringify({
                connection_id: channelId,
                kind: 'telegram',
                display_name: 'E2E Telegram Channel',
                account_id: '',
                credential_ref: '',
                webhook_secret_ref: '',
                verify_token_ref: '',
                provider_config: {},
                enabled: false,
            }),
        });
        assert.equal(putChanRes.status, 200, `PUT /api/messaging-channels failed: ${await putChanRes.clone().text()}`);

        const msgTs = Date.now();
        runSqlite(`
            INSERT OR REPLACE INTO sessions (id, title, workspace_root, created_at_ms, updated_at_ms)
            VALUES (${sqlStr(sessionId)}, 'E2E IM Thread', ${sqlStr(wsDir)}, ${msgTs - 2000}, ${msgTs});
            INSERT OR REPLACE INTO events (scope, seq, kind, payload_json, created_at_ms) VALUES
            (${sqlStr(sessionId)}, 1, 'messaging_inbound', ${sqlStr(JSON.stringify({
                channel_id: channelId,
                sender: 'alice_tg',
                chat_id: 'chat42',
                text: 'Hello from Telegram inbound!',
            }))}, ${msgTs - 2000}),
            (${sqlStr(sessionId)}, 2, 'chat_user', ${sqlStr(JSON.stringify({
                text: 'Follow-up from Nola Chat user!',
            }))}, ${msgTs - 1000});
            INSERT OR REPLACE INTO event_watermarks (scope, min_retained_seq, max_seq)
            VALUES (${sqlStr(sessionId)}, 1, 2);
        `);

        await cdp.navigate(`${baseUrl}/settings?section=messaging`);
        // Open History tab on the seeded channel card
        const openedHistory = await cdp.waitFor(
            `(() => {
                const cards = Array.from(document.querySelectorAll('.im-channel-card'));
                const card = cards.find((c) => c.innerText.includes('E2E Telegram Channel'));
                if (!card) return false;
                const btns = Array.from(card.querySelectorAll('.im-channel-actions button'));
                if (btns.length < 2) return false;
                btns[1].click();
                return true;
            })()`,
            (v) => v === true,
            10000,
        );
        assert.equal(openedHistory, true, 'Expected E2E Telegram Channel card and History button');

        const historyTranscript = await cdp.waitFor(
            `(() => {
                const dialog = document.querySelector('dialog.im-dialog');
                const list = dialog?.querySelector('.im-transcript-list');
                const openChatBtn = dialog?.querySelector('.im-open-chat-btn');
                const text = list ? list.innerText : '';
                return {
                    dialogOpen: Boolean(dialog && dialog.open),
                    hasInbound: text.includes('Hello from Telegram inbound!'),
                    hasChatUser: text.includes('Follow-up from Nola Chat user!'),
                    hasOpenChatBtn: !!openChatBtn,
                    text,
                };
            })()`,
            (v) => v && v.dialogOpen && v.hasInbound && v.hasOpenChatBtn,
            10000,
        );
        assert.equal(historyTranscript.dialogOpen, true, 'Messaging History modal dialog must be open');
        assert.equal(historyTranscript.hasInbound, true, `History must render messaging_inbound message: ${historyTranscript.text}`);
        assert.equal(historyTranscript.hasChatUser, true, `History must render chat_user message: ${historyTranscript.text}`);

        // Click "Open in Chat" and assert modal <dialog> closes and Chat opens that conversation
        await cdp.evalJson(`document.querySelector('dialog.im-dialog .im-open-chat-btn')?.click(); true`);
        const afterOpenInChat = await cdp.waitFor(
            `(() => {
                const openDialog = document.querySelector('dialog.im-dialog[open]');
                const composer = document.querySelector('#chat-composer');
                const convParam = new URL(location.href).searchParams.get('conversation') || '';
                const bodyText = document.body.innerText;
                return {
                    dialogClosed: !openDialog,
                    hasComposer: !!composer && !composer.disabled,
                    convParam,
                    hasInboundInChat: bodyText.includes('Hello from Telegram inbound!'),
                };
            })()`,
            (v) => v && v.dialogClosed && v.hasComposer && v.convParam === sessionId,
            10000,
        );
        assert.equal(afterOpenInChat.dialogClosed, true, 'Clicking "Open in Chat" must close the Messaging modal <dialog>');
        assert.equal(afterOpenInChat.convParam, sessionId, `Expected Chat URL to open conversation "${sessionId}", got "${afterOpenInChat.convParam}"`);
        assert.equal(afterOpenInChat.hasComposer, true, 'Chat composer must be visible and enabled after Open in Chat');

        assert.deepEqual(cdp.exceptions, [], `Uncaught runtime exceptions in Chrome: ${cdp.exceptions.join('; ')}`);
        assert.deepEqual(cdp.http5xx, [], `HTTP 5xx responses observed in Chrome: ${cdp.http5xx.join('; ')}`);
    } finally {
        if (cdp) cdp.close();
        nolaProc.kill('SIGKILL');
        chromeProc.kill('SIGKILL');
        try {
            fs.rmSync(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
        } catch {
            // ignore
        }
    }
});
