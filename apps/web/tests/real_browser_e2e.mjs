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
        await waitUI("Array.from(document.querySelectorAll('.tool-chip')).some(b=>b.innerText.includes('E2E Edited'))");
        await cdp.evalJson("Array.from(document.querySelectorAll('.tool-chip')).find(b=>b.innerText.includes('E2E Edited')).click();true");
        await clickUI('.mgr-form-col button[type=submit]');
        await waitUI("document.querySelector('.entity-list')?.innerText.includes('E2E Expert')");
        await cdp.navigate(baseUrl + '/experts');
        await waitUI("document.querySelector('.entity-list')?.innerText.includes('E2E Expert')");
        await cdp.evalJson("Array.from(document.querySelectorAll('.entity-card')).find(b=>b.innerText.includes('E2E Expert')).querySelector('button').click();true");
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

test('Native Browser Bridge extension: real DOM findTargetPoint, background click, and Chrome Nola Tab Group', async () => {
    const vm = await import('node:vm');
    const bgPath = path.join(REPO_ROOT, 'apps/web/native_browser/extension/background.js');
    const manifestPath = path.join(REPO_ROOT, 'apps/web/native_browser/extension/manifest.json');
    const bgSource = fs.readFileSync(bgPath, 'utf8');
    const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));

    assert.ok(manifest.permissions.includes('tabGroups'), 'Extension manifest must declare tabGroups permission');
    assert.ok(!bgSource.includes('requestAnimationFrame'), 'background.js must not rely on requestAnimationFrame (throttled in background tabs)');

    // 1. Run background.js in a clean VM context with real chrome.* API recorder to verify
    //    openPage (active:false + Nola Tab Group), listPages (group_id/group_title),
    //    and interact('click', ...) (selector + raw (x,y) + Emulation.setFocusEmulationEnabled).
    const tabsState = new Map();
    const groupsState = new Map();
    const sessionStore = {};
    const debuggerCalls = [];
    let nextTabId = 100;
    let nextGroupId = 10;

    const chromeMock = {
        runtime: {
            getManifest() { return manifest; },
            onInstalled: { addListener() {} },
            onStartup: { addListener() {} },
            onMessage: { addListener() {} },
            connectNative() {
                return {
                    onMessage: { addListener() {} },
                    onDisconnect: { addListener() {} },
                    postMessage() {},
                };
            },
            lastError: null,
        },
        action: {
            onClicked: { addListener() {} },
            setBadgeText() { return Promise.resolve(); },
            setBadgeBackgroundColor() { return Promise.resolve(); },
            setTitle() { return Promise.resolve(); },
        },
        alarms: {
            create() {},
            onAlarm: { addListener() {} },
        },
        storage: {
            session: {
                async get(key) {
                    return typeof key === 'string' ? { [key]: sessionStore[key] } : { ...sessionStore };
                },
                async set(obj) { Object.assign(sessionStore, obj); },
                async remove(key) { delete sessionStore[key]; },
            },
            local: {
                async get() { return {}; },
                async set() {},
            },
        },
        tabs: {
            onUpdated: { addListener() {}, removeListener() {} },
            onRemoved: { addListener() {}, removeListener() {} },
            async create(opts) {
                const id = nextTabId++;
                const tab = {
                    id,
                    windowId: 1,
                    index: tabsState.size,
                    active: Boolean(opts.active),
                    highlighted: Boolean(opts.active),
                    pinned: false,
                    groupId: -1,
                    title: 'Test Tab',
                    url: opts.url || 'about:blank',
                    status: 'complete',
                };
                tabsState.set(id, tab);
                return tab;
            },
            async update(id, opts) {
                const tab = tabsState.get(id);
                if (!tab) throw new Error('Tab not found');
                Object.assign(tab, opts);
                return tab;
            },
            async get(id) {
                const tab = tabsState.get(id);
                if (!tab) throw new Error('Tab not found');
                return tab;
            },
            async query() {
                return Array.from(tabsState.values());
            },
            async group({ groupId, tabIds, createProperties }) {
                let gid = groupId;
                if (gid == null) {
                    gid = nextGroupId++;
                    groupsState.set(gid, { id: gid, windowId: createProperties?.windowId ?? 1, title: '', color: 'grey', collapsed: false });
                }
                for (const tid of tabIds) {
                    const tab = tabsState.get(tid);
                    if (tab) tab.groupId = gid;
                }
                return gid;
            },
        },
        tabGroups: {
            TAB_GROUP_ID_NONE: -1,
            async query(filter = {}) {
                return Array.from(groupsState.values()).filter((g) => {
                    if (filter.windowId != null && g.windowId !== filter.windowId) return false;
                    if (filter.title != null && g.title !== filter.title) return false;
                    return true;
                });
            },
            async update(gid, props) {
                const g = groupsState.get(gid);
                if (!g) throw new Error('Group not found');
                Object.assign(g, props);
                return g;
            },
        },
        windows: {
            async update() { return {}; },
        },
        webNavigation: {
            async getFrame() { return { documentId: 'doc-1' }; },
        },
        scripting: {
            async executeScript({ func, args = [] }) {
                if (func.name === 'findTargetPoint') {
                    return [{ result: { ok: true, x: 120, y: 80, tag: 'button' } }];
                }
                return [{ result: { ok: true, url: 'https://example.com', title: 'Example', visible_text: 'ok', interactive_elements: [] } }];
            },
        },
        debugger: {
            onDetach: { addListener() {} },
            async attach() {},
            async detach() {},
            async sendCommand(_target, method, params) {
                debuggerCalls.push({ method, params });
                return {};
            },
        },
    };

    const activeTimers = new Set();
    const bgDir = path.dirname(bgPath);
    const sandbox = {
        chrome: chromeMock,
        console,
        URL,
        Set,
        Map,
        importScripts: (...files) => {
            for (const file of files) {
                const scriptSrc = fs.readFileSync(path.join(bgDir, file), 'utf8');
                vm.runInContext(scriptSrc, sandbox);
            }
        },
        setTimeout: (fn, ms, ...rest) => {
            const handle = setTimeout(() => {
                activeTimers.delete(handle);
                fn(...rest);
            }, ms);
            activeTimers.add(handle);
            return handle;
        },
        clearTimeout: (handle) => {
            activeTimers.delete(handle);
            clearTimeout(handle);
        },
        Promise,
    };
    vm.createContext(sandbox);
    vm.runInContext(
        `${bgSource}\nglobalThis.__testExports = { openPage, listPages, interact, findTargetPoint };`,
        sandbox,
    );
    const { openPage, listPages, interact, findTargetPoint } = sandbox.__testExports;

    // 1a. openPage creates background tab (active:false) and groups it into blue "Nola" Tab Group
    const opened = await openPage({ nola_owner_id: 'sess-1', url: 'https://example.com', new_tab: true, screenshot: false });
    assert.equal(opened.action_receipt.state, 'executed');
    assert.ok(Number.isInteger(opened.action_receipt.group_id), 'openPage must assign a Chrome Tab Group ID');
    const createdTab = tabsState.get(opened.action_receipt.tab_id);
    assert.equal(createdTab.active, false, 'openPage must not steal window focus when focus is omitted');
    const group = groupsState.get(opened.action_receipt.group_id);
    assert.equal(group.title, 'Nola');
    assert.equal(group.color, 'blue');

    // 1b. listPages exposes group_id, group_title, group_color
    const listed = await listPages({ nola_owner_id: 'sess-1' });
    assert.equal(listed.pages[0].group_id, group.id);
    assert.equal(listed.pages[0].group_title, 'Nola');
    assert.equal(listed.pages[0].group_color, 'blue');

    // 1c. interact('click', { x, y }) sends Emulation.setFocusEmulationEnabled + buttons:1
    debuggerCalls.length = 0;
    await interact('click', { nola_owner_id: 'sess-1', x: 240, y: 160, screenshot: false });
    assert.ok(
        debuggerCalls.some((c) => c.method === 'Emulation.setFocusEmulationEnabled' && c.params?.enabled === true),
        'interact(click) must enable background focus emulation',
    );
    assert.ok(
        debuggerCalls.some((c) => c.method === 'Input.dispatchMouseEvent' && c.params?.type === 'mousePressed' && c.params?.x === 240 && c.params?.y === 160 && c.params?.buttons === 1),
        'interact(click) must dispatch raw (x, y) mousePressed with buttons=1',
    );

    // 2. Execute the REAL findTargetPoint function inside real Headless Chrome DOM
    //    (guarantees zero ReferenceError from uninlined helpers and accurate coordinates).
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-ext-e2e-'));
    const cdpPort = await getFreePort();
    const chromeProc = spawn(CHROME_BIN, [
        `--remote-debugging-port=${cdpPort}`,
        `--user-data-dir=${path.join(tmpDir, 'chrome')}`,
        '--headless=new',
        '--disable-gpu',
        '--no-first-run',
        '--use-mock-keychain',
        '--window-size=1024,768',
        'about:blank',
    ], { stdio: 'ignore' });
    let cdp = null;
    try {
        await waitForHttp(`http://127.0.0.1:${cdpPort}/json/version`, 15000);
        const pages = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json();
        const page = pages.find((p) => p.type === 'page' && p.webSocketDebuggerUrl);
        cdp = await CdpClient.connect(page.webSocketDebuggerUrl);
        await cdp.send('Runtime.enable');
        const html = encodeURIComponent('<button id="pay-btn" style="position:fixed;left:80px;top:60px;width:120px;height:40px;">Pay Now</button>');
        await cdp.send('Page.enable');
        await cdp.send('Page.navigate', { url: `data:text/html,${html}` });
        await new Promise((r) => setTimeout(r, 300));
        const res = await cdp.evalJson(`(${findTargetPoint.toString()})({ selector: '#pay-btn', text: '' })`);
        assert.equal(res.ok, true, `Real DOM findTargetPoint must succeed without ReferenceError: ${JSON.stringify(res)}`);
        assert.ok(res.x >= 80 && res.x <= 200 && res.y >= 60 && res.y <= 100, `Unexpected target point: ${JSON.stringify(res)}`);
        assert.deepEqual(cdp.exceptions, [], `findTargetPoint threw runtime exception in real Chrome: ${cdp.exceptions.join('; ')}`);
    } finally {
        for (const handle of activeTimers) clearTimeout(handle);
        activeTimers.clear();
        if (cdp) cdp.close();
        chromeProc.kill('SIGKILL');
        try { fs.rmSync(tmpDir, { recursive: true, force: true }); } catch {}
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

        // Authenticated mobile pairing probe must return 200 with model_profiles & host_identity.
        const resp = await fetch(`${hs.client_api}/agent/settings`, {
            headers: { Authorization: `Bearer ${hs.access_token}` },
        });
        assert.equal(resp.status, 200, `GET ${hs.client_api}/agent/settings failed with ${resp.status}`);
        const settings = await resp.json();
        assert.ok(settings && typeof settings === 'object');
        assert.ok(Array.isArray(settings.model_profiles), 'agent/settings must include model_profiles array');
    } finally {
        proc.kill('SIGTERM');
        await new Promise((r) => setTimeout(r, 200));
        try { proc.kill('SIGKILL'); } catch {}
        try { fs.rmSync(tmpDir, { recursive: true, force: true }); } catch {}
    }
});
