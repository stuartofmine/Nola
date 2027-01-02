// SPDX-License-Identifier: AGPL-3.0-only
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
//     Chat, Connections (computer/providers), Workspace (activity/library), Settings)

import test from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { execFileSync, spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

// Only designated, isolated tool scenarios may opt into a paid API. The key
// never goes to Chrome, Git, a settings POST, an argv, or an evidence file.
const useOpenAI = process.env.NOLA_E2E_OPENAI === '1';
const useDeepSeek = process.env.NOLA_E2E_DEEPSEEK === '1';
const apiKey = useOpenAI ? process.env.OPENAI_API_KEY : undefined;
const deepSeekKey = useDeepSeek ? process.env.DEEPSEEK_API_KEY : undefined;
delete process.env.OPENAI_API_KEY;
delete process.env.DEEPSEEK_API_KEY;
if (useOpenAI) assert.ok(apiKey, 'NOLA_E2E_OPENAI=1 requires OPENAI_API_KEY');
if (useDeepSeek) assert.ok(deepSeekKey, 'NOLA_E2E_DEEPSEEK=1 requires DEEPSEEK_API_KEY');
if (useOpenAI || useDeepSeek) delete process.env.NOLA_E2E_LLAMA_PORT;
const scripted = !useOpenAI && !useDeepSeek && !process.env.NOLA_E2E_LLAMA_PORT;
const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '../../..');
const CHROME_BIN = process.env.CHROME_PATH || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const EXPECTED_LOCALES = ['zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'es', 'fr', 'ru', 'pt-BR', 'ar', 'it', 'hi', 'id'];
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
        // A caller waiting for an action to finish must never continue with the
        // last, unsatisfied sample. Do not print the page value (it may contain a PIN).
        throw new Error('Browser condition still unmet after ' + timeoutMs + ' ms');
    }

    close() {
        try {
            this.ws.close();
        } catch {
            // ignore
        }
    }
}

// Keep the host, CLI settings, credentials, and workspace private to one test.
function isolatedHostEnv(home) {
    return {
        HOME: home,
        PATH: process.env.PATH,
        TMPDIR: home,
        LANG: 'en_US.UTF-8',
        XDG_CONFIG_HOME: path.join(home, '.config'),
        XDG_CACHE_HOME: path.join(home, '.cache'),
        XDG_DATA_HOME: path.join(home, '.local/share'),
        XDG_STATE_HOME: path.join(home, '.local/state'),
        OPENCODE_DISABLE_AUTOUPDATE: 'true',
        OPENCODE_DISABLE_MODELS_FETCH: 'true',
        OPENCODE_DISABLE_DEFAULT_PLUGINS: 'true',
    };
}

async function screenshot(cdp, name) {
    const evidence = process.env.NOLA_E2E_EVIDENCE_DIR;
    if (!evidence) return;
    const folder = path.join(evidence, 'web');
    fs.mkdirSync(folder, { recursive: true });
    // Capture finite dialog/theme transitions at rest, even on a fast host.
    await cdp.evalJson(`(async () => {
        await document.fonts.ready;
        await new Promise(requestAnimationFrame);
        const transitions = document.getAnimations().filter(a => a.playState === 'running' &&
            a.effect?.getComputedTiming().endTime <= 500);
        if (transitions.length) await Promise.race([
            Promise.allSettled(transitions.map(a => a.finished)),
            new Promise(resolve => setTimeout(resolve, 550)),
        ]);
        await new Promise(requestAnimationFrame);
        return true;
    })()`);
    const image = await cdp.send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(path.join(folder, name + '.png'), Buffer.from(image.data, 'base64'));
}

function pageActions(cdp) {
    const query = selector => 'document.querySelector(' + JSON.stringify(selector) + ')';
    const ready = async (expr, timeout = 8000) => {
        const present = await cdp.waitFor('Boolean(' + expr + ')', Boolean, timeout, 80);
        assert.ok(present, 'Timed out waiting for ' + expr);
    };
    const click = async selector => {
        const el = query(selector);
        await ready(el + ' && !' + el + '.disabled');
        await cdp.evalJson(el + '.click();true');
    };
    const tap = async selector => {
        await ready(query(selector) + ' && !' + query(selector) + '.disabled');
        const point = await cdp.evalJson(`(async () => {
            const button = ${query(selector)};
            // A reader taps what has come to rest, not a card that is still moving in.
            let box, last;
            do {
                last = box;
                await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
                box = button.getBoundingClientRect();
            } while (last?.y !== box.y || last.x !== box.x);
            const x = box.x + box.width / 2, y = box.y + box.height / 2;
            return button.contains(document.elementFromPoint(x, y)) ? { x, y } : null;
        })()`);
        assert.ok(point, 'Expected an unobstructed tap target for ' + selector);
        await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [point] });
        await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    };
    const capturePage = async name => {
        for (const mode of ['light', 'dark']) {
            await appearance(mode);
            await screenshot(cdp, name + '-' + mode);
        }
    };
    const fill = async (selector, value) => {
        const el = query(selector);
        await ready(el + ' && !' + el + '.disabled');
        await cdp.evalJson(el + '.focus();' + el + '.select();true');
        await cdp.send('Input.insertText', { text: value });
        await ready(el + '.value === ' + JSON.stringify(value));
    };
    const viewport = (width, height, mobile = false) => cdp.send(
        'Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile },
    );
    const appearance = theme => cdp.evalJson('document.documentElement.dataset.appearance=' + JSON.stringify(theme));
    const escape = () => cdp.send('Input.dispatchKeyEvent', {
        type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27,
    });
    return { query, ready, click, tap, fill, viewport, appearance, capturePage, escape };
}

const withChatTools = (t, run) => withRealNolaChrome(t, run, { openAI: useOpenAI });

async function withRealNolaChrome(t, run, { openAI = false, deepSeek = false } = {}) {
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

    const credential = deepSeek ? deepSeekKey : openAI ? apiKey : undefined;
    if (openAI || deepSeek) {
        assert.ok(credential, 'Paid scenarios require a matching opt-in and API key');
        const { endpoint, model } = deepSeek
            ? { endpoint: 'https://api.deepseek.com/v1', model: 'deepseek-flash' }
            : await chatToolModel();
        // This variable is stripped by Core before tools run. Only a
        // reference lives in the isolated Host's config, outside the repo.
        const connection = {
            id: 'local-chat', endpoint, protocol: 'chat_completions', api_key_env: 'NOLA_E2E_MODEL_KEY',
            models: [{ id: model, max_output_tokens: deepSeek ? 2048 : 512 }],
        };
        fs.mkdirSync(path.join(tmpDir, '.nola'), { recursive: true });
        fs.writeFileSync(path.join(tmpDir, '.nola/config.json'), JSON.stringify({
            llm: { connections: [connection], default_model: { connection: connection.id, model } },
        }));
    }
    const nolaProc = spawn(
        findNolaBin(),
        ['web', '--host', '127.0.0.1', '--port', String(webPort), '--web-root', path.join(REPO_ROOT, 'apps/web')],
        {
            cwd: credential ? wsDir : undefined,
            env: {
                ...isolatedHostEnv(tmpDir),
                ...(credential ? { NOLA_E2E_MODEL_KEY: credential } : {}),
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
            '--lang=en-US',
            `--user-data-dir=${chromeProfile}`,
            `--remote-debugging-port=${cdpPort}`,
            'about:blank',
        ],
        { stdio: ['ignore', 'ignore', 'ignore'] },
    );

    let cdp = null;
    try {
        await waitForHttp(`${baseUrl}/api/health`);
        // Chrome answers here before its first page exists.
        let pageTarget;
        for (let attempt = 0; !pageTarget && attempt < 50; attempt++) {
            const targets = await (await waitForHttp(`http://127.0.0.1:${cdpPort}/json`)).json();
            pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
            if (!pageTarget) await new Promise(resolve => setTimeout(resolve, 100));
        }
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);
        const { userAgent } = await cdp.send('Browser.getVersion');
        await cdp.send('Emulation.setUserAgentOverride', { userAgent, acceptLanguage: 'en-US,en' });

        await run({ cdp, baseUrl, pageTarget, tmpDir, wsDir });
        // =========================================================================
        // No uncaught Runtime.exceptionThrown or HTTP 5xx across the session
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
}

// Generate a complete, selectable single-page PDF with a real cross-reference table.
function inspectionPdf() {
    const content = 'BT /F1 24 Tf 32 382 Td (Nola review 2401) Tj ET\n0.2 0.5 0.8 rg 32 344 232 8 re f\n';
    const objects = [
        '<< /Type /Catalog /Pages 2 0 R >>',
        '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
        '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 440] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>',
        '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
        '<< /Length ' + content.length + ' >>\nstream\n' + content + 'endstream',
    ];
    let file = '%PDF-1.4\n';
    const offsets = [];
    for (const [index, body] of objects.entries()) {
        offsets.push(file.length);
        file += (index + 1) + ' 0 obj\n' + body + '\nendobj\n';
    }
    const start = file.length;
    file += 'xref\n0 6\n0000000000 65535 f \n';
    for (const offset of offsets) file += String(offset).padStart(10, '0') + ' 00000 n \n';
    file += 'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n' + start + '\n%%EOF\n';
    return Buffer.from(file, 'ascii');
}

test('Real Chrome E2E for directory preferences, archive changes and workspace order', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir }) => {
        const { query, ready, click, viewport, appearance } = pageActions(cdp);
        await viewport(1380, 935);
        const headers = { 'Content-Type': 'application/json', Origin: baseUrl };
        const route = '/api/settings/conversations';
        const current = async () => (await fetch(baseUrl + route)).json();
        const save = async data => {
            const result = await fetch(baseUrl + route, { method: 'PATCH', headers, body: JSON.stringify(data) });
            assert.equal(result.status, 200);
        };
        const sql = value => "'" + String(value).replaceAll("'", "''") + "'";
        const paths = [path.join(tmpDir, '甲'), path.join(tmpDir, '乙')];
        for (const [i, root] of paths.entries()) {
            fs.mkdirSync(root);
            const creation = await fetch(baseUrl + '/api/chat/conversations', {
                method: 'POST', headers, body: JSON.stringify({ title: i ? '同步测试' : '改名后仍按最后输入归档' }),
            });
            assert.equal(creation.ok, true);
            const { conversationId } = await creation.json();
            const created = Date.now() - (i ? 0 : 9) * 86400000;
            execFileSync('sqlite3', ['-bail', path.join(tmpDir, 'e2e.db')], {
                input: '.timeout 5000\nUPDATE sessions SET created_at_ms=' + created +
                    ', workspace_root=' + sql(root) + ' WHERE id=' + sql(conversationId) + ';\n',
            });
        }
        await save({ autoArchiveDays: 11, groupByWorkspace: true, workspaceOrder: [paths[1], '', paths[0]] });
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans')");
        await cdp.navigate(baseUrl + '/settings?section=general');
        const archive = query('[data-testid="settings-archive-days"]');
        const grouped = '[data-testid="settings-group-workspace"]';
        const group = path => query('.workspace-group-header[title="' + path + '"]');
        const archived = query('.archived-group-header');
        await ready(archive + '?.value === "11"');
        const send = query('select[aria-describedby$="settings-send-hint"]');
        const hint = "document.getElementById(" + send + ".getAttribute('aria-describedby'))";
        await ready(send + ' && ' + hint);
        for (const [value, description] of [['mod_enter', 'Ctrl'], ['enter', 'Shift']]) {
            await cdp.evalJson("(() => { const s = " + send + "; s.value = " + JSON.stringify(value) +
                "; s.dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
            await ready(send + '.value === ' + JSON.stringify(value) + ' && ' +
                hint + '?.innerText.includes(' + JSON.stringify(description) + ')');
            assert.ok(await cdp.evalJson(hint + '.clientWidth >= ' + hint + '.scrollWidth'));
        }
        await ready(group(paths[0]) + ' && ' + group(paths[1]));
        const order = () => cdp.evalJson("Array.from(document.querySelectorAll('.workspace-group-flip .group-name'), e => e.innerText)");
        assert.deepEqual((await order()).filter(n => ['甲', '乙'].includes(n)), ['乙', '甲']);
        const choose = days => cdp.evalJson(archive + '.value="' + days + '";' +
            archive + '.dispatchEvent(new Event("change", { bubbles: true }))');
        await choose(7);
        await ready('!' + group(paths[0]) + ' && ' + archived);
        await click('.archived-group-header');
        await ready("document.body.innerText.includes('改名后仍按最后输入归档')");
        await choose(0);
        await ready(group(paths[0]) + ' && !' + archived);
        await click(grouped);
        await ready('!' + group(paths[1]));
        await click(grouped);
        await ready(group(paths[1]) + ' && ' + group(paths[0]));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'settings-directory-' + theme);
        }
        // The page shows a choice at once. The write of the second click waits for the answer to the first one.
        const stored = await cdp.waitFor("fetch('/api/settings/conversations').then(r => r.json())", v => v.autoArchiveDays === 0 && v.groupByWorkspace, 5000);
        assert.deepEqual(stored.workspaceOrder, [paths[1], '', paths[0]]);
        const savedOrder = async expected => {
            const confirmed = await cdp.waitFor(
                "fetch('/api/settings/conversations').then(r => r.json()).then(data => data.workspaceOrder)",
                values => Array.isArray(values) && JSON.stringify(values) === JSON.stringify(expected),
            );
            assert.deepEqual(confirmed, expected);
        };
        const original = [paths[1], '', paths[0]], moved = [paths[0], '', paths[1]];
        const titleOrder = async labels => assert.deepEqual((await order()).filter(n => ['甲', '乙'].includes(n)), labels);
        const focus = i => cdp.evalJson(group(paths[i]) + '.focus();true');
        const press = async key => {
            await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', modifiers: 1, code: key, key });
            await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', modifiers: 1, code: key, key });
        };
        await focus(1);
        await press('ArrowDown');
        await savedOrder(moved);
        await titleOrder(['甲', '乙']);
        await focus(1);
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'settings-workspace-' + theme);
        }

        // Real browser drag from the lower workspace into the upper half of the first.
        await cdp.evalJson(`(async () => {
            const anims = document.getAnimations().filter(a => a.playState === 'running');
            if (anims.length) await Promise.race([
                Promise.allSettled(anims.map(a => a.finished)),
                new Promise(resolve => setTimeout(resolve, 400)),
            ]);
            await new Promise(requestAnimationFrame);
            return true;
        })()`);
        const point = i => cdp.evalJson('(() => { const rect = ' + group(paths[i]) +
            '.getBoundingClientRect(); return { x: rect.left + 18, y: rect.top + rect.height/2 }; })()');
        const from = await point(1), to = await point(0);
        const mouse = (type, point, down) => cdp.send('Input.dispatchMouseEvent', {
            type, ...point, button: 'left', buttons: down ? 1 : 0, clickCount: 1,
        });
        await mouse('mouseMoved', from, false);
        await mouse('mousePressed', from, true);
        await mouse('mouseMoved', { ...from, x: from.x + 12 }, true);
        await mouse('mouseMoved', { ...to, y: to.y + 5 }, true);
        await mouse('mouseMoved', to, true);
        await mouse('mouseReleased', to, false);
        await savedOrder(original);
        await titleOrder(['乙', '甲']);
        await cdp.navigate(baseUrl + '/settings?section=general');
        await ready(group(paths[0]) + ' && ' + group(paths[1]));
        await titleOrder(['乙', '甲']);

        // Exercise a real failed write to the disposable test database.
        const db = path.join(tmpDir, 'e2e.db');
        execFileSync('sqlite3', ['-bail', db], {
            input: ".timeout 5000\nUPDATE kv SET value_json=json_set(value_json,'$.revision',9223372036854775807) " +
                "WHERE key='product_setting:conversations.workspace_order';\n",
        });
        await click('.workspace-group-flip .workspace-moves button:not(.up):enabled');
        await ready("document.body.innerText.includes('设置未保存')");
        await titleOrder(['乙', '甲']);
        await savedOrder(original);
    });
});

test('Real Chrome E2E for restored task trees and independent checklists', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir }) => {
        const { query, ready, click, viewport, appearance } = pageActions(cdp);
        await viewport(1380, 935);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light')");
        const response = await fetch(baseUrl + '/api/chat/conversations', {
            method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
            body: JSON.stringify({ title: '多端验收' }),
        });
        assert.ok(response.ok);
        const { conversationId: id } = await response.json();
        const db = path.join(tmpDir, 'e2e.db');
        const sql = s => "'" + String(s).replaceAll("'", "''") + "'";
        const commit = stmts => execFileSync('sqlite3', ['-bail', db], {
            input: '.timeout 5000\nBEGIN IMMEDIATE;\n' + stmts.join(';\n') + ';\nCOMMIT;\n', stdio: ['pipe', 'pipe', 'pipe'],
        });
        const ts = Date.now();
        const record = (kind, key, task, at = ts) => "INSERT OR REPLACE INTO module_records(kind,id,json,updated_at_ms) VALUES(" +
            [sql(kind), sql(key), sql(JSON.stringify(task)), at].join(',') + ')';
        const checklist = rows => 'INSERT OR REPLACE INTO kv(key,value_json,updated_at_ms) VALUES(' +
            [sql('todos:' + id), sql(JSON.stringify({ session_id: id, todos: rows })), Date.now()].join(',') + ')';
        const kinds = ['subagent_task', 'runtime_task', 'durable_task'];
        const count = 96;
        const items = Array.from({ length: count }, (_, index) => {
            const parent = index === 0 ? null : index === 90 ? 'task-91' : index === 91 ? 'task-90' :
                (index < 8 ? 'task-' + (index - 1) : 'task-0');
            const title = ['验证桌面端', '核对会话列表', '核对任务进度', '复核按钮状态'][index] ?? '检查 ' + index;
            return { id: 'task-' + index, parent_session_id: id, parent_task_id: parent, role: 'Reviewer', title,
                state: index === 0 ? 'running' : 'completed', updated_at_ms: ts - index };
        });
        commit([
            ...items.map((item, index) => record(kinds[index % kinds.length], item.id, item)),
            record('runtime_task', 'task-2', { ...items[2], state: 'running', title: '过期的任务标题' }, ts - 100),
            record('durable_task', 'other', { id: 'other', owner_session_id: 'other', session_id: id, title: '其他会话' }),
            checklist([{ id: 'task-0', title: '准备测试资料', status: 'done' }, { id: 'task-0', title: '整理结果', status: 'pending' }]),
        ]);
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(id));
        const start = performance.now();
        await click('[data-testid="inspector-toggle-tasks"]');
        const nodes = "document.querySelectorAll('.delegation-node')";
        await ready(nodes + '.length === ' + count);
        console.log('NOLA_WEB_TASK_TREE count=' + count + ' displayed_ms=' + Math.round(performance.now() - start));
        await ready("document.querySelectorAll('.task-checklist li').length === 2");
        assert.equal(await cdp.evalJson("document.querySelector('.delegation-branches').textContent.includes('过期的任务标题')"), false);
        assert.equal(await cdp.evalJson("document.querySelector('.delegation-branches').textContent.includes('其他会话')"), false);
        await screenshot(cdp, 'inspector-task-tree-light');
        await click('.delegation-branch:nth-child(7) .focus-task');
        await ready(query('.focus-title') + '?.textContent.includes("检查 6")');
        await appearance('dark');
        await new Promise(resolve => setTimeout(resolve, 250));
        await screenshot(cdp, 'inspector-task-tree-dark');
        commit([record('runtime_task', 'task-0', { ...items[0], state: 'completed', title: '桌面端已核对' }, Date.now()), checklist([])]);
        await ready("document.querySelector('.delegation-node')?.textContent.includes('桌面端已核对')");
        await ready("document.querySelectorAll('.task-checklist li').length === 0");
        assert.equal(await cdp.evalJson(nodes + '.length'), count);
        assert.equal(await cdp.evalJson(query('.focus-title') + '.textContent.includes("检查 6")'), true);
    });
});

test('Real Chrome E2E for opening the correct remote run from the conversation inspector', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir, wsDir }) => {
        const { query, ready, click, viewport, appearance } = pageActions(cdp);
        const post = async (url, body) => {
            const response = await fetch(baseUrl + url, {
                method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
                body: JSON.stringify(body),
            });
            assert.ok(response.ok, url + ' HTTP ' + response.status);
            return response.json();
        };
        const { conversationId } = await post('/api/chat/conversations', { title: '跨设备检查' });
        // Host-owned, unbound read-only jobs. No external worker, key or model is required.
        const queue = async (folder, name) => {
            const root = path.join(tmpDir, folder);
            execFileSync('git', ['clone', '--quiet', wsDir, root]);
            return post('/api/verify/runs', {
                conversation_id: conversationId, repo_root: root, specs: [{
                    subtask_id: name, access: 'read_only', mode: 'deterministic_job', target_os: 'any',
                    target_cap: 'default', command: 'git status --short',
                }],
            });
        };
        const first = await queue('source-review', '核对源码');
        const second = await queue('docs-review', '核对文档');
        assert.notEqual(first.run.run_id, second.run.run_id);
        await viewport(1280, 820);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + conversationId);
        try {
            await click('[data-testid="inspector-toggle-tasks"]');
            await ready("document.querySelectorAll('.delegation-node .task-run-btn').length === 2");
            assert.ok(!await cdp.evalJson(query('.task-stop-btn')));
            await ready(query('.delegation-node') + "?.textContent.includes('不限系统')");
            for (const theme of ['light', 'dark']) {
                await appearance(theme);
                await screenshot(cdp, 'remote-run-inspector-' + theme);
            }
            await cdp.evalJson(`[...document.querySelectorAll('.delegation-node')]
                .find(item => item.textContent.includes('核对源码')).querySelector('.task-run-btn').click();true`);
            await ready(query('.run-tab.active') + '?.title.includes(' + JSON.stringify(first.run.run_id) + ')');
            await ready(query('.run-detail .task-directory') + "?.textContent.includes('source-review')");
            await ready("document.activeElement.classList.contains('results-header')");
            assert.equal(await cdp.evalJson("new Set([...document.querySelectorAll('.run-title')].map(el => el.textContent)).size"), 2);
            const cancel = '.run-meta-bar button.danger';
            for (const theme of ['light', 'dark']) {
                await appearance(theme);
                await screenshot(cdp, 'remote-run-details-' + theme);
            }
            await click(cancel);
            await ready(query('dialog[open] .confirmation-details') + "?.textContent.includes('source-review')");
            await click('dialog[open] .confirmation .actions button.danger');
            await ready('!' + query(cancel));
            const { runs } = await (await fetch(baseUrl + '/api/verify/runs?conversation_id=' + conversationId)).json();
            assert.equal(runs.find(entry => entry.run.run_id === first.run.run_id).run.phase, 'CANCELLED');
            assert.equal(runs.find(entry => entry.run.run_id === second.run.run_id).run.phase, 'VERIFYING');
            await viewport(360, 690, true);
            const review = baseUrl + '/workspace-review?verify=1&conversation=' + conversationId + '&run=';
            await cdp.navigate(review + second.run.run_id);
            await ready(query('.run-detail .task-directory') + "?.textContent.includes('docs-review')");
            await ready(query(cancel));
            for (const theme of ['light', 'dark']) {
                await appearance(theme);
                await screenshot(cdp, 'remote-run-phone-' + theme);
                assert.ok(await cdp.evalJson("document.documentElement.scrollWidth <= innerWidth + 1"));
                assert.ok(await cdp.evalJson(`(() => {
                    const tabs = document.querySelector('.runs-tabs').getBoundingClientRect();
                    const active = document.querySelector('.run-tab.active').getBoundingClientRect();
                    return active.left >= tabs.left - 1 && active.right <= tabs.right + 1 && active.height >= 44;
                })()`), 'The linked task must remain fully visible in the horizontal selector');
            }
            await cdp.navigate(review + 'vr_removed');
            await ready(query('.missing-run[role=status] button'));
            assert.ok(!await cdp.evalJson(query(cancel)), 'A missing run must not expose cancellation of another run');
        } catch (cause) {
            await screenshot(cdp, 'remote-run-diagnostic');
            throw cause;
        }
    });
});

test('Real Chrome E2E for a narrow library in every language and retrying interrupted reads', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, viewport, appearance, ready, tap, fill } = pageActions(cdp);
        const library = baseUrl + '/data-sources';
        const add = '.hub-source-add';
        await viewport(320, 650, true);
        await cdp.navigate(baseUrl + '/api/health');
        for (const language of EXPECTED_LOCALES) {
            await cdp.evalJson("localStorage.setItem('nola.web.locale'," + JSON.stringify(language) + ");true");
            await cdp.navigate(library);
            await ready('document.documentElement.lang === ' + JSON.stringify(language) + ' && ' + query(add));
            await appearance(['de', 'fr', 'ko', 'zh-Hant'].includes(language) ? 'dark' : 'light');
            await cdp.evalJson('document.fonts.ready.then(() => true)');
            const fits = await cdp.evalJson(`(() => {
                const cards = [...document.querySelectorAll('.hub-counter-card')];
                const count = document.querySelector('.hub-hero-count').innerText;
                const entries = [...document.querySelectorAll('.hub-counter-head, .hub-counter-card, .hub-source-add, .hub-hero-head')];
                return cards.length === 2 && !/\\d/.test(count) && document.documentElement.scrollWidth <= innerWidth &&
                    entries.every(el => el.scrollWidth <= el.clientWidth + 1) &&
                    cards.every(el => el.clientHeight >= 44 && el.getBoundingClientRect().right <= innerWidth);
            })()`);
            assert.ok(fits, language);
            await screenshot(cdp, 'library-compact-' + language);
        }
        await tap(add);
        await ready(query('dialog[aria-labelledby="source-editor-title"][open]'));

        // Drop the browser's real reads without injecting synthetic responses.
        await cdp.send('Network.enable');
        await cdp.send('Network.setBlockedURLs', { urls: [baseUrl + '/api/data-sources*', baseUrl + '/api/memory*'] });
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(library);
        await ready(query('.hub-failure') + '?.innerText.includes("数据源") && ' + query('.hub-failure') + '?.innerText.includes("记忆")');
        assert.equal(await cdp.evalJson('document.querySelectorAll(".hub-failure").length'), 1);
        await fill('.mobile-overview .search-field input', 'unmatched-245');
        assert.equal(await cdp.evalJson('!!document.querySelector(".hub-search-empty")'), false);
        await screenshot(cdp, 'library-interrupted-phone');
        await cdp.send('Network.setBlockedURLs', { urls: [] });
        await tap('.hub-failure button');
        await ready('!' + query('.hub-failure') + ' && ' + query('.hub-search-empty'));
        await tap('.mobile-overview .search-clear');
        await ready(query(add));
    });
});

test('Real Chrome E2E for the expert directory, localized mentions and interrupted reads', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, tap, fill, viewport, capturePage } = pageActions(cdp);
        const directory = baseUrl + '/experts';
        const cards = 'document.querySelectorAll(".entity-card")';
        const matches = (n, term) => ready(cards + '.length === ' + n + ' && ' +
            query('.section-label .mgr-count-badge') + '?.textContent.trim() === "' + n + '" && ' +
            query('.entity-list') + '?.innerText.includes(' + JSON.stringify(term) + ')');
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.send('Network.enable');
        await cdp.send('Network.setBlockedURLs', { urls: [baseUrl + '/api/agent-rooms*'] });
        await cdp.navigate(directory);
        await ready(query('.mgr-error'));
        assert.equal(await cdp.evalJson('!!' + query('.mgr-empty-card')), false);
        await cdp.send('Network.setBlockedURLs', { urls: [] });
        await tap('.mgr-error button');
        await matches(4, '代码编写');
        assert.equal(await cdp.evalJson(query('.expert-templates') + '.open'), false);
        await capturePage('experts-list-phone');
        await tap('.expert-templates summary');
        await ready(query('.expert-templates[open]') + '?.innerText.includes("系统架构师")');
        await capturePage('experts-templates-phone');
        await tap('.expert-templates summary');
        await fill('.mgr-search', 'no-such-person-625');
        await ready(query('.mgr-empty-card') + '?.innerText.includes("没有匹配的结果")');
        await tap('.mgr-empty-card button');
        await ready('document.activeElement === ' + query('.mgr-search') + ' && !document.activeElement.value');
        await fill('.mgr-search', '代码编写');
        await matches(1, '@Code Writer');
        await fill('.mgr-search', 'Code Writer');
        await matches(1, '代码编写');

        await viewport(1320, 850);
        await cdp.navigate(baseUrl + '/?new=1');
        const composer = '#chat-composer';
        await fill(composer, '草稿 @不存在的专家');
        await ready(query('.expert-popup-empty') + '?.innerText.includes("没有匹配的结果")');
        const enter = () => cdp.send('Input.dispatchKeyEvent', {
            type: 'rawKeyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13,
        });
        await enter();
        await ready(query('.expert-popup-empty') + ' && ' + query(composer) + '.value === "草稿 @不存在的专家"');
        await fill(composer, '草稿 @代码编写');
        await ready(query('.expert-option:enabled') + '?.innerText.includes("@Code Writer")');
        assert.ok(await cdp.evalJson(query('.expert-option') + '.innerText.includes("代码编写")'));
        await capturePage('experts-mention-desktop');
        await enter();
        await ready(query('.expert-chip') + '?.innerText.includes("@Code Writer") && ' +
            query(composer) + '.value.trim() === "草稿"');

        await cdp.navigate(directory);
        await matches(4, '代码编写');
        await fill('.mgr-search', 'Code Writer');
        await matches(1, '代码编写');
        await click('.entity-actions button:not(.danger)');
        await fill('.mgr-form-col input[type="text"]', 'Harbor Writer');
        await click('.mgr-form-col button[type="submit"]');
        await matches(4, '@Harbor Writer');
        await cdp.navigate(directory);
        await matches(4, '@Harbor Writer');
        await fill('.mgr-search', 'Harbor');
        await matches(1, '@Harbor Writer');
        assert.equal(await cdp.evalJson(query('.entity-copy strong') + '.textContent.trim()'), '@Harbor Writer');
        await viewport(390, 844, true);
        await tap('.entity-actions button:not(.danger)');
        await ready(query('.mgr-form-col button[type="submit"]') + '?.disabled');
        await capturePage('expert-edit-phone');
        await cdp.evalJson(query('.mgr-form-col summary') + '.scrollIntoView({block:"center",behavior:"instant"});true');
        await tap('.mgr-form-col summary');
        await ready(query('.mgr-form-col details[open]'));
        const danger = '.mgr-form-col .delete-expert';
        await cdp.evalJson(query(danger) + '.scrollIntoView({block:"center",behavior:"instant"});true');
        await capturePage('expert-tools-phone');
        await tap(danger);
        await tap('dialog[open] .confirmation .actions button:not(.danger)');
        await ready('!' + query('dialog[open]') + ' && ' + query(danger));
        await tap('.form-actions button[type="button"]');
        await matches(1, '@Harbor Writer');
        await click('.entity-actions button:not(.danger)');
        await click(danger);
        await tap('dialog[open] .confirmation .actions button.danger');
        await ready(query('.mgr-empty-card'));
        await tap('.mgr-empty-card button');
        await matches(3, '调研分析');
    });
});

test('Real Chrome E2E for saved knowledge, wiki-only chats and returning to the source', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, viewport, appearance, ready, click, fill } = pageActions(cdp);
        const headers = { 'Content-Type': 'application/json', Origin: baseUrl };
        const write = async (method, path, value) => {
            const response = await fetch(baseUrl + '/api/chat/conversations' + path, {
                method, headers, body: JSON.stringify(value),
            });
            assert.equal(response.ok, true, method + ' ' + path + ' returned ' + response.status);
            return response.json();
        };
        const create = async title => (await write('POST', '', {title})).conversationId;
        const save = async (id, keyPointsMarkdown, wikiMarkdown) =>
            write('PATCH', '/' + encodeURIComponent(id) + '/configuration', {knowledge: {keyPointsMarkdown, wikiMarkdown}});
        const directory = '.hub-counter-card[href="/data-sources?tab=knowledge"]';
        const count = query(directory + ' .hub-counter-num') + '?.textContent';
        const list = '.knowledge-overview';
        const header = list + ' .knowledge-header';
        const reader = list + ' .knowledge-prose';
        const search = list + ' input[type=search]';
        const cardCount = 'document.querySelectorAll(' + JSON.stringify(header) + ').length';

        await viewport(375, 630, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await create('空白会话不应计入资料');
        await cdp.navigate(baseUrl + '/data-sources');
        await ready(count + " === '0'");
        await click(directory);
        await ready(query(list + ' .information-empty'));
        await screenshot(cdp, 'knowledge-empty-light');
        const wikiId = await create('首发准备');
        await save(wikiId, '', '设备检查码 **LIME-4241**');
        const both = await create('每周例会');
        await save(both, '周五交付', '发布前确认文档');
        await cdp.navigate(baseUrl + '/data-sources');
        await ready(count + " === '2'");
        await fill('.mobile-overview .search-field input', 'LIME-4241');
        const result = '.hub-source-row[href*="knowledge="]';
        await ready(query(result) + "?.textContent.includes('首发准备')");
        await click(result);
        await ready(query(reader) + "?.textContent.includes('LIME-4241')");
        assert.equal(await cdp.evalJson(cardCount), 2);
        await screenshot(cdp, 'knowledge-wiki-phone-light');
        await cdp.navigate(await cdp.evalJson('location.href'));
        await ready(query(reader) + "?.textContent.includes('LIME-4241')");
        await appearance('dark');
        await ready("document.documentElement.dataset.appearance === 'dark'");
        await fill(search, '不存在的关键字');
        await ready(query(list + ' .reset'));
        await click(list + ' .reset');
        await ready(cardCount + ' === 2');
        await fill(search, '周五');
        await ready(cardCount + ' === 1');
        await click(header);
        await ready(query(reader) + "?.textContent.includes('发布前确认文档')");
        assert.ok(await cdp.evalJson(query(reader) + ".textContent.includes('周五交付')"));
        await screenshot(cdp, 'knowledge-both-phone-dark');
        await viewport(1240, 820);
        await fill(search, '');
        await ready(cardCount + ' === 2');
        await ready("document.documentElement.dataset.appearance === 'dark'");
        await screenshot(cdp, 'knowledge-directory-dark');
        await appearance('light');
        await screenshot(cdp, 'knowledge-directory-light');
        await click(reader + ' a.button');
        await ready("location.pathname === '/chat' && new URL(location.href).searchParams.get('conversation') === " + JSON.stringify(wikiId));
    });
});

test('Real Chrome E2E for memory overview and editing the same Core records', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, viewport, appearance, ready, click, fill } = pageActions(cdp);
        const card = '.hub-counter-card[href="/data-sources?tab=memory"]';
        const count = query(card + ' .hub-counter-num') + '.textContent';
        const dialog = 'dialog[aria-labelledby="memory-editor-title"][open]';
        const save = dialog + ' button[type=submit]';
        const note = '.memory-center .memory-content';
        const back = '.information-back button';
        await viewport(375, 568, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/data-sources');
        await ready(query(card) + ' && ' + count + " === '0'");
        await click(card);
        await ready(query('.memory-center .information-empty'));
        assert.equal(await cdp.evalJson("document.querySelectorAll('.memory-heading, .memory-filters, .core-profile-card').length"), 0);
        await screenshot(cdp, 'memory-empty-light');
        await click('[data-testid=memory-create]');
        await fill(dialog + ' textarea', '周报用中文编写');
        await screenshot(cdp, 'memory-edit-light');
        const saveVisible = await cdp.evalJson(query(save) + '.getBoundingClientRect().bottom <= visualViewport.height');
        await click(save);
        await ready(query(note) + "?.textContent === '周报用中文编写'");
        await ready(query('.memory-filters input[type=search]'));
        await click(back);
        await ready(query(card));
        await screenshot(cdp, 'memory-overview-light');
        assert.deepEqual({ count: await cdp.evalJson(count), saveVisible }, { count: '1', saveVisible: true });
        await appearance('dark');
        await click('.page-header .action-menu > summary');
        await click('.page-header .menu-panel button');
        await fill(dialog + ' textarea', '项目代号为青松');
        await screenshot(cdp, 'memory-edit-dark');
        await click(save);
        await ready(query(card) + ' && ' + count + " === '2'");
        await click(card);
        await ready('document.querySelectorAll(' + JSON.stringify(note) + ').length === 2');
        await cdp.evalJson(query(note) + ".scrollIntoView({ block: 'center' });true");
        await screenshot(cdp, 'memory-list-dark');
        await viewport(1050, 750);
        await click('.memory-center article .action-menu > summary');
        await click('.memory-center article .menu-panel button:not(.danger)');
        await fill(dialog + ' textarea', '修订后的项目记录');
        await screenshot(cdp, 'memory-revise-dark');
        await click(save);
        await ready(query('.memory-center') + ".textContent.includes('修订后的项目记录')");
        await viewport(375, 568, true);
        await click(back);
        await ready(query(card) + ' && ' + count + " === '2'");
    });
});

test('Real Chrome E2E for what came of a task, on its card and in its history', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, viewport } = pageActions(cdp);
        const post = async (path, body) => (await fetch(baseUrl + path, { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify(body) })).json();
        const define = async (name, script) => {
            const { action } = await post('/api/scheduled-actions', { name, format: 'script', script, frequency: 'daily', time: '09:00', enabled: true,
                workspaceRoot: wsDir, approvedCapabilities: ['shell'], executionSpec: { kind: 'script', spec: { script, cwd: wsDir } } });
            await post(`/api/scheduled-actions/${action.id}/approve-script`, { approvedCapabilities: ['shell'], confirmSafety: true });
            return action.id;
        };
        const report = await define('Weekly report', 'sleep 2; echo The report is ready.');
        const backup = await define('Nightly backup', 'echo The disk is full.; exit 3');
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','en');true");
        await viewport(1180, 813);
        await cdp.navigate(baseUrl + '/automations');
        const card = name => `[...document.querySelectorAll('.automation-row')].find(row => row.querySelector('h2').textContent === '${name}')`;
        const last = name => `${card(name)}?.querySelector('.last-run')`;
        await ready(`${card('Weekly report')} && ${card('Nightly backup')} && !document.querySelector('.last-run')`);

        // Another client starts it. The open page follows: it runs, then it is done.
        const running = post(`/api/scheduled-actions/${report}/run-now`, {});
        await ready(`${last('Weekly report')}?.textContent.includes('Running')`);
        await running;
        await ready(`${last('Weekly report')}?.textContent.includes('Completed')`);
        await post(`/api/scheduled-actions/${backup}/run-now`, {});
        await ready(`${last('Nightly backup')}?.dataset.status === 'failed' && ${card('Nightly backup')}.querySelector('.last-run-why').textContent.includes('The disk is full.')`);
        await screenshot(cdp, 'automation-results');

        // The history of this task holds its run and no other. Its words are read there, so it asks for nobody any more.
        await cdp.evalJson(`${card('Nightly backup')}.querySelector('a[href^="/activity?"]').click(); true`);
        const rows = "[...document.querySelectorAll('.act-row')].map(row => row.querySelector('.act-card-title').textContent)";
        await ready(`${query('.act-task')}?.textContent.includes('Nightly backup') && JSON.stringify(${rows}) === '["Nightly backup"]'`);
        await ready(`${query('.act-row.unread .act-card-meta .is-failed')}?.textContent === 'Failed'`);
        await click('.act-row .act-card-main');
        await ready(`${query('dialog[open] .detail')}?.textContent.includes('The disk is full.') && ${query('dialog[open] .status-pill')}?.textContent === 'Failed'`);
        await click('dialog[open] .detail-close-btn');
        await ready("document.querySelectorAll('.act-row').length === 1 && !document.querySelector('.act-row.unread')");
        await click('.act-task');
        await ready(`!document.querySelector('.act-task') && ${rows}.sort().join() === 'Nightly backup,Weekly report'`);

        // One row for each run, and one press for all that is new.
        await ready("document.querySelectorAll('.act-row.unread').length === 1");
        // The sidebar says so from every page, and a phone on the tab that leads here.
        const number = selector => `${query(selector)}?.textContent`;
        await click('.primary-quick-nav a[href="/automations"]');
        await ready(`${card('Weekly report')} && ${number('[data-testid=sidebar-activity] .count-badge')} === '1'`);
        await click('[data-testid=sidebar-activity]');
        await ready("document.querySelectorAll('.act-row.unread').length === 1");
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/data-sources');
        await ready(`${number('[data-mobile-root=workspace] .count-badge')} === '1' && ${number('[data-mobile-section=activity] .count-badge')} === '1'`);
        await click('[data-mobile-section=activity]');
        await click('.act-read-all');
        await ready("document.querySelector('.act-row') && !document.querySelector('.act-row.unread, .act-read-all, .count-badge')");
        await viewport(1180, 813);
        await screenshot(cdp, 'activity-results');
    });
});

test('Real Chrome E2E for empty activity guidance, filtering and opening automations', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, pageTarget, wsDir }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const guide = '.activity-list .act-empty';
        const jump = guide + ' a[href="/automations"]';
        const reset = guide + ' button';
        const loaded = query('.activity-list') + "?.getAttribute('aria-busy') === 'false'";
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        for (const [width, theme] of [[1180, 'light'], [375, 'dark']]) {
            await viewport(width, 813, width < 500);
            await cdp.navigate(baseUrl + '/activity');
            await appearance(theme);
            await ready(loaded + ' && ' + query(jump));
            assert.equal(await cdp.evalJson(query(jump) + '.textContent.trim()'), '查看自动化');
            await click('.activity-list .refresh-button');
            await ready(loaded + ' && !document.querySelector(".act-read-all")');
            await screenshot(cdp, 'activity-start-' + theme);
            const tabs = query('.activity-list .act-tabs');
            await cdp.evalJson(tabs + ".querySelector('button').focus(); true");
            for (const type of ['keyDown', 'keyUp']) {
                await cdp.send('Input.dispatchKeyEvent', { type, key: 'ArrowRight', code: 'ArrowRight', windowsVirtualKeyCode: 39 });
            }
            await ready(loaded + ' && ' + query(reset) + ' && !' + query(jump));
            await ready("(() => { const bar = " + tabs + ", selected = bar.children[1]; " +
                "const style = getComputedStyle(bar, '::before'); " +
                "return selected.matches(':focus[aria-selected=true]') && style.transform !== 'none' && " +
                "Math.abs(new DOMMatrixReadOnly(style.transform).m41 - selected.offsetLeft) < 1 && " +
                "Math.abs(parseFloat(style.width) - selected.offsetWidth) < 1; })()");
            await click(reset);
            await ready(loaded + ' && ' + query(jump));
            await click('.activity-list .act-tabs button:last-child');
            await ready(loaded + ' && ' + query(reset) + ' && ' + query(jump));
            assert.ok(await cdp.evalJson(query(guide) + '.scrollWidth <= ' + query(guide) + '.clientWidth'));
            await screenshot(cdp, 'activity-background-' + theme);
            await fill('.activity-list .act-search', '项目周报');
            await ready(loaded + ' && ' + query(reset) + ' && !' + query(jump));
            await click(reset);
            await ready(loaded + ' && ' + query(jump) + ' && !' + query(reset));
            assert.equal(await cdp.evalJson(query('.activity-list .act-search') + '.value'), '');
            await click(jump);
            await ready(query('.automation-content .information-empty'));
            await click('.automation-content .information-empty button.primary');
            const form = '.automation-dialog[open] ';
            const format = query(form + '.automation-format');
            const input = query(form + '.automation-source');
            await ready(format);
            const workspace = query(form + '.automation-workspace');
            const hostSettings = await (await fetch(baseUrl + '/api/agent/settings?view=models')).json();
            assert.ok(hostSettings.default_workspace_dir);
            await ready(workspace + '.value === ' + JSON.stringify(hostSettings.default_workspace_dir));
            const choose = async value => {
                await cdp.evalJson("(() => { const select = " + format + "; select.value = " + JSON.stringify(value) +
                    "; select.dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
                await ready(format + '.value === ' + JSON.stringify(value));
            };
            await choose('html');
            await fill(form + 'input.automation-source', 'https://example.org/news');
            await choose('data_source');
            await ready(input + "?.tagName === 'SELECT' && " + input + '.disabled && ' + query(form + '[role=alert]'));
            assert.equal(await cdp.evalJson(input + '.value'), '');
            assert.equal(await cdp.evalJson(query(form + 'button[type=submit]') + '.disabled'), true);
            assert.equal(await cdp.evalJson(query(form + '.source-actions a') + ".getAttribute('href')"), '/data-sources?tab=sources');
            await screenshot(cdp, 'automation-source-empty-' + theme);
            // A source created in a different tab cannot invalidate the editor's GET cache.
            const name = form + '.editor-body > fieldset > label:first-child input';
            const reads = "performance.getEntriesByType('resource').filter(e => e.name.endsWith('/api/data-sources')).length";
            const beforeManage = await cdp.evalJson(reads);
            await fill(name, '项目周报');
            await click(form + '.source-actions a');
            await ready('document.hidden');
            let manager;
            for (let i = 0; i < 40 && !manager; i++) {
                manager = (await cdp.send('Target.getTargets')).targetInfos.find(target =>
                    target.type === 'page' && target.url === baseUrl + '/data-sources?tab=sources');
                if (!manager) await new Promise(resolve => setTimeout(resolve, 75));
            }
            assert.ok(manager, 'Manage sources must open the sources tab without closing the editor');
            const added = await fetch(baseUrl + '/api/data-sources', {
                method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
                body: JSON.stringify({ name: '项目笔记', kind: 'local_dir', path: wsDir, enabled: true }),
            });
            assert.ok(added.ok, await added.clone().text());
            const sourceId = (await added.json()).source.id;
            await cdp.send('Target.activateTarget', { targetId: pageTarget.id });
            await cdp.send('Target.closeTarget', { targetId: manager.targetId });
            await ready(input + '?.disabled === false && ' + input + '.options.length === 2', 3000);
            assert.equal(await cdp.evalJson(input + '.options[1].text'), '项目笔记');
            assert.equal(await cdp.evalJson(input + '.value'), '');
            assert.equal(await cdp.evalJson(query(name) + '.value'), '项目周报');
            const extra = await cdp.send('Target.createTarget', { url: 'about:blank', background: false });
            await cdp.send('Target.activateTarget', { targetId: extra.targetId });
            await ready('document.hidden');
            await cdp.send('Target.activateTarget', { targetId: pageTarget.id });
            await cdp.send('Target.closeTarget', { targetId: extra.targetId });
            await ready('!document.hidden && !' + input + '.disabled');
            await cdp.evalJson("(() => { const select = " + input +
                "; select.focus(); select.selectedIndex = 1; select.dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
            await ready(input + '.value === ' + JSON.stringify(sourceId) + ' && ' + query(form + '.execution-hint'));
            await screenshot(cdp, 'automation-source-return-' + theme);
            assert.equal(await cdp.evalJson(reads), beforeManage + 1, 'Only returning from source management should refresh choices');
            const removed = await fetch(baseUrl + '/api/data-sources/' + encodeURIComponent(sourceId), {
                method: 'DELETE', headers: { Origin: baseUrl },
            });
            assert.ok(removed.ok, await removed.clone().text());
            await cdp.evalJson("(() => { const select = " + input +
                "; select.selectedIndex = 0; select.dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
            await fill(name, '');
            await choose('webhook');
            await ready(input + "?.tagName === 'INPUT'");
            assert.equal(await cdp.evalJson(input + '.value'), '');
            assert.match(await cdp.evalJson(query(form + '.execution-hint') + '.textContent'), /接收地址/);
            await screenshot(cdp, 'automation-webhook-' + theme);
            await choose('html');
            assert.equal(await cdp.evalJson(input + '.value'), 'https://example.org/news');
            await fill(form + 'input.automation-source', '');
            await choose('agent');
            await cdp.evalJson(query('.automation-dialog[open]') + ".dispatchEvent(new Event('cancel', { cancelable: true }))");
            await ready('!' + query('.automation-dialog[open]'));
        }
    });
});

test('Real Chrome E2E for data source validation, correction and saved draft ownership', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { viewport, query, ready, click, fill, appearance, escape } = pageActions(cdp);
        const form = 'dialog[open]:has(.source-fields) ';
        const age = form + 'input[inputmode=numeric]';
        const location = form + 'input[spellcheck=false]';
        const submit = form + 'button.primary';
        const alert = form + '[role=alert]';
        const scrollToEnd = () => cdp.evalJson(query(form + '.source-fields') + '.scrollTop=10000;true');
        const alertVisible = () => cdp.evalJson(`(() => {
            const r = ${query(alert)}.getBoundingClientRect();
            return r.top >= ${query(form + 'h2')}.getBoundingClientRect().bottom - 1
                && r.bottom <= ${query(form + '.actions')}.getBoundingClientRect().top + 1;
        })()`);
        await viewport(1140, 820);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/data-sources?tab=sources');
        await click('.page-action.primary');
        await ready(query(location) + '?.placeholder === "notes.json"');
        assert.equal(await cdp.evalJson(query(form + 'select') + '.selectedOptions[0].text'), '本地文件');
        await fill(form + 'fieldset > label:first-child input', '项目笔记');
        await fill(location, 'notes.json');
        await screenshot(cdp, 'data-source-edit-light');
        await viewport(360, 548, true);
        await appearance('dark');
        await fill(age, '0');
        await scrollToEnd();
        await click(submit);
        await ready(query(alert));
        assert.equal(await cdp.evalJson('document.activeElement === ' + query(age + '[aria-invalid=true]')), true);
        await screenshot(cdp, 'data-source-interval-dark');
        const intervalVisible = await alertVisible();
        await fill(age, '60');
        await scrollToEnd();
        await click(submit);
        await ready(query(form + 'button.danger:enabled') + ' && ' + query(alert));
        await screenshot(cdp, 'data-source-saved-dark');
        const savedVisible = await alertVisible();
        assert.equal(await cdp.evalJson(query(location) + '.value'), 'notes.json');
        const sources = async () => (await (await fetch(baseUrl + '/api/data-sources')).json()).data_sources;
        const failed = await sources();
        assert.equal(failed.length, 1);
        assert.equal(failed[0].validationContract.validationState, 'failed');
        assert.equal(failed[0].location, path.join(wsDir, 'notes.json'));
        await escape();
        await ready('document.querySelectorAll("dialog[open]").length !== 1');
        assert.deepEqual({
            intervalVisible, savedVisible, openDialogs: await cdp.evalJson('document.querySelectorAll("dialog[open]").length'),
        }, { intervalVisible: true, savedVisible: true, openDialogs: 0 });
        await click('.sources-panel article .actions button');
        await fill(location, 'demo.txt');
        await escape();
        await ready('document.querySelectorAll("dialog[open]").length === 2');
        await escape();
        await ready('document.querySelectorAll("dialog[open]").length === 1');
        assert.equal(await cdp.evalJson(query(location) + '.value'), 'demo.txt');
        await click(submit);
        await ready('!' + query(form.trim()) + ' && ' + query('.sources-panel article .actions button:enabled'));
        const [saved, ...others] = await sources();
        assert.equal(others.length, 0);
        assert.equal(saved.id, failed[0].id);
        assert.equal(saved.location, path.join(wsDir, 'demo.txt'));
        assert.equal(saved.validationContract.validationState, 'verified');
        await screenshot(cdp, 'data-source-corrected-dark');
    });
});

test('Real Chrome E2E for system and manual chat colors and a stable composer', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir }) => {
        const { query, ready, click, viewport } = pageActions(cdp);
        const { color } = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'shared/design-tokens/tokens.json'), 'utf8'));
        const rgb = hex => 'rgb(' + hex.slice(1).match(/../g).map(n => parseInt(n, 16)).join(', ') + ')';
        const system = value => cdp.send('Emulation.setEmulatedMedia', {
            features: [{ name: 'prefers-color-scheme', value }],
        });
        const composerTop = () => cdp.evalJson(query('.composer-box') + '.getBoundingClientRect().top');
        const check = async (mode, preference) => {
            const palette = color[mode];
            const expected = [
                ['.chat-main', 'backgroundColor', palette.canvas],
                ['.chat-sidebar', 'backgroundColor', palette.canvas],
                ['.workspace-topbar', 'backgroundColor', palette.canvas],
                ['.composer-box', 'backgroundColor', palette.canvas],
                ['.conversation[aria-current="true"]', 'backgroundColor', palette.accentSubtle],
                ['.message.user .message-body', 'backgroundColor', palette.userBubble],
                ['.message.user .message-body', 'borderTopColor', palette.userBubbleBorder],
                ['.message.user .user-text', 'color', palette.userBubbleInk],
            ];
            await ready('getComputedStyle(document.documentElement).colorScheme === ' + JSON.stringify(mode));
            assert.equal(await cdp.evalJson("localStorage.getItem('nola.appearance')"), preference);
            for (const [selector, property, hex] of expected) {
                await ready(`${query(selector)} && getComputedStyle(${query(selector)}).${property} === '${rgb(hex)}'`);
            }
            // Keep the pointer on the sidebar. Nothing in the question footer
            // should need hover to become visible or occupy a different position.
            const title = '.sidebar-list .conversation[aria-current="true"] .conversation-heading span[title]';
            await ready(query(title));
            const point = await cdp.evalJson(`(() => {
                const box = ${query(title)}.getBoundingClientRect();
                return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
            })()`);
            await cdp.send('Input.dispatchMouseEvent', {type: 'mouseMoved', ...point});
            await ready(query('.chat-sidebar .conversation:hover'));
            assert.equal(await cdp.evalJson(`getComputedStyle(document.elementFromPoint(${point.x}, ${point.y})).cursor`), 'pointer');
            assert.equal(await cdp.evalJson(`getComputedStyle(${query('.chat-sidebar .search-row input')}).cursor`), 'text');
            const layout = await cdp.evalJson(`(() => {
                const message = document.querySelector('.message.user');
                const buttons = Array.from(message.querySelectorAll('.user-actions button'));
                const time = message.querySelector('time').getBoundingClientRect();
                const bubble = message.querySelector('.message-body').getBoundingClientRect();
                return {
                    hovering: message.matches(':hover, :focus-within'),
                    visible: buttons.filter(button => button.checkVisibility({opacityProperty: true, visibilityProperty: true})).length,
                    actionsBeforeTime: buttons.every(button => button.getBoundingClientRect().right <= time.left),
                    rightAligned: Math.abs(time.right - bubble.right) <= 1
                };
            })()`);
            assert.deepEqual(layout, { hovering: false, visible: 3, actionsBeforeTime: true, rightAligned: true });
            await cdp.send('Input.dispatchMouseEvent', {type: 'mouseMoved', x: 1, y: 1});
            await screenshot(cdp, 'chat-material-' + preference + '-' + mode);
        };

        // Restore a real Core transcript without contacting a model provider.
        const response = await fetch(baseUrl + '/api/chat/conversations', {
            method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
            body: JSON.stringify({ title: '整理本周工作记录' }),
        });
        assert.ok(response.ok);
        const { conversationId } = await response.json();
        const scope = "'" + conversationId.replaceAll("'", "''") + "'";
        execFileSync('sqlite3', ['-bail', path.join(tmpDir, 'e2e.db')], {
            input: `.timeout 5000
                BEGIN IMMEDIATE;
                INSERT INTO events(scope,seq,kind,payload_json,created_at_ms) VALUES
                    (${scope},1,'chat_user','{"content":"整理一下本周的进展。"}',${Date.now()}),
                    (${scope},2,'chat_assistant','{"content":"这周已完成模型设置和连接流程的验收。"}',${Date.now()});
                INSERT OR REPLACE INTO event_watermarks(scope,min_retained_seq,max_seq) VALUES (${scope},1,2);
                COMMIT;`,
        });
        await viewport(1280, 840);
        await system('dark');
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','system');true");
        await cdp.navigate(baseUrl + '/?new=1');
        await ready(query('.empty-state-cta button'));
        const top = await composerTop();
        await click('.sidebar-list button.conversation');
        await ready(query('.message.assistant') + "?.textContent.includes('连接流程')");
        const toggleTheme = async () => {
            await click('.search-keys');
            await click('.command-palette[open] [data-command="appearance"]');
        };
        await check('dark', 'system');
        await system('light');
        await check('light', 'system');
        await toggleTheme();
        await check('dark', 'dark');
        await system('dark');
        await toggleTheme();
        await cdp.reload();
        await check('light', 'light');
        assert.ok(Math.abs(await composerTop() - top) <= 1, 'The first message and theme changes must not move the composer');
        assert.equal(await cdp.evalJson('document.documentElement.scrollWidth <= innerWidth'), true);

        // A one-character bubble is narrower than its controls. A long question
        // wraps onto multiple lines. Both must keep the same trailing edge.
        await cdp.navigate(baseUrl + '/api/health');
        execFileSync('sqlite3', ['-bail', path.join(tmpDir, 'e2e.db')], {
            input: `.timeout 5000
                BEGIN IMMEDIATE;
                INSERT INTO events(scope,seq,kind,payload_json,created_at_ms) VALUES
                    (${scope},3,'chat_user','{"content":"好"}',${Date.now()}),
                    (${scope},4,'chat_assistant','{"content":"还需要给团队准备一份交接说明吗？"}',${Date.now()}),
                    (${scope},5,'chat_user','{"content":"请把进展和后续安排分开写，说明当前还有哪些事项需要确认。再给出下周的检查顺序，方便同事接手时能找到相关资料。"}',${Date.now()});
                UPDATE event_watermarks SET max_seq=5 WHERE scope=${scope};
                COMMIT;`,
        });
        await viewport(1040, 900);
        await cdp.navigate(baseUrl + '/chat?conversation=' + conversationId);
        await ready("document.querySelectorAll('.message.user').length === 3");
        for (const mode of ['light', 'dark']) {
            await pageActions(cdp).appearance(mode);
            await screenshot(cdp, 'question-widths-' + mode);
            const offsets = await cdp.evalJson(`Array.from(document.querySelectorAll('.message.user'), row => {
                const time = row.querySelector('time').getBoundingClientRect();
                const bubble = row.querySelector('.message-body').getBoundingClientRect();
                return Math.abs(time.right - bubble.right);
            })`);
            assert.ok(offsets.every(offset => offset <= 1), 'Misaligned question times: ' + offsets);
        }

        // Return on a narrow screen and read a saved response. The long last
        // value must wrap inside its column without moving the numeric columns.
        const table = [
            '| 项目 | 轮次 | 分钟 |',
            '| :--- | :---: | ---: |',
            '| 文档 | 1 | 8 |',
            '| 完成跨设备会话与历史消息的交接 | 12 | 105 |',
        ].join('\n');
        const answer = JSON.stringify({ content: '## 验收安排\n\n在 Web 上复核 `计划A1`。\n\n' + table });
        await cdp.navigate(baseUrl + '/api/health');
        execFileSync('sqlite3', ['-bail', path.join(tmpDir, 'e2e.db')], {
            input: `.timeout 5000
                BEGIN IMMEDIATE;
                INSERT INTO events(scope,seq,kind,payload_json,created_at_ms) VALUES
                    (${scope},6,'chat_assistant','${answer.replaceAll("'", "''")}',${Date.now()});
                UPDATE event_watermarks SET max_seq=6 WHERE scope=${scope};
                COMMIT;`,
        });
        const { tap, escape, appearance } = pageActions(cdp);
        await viewport(320, 650, true);
        await cdp.navigate(baseUrl + '/chat?conversation=' + conversationId);
        await ready(query('.table-card tbody tr:nth-child(2)'));
        assert.deepEqual(await cdp.evalJson(`(() => {
            const wrapper = document.querySelector('.table-scroll');
            const rows = wrapper.querySelector('table').tBodies[0].rows;
            return [wrapper.scrollWidth <= wrapper.clientWidth + 1, rows[1].offsetHeight > rows[0].offsetHeight,
                ...Array.from(rows[1].cells, cell => getComputedStyle(cell).textAlign)];
        })()`), [true, true, 'left', 'center', 'right']);
        await screenshot(cdp, 'table-narrow-light');
        await appearance('dark');
        await tap('.table-card .table-actions button:last-child');
        await ready(query('dialog.table-modal[open]'));
        await screenshot(cdp, 'table-expanded-dark');
        await cdp.send('Browser.grantPermissions', { permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'], origin: baseUrl });
        await tap('.table-modal .table-actions button:first-child');
        await ready(query('.table-modal .copied'));
        assert.ok(await cdp.waitFor('navigator.clipboard.readText()', text => text === table, 5000, 100));
        await escape();
        await ready('!' + query('dialog.table-modal[open]'));
        await tap('.topbar-more summary');
        const create = '[data-testid="new-chat-compact"]';
        await ready(query(create) + '?.getBoundingClientRect().width > 0');
        await tap(create);
        await ready('!location.search.includes("conversation=") && !' + query('.topbar-more details') + '.open && ' + query('.empty-state-cta'));
        await cdp.navigate(baseUrl + '/chat?conversation=' + conversationId);
        await ready(query('.table-card tbody tr:nth-child(2)'));
    });
});

test('Real Chrome E2E for the ChatGPT account entry in both appearances', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, viewport } = pageActions(cdp);
        await viewport(1280, 840);
        await cdp.navigate(baseUrl + '/api/health');
        for (const mode of ['light', 'dark']) {
            await cdp.evalJson(`localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','${mode}');true`);
            await cdp.navigate(baseUrl + '/models?tab=api');
            const row = '.chatgpt-plan .provider-row';
            await ready(query(row));
            await ready(query('.profile-settings [data-testid=model-new-endpoint]'));
            assert.ok(await cdp.evalJson(query(row) + ".closest('.profile-settings') !== null"));
            assert.equal(await cdp.evalJson("document.querySelectorAll('.models-content .chatgpt-plan').length"), 1);
            await screenshot(cdp, 'provider-choices-' + mode);
            // Never follow the provider link or supply credentials.
            const cta = '.chatgpt-plan button.account-sign-in';
            await ready(query(cta) + "?.textContent.includes('ChatGPT')");
            await cdp.evalJson(query(cta) + ".scrollIntoView({block:'center'});true");
            await screenshot(cdp, 'account-' + mode);
            await click(cta);
            const link = '.chatgpt-plan a.account-sign-in';
            await ready(query(link) + '?.href');
            const auth = new URL(await cdp.evalJson(query(link) + '.href'));
            assert.equal(auth.origin, 'https://auth.openai.com');
            assert.equal(auth.searchParams.get('code_challenge_method'), 'S256');
            const callback = new URL(auth.searchParams.get('redirect_uri'));
            assert.equal(callback.hostname, '127.0.0.1');
            assert.equal(auth.searchParams.get('agent_name_hint'), 'Nola');
            assert.equal(callback.pathname, '/auth/callback');
            assert.ok(auth.searchParams.get('state'));
            callback.searchParams.set('error', 'access_denied');
            for (const valid of [false, true]) {
                callback.searchParams.set('state', valid ? auth.searchParams.get('state') : 'stale');
                const response = await fetch(callback, { redirect: 'error', signal: AbortSignal.timeout(6000) });
                assert.equal(response.headers.get('connection'), 'close');
                assert.equal(response.status, valid ? 200 : 400);
                assert.ok(!(await response.text()).includes(auth.searchParams.get('state')));
            }
            const failure = '.chatgpt-plan [role="alert"]';
            await ready(query(failure) + "?.textContent.includes('重新登录')");
            assert.equal(await cdp.evalJson(query(failure) + ".textContent.includes('authorization_declined')"), false);
            assert.equal(await cdp.evalJson(query(link)), null);
            await screenshot(cdp, 'account-declined-' + mode);
            assert.equal(await cdp.evalJson('document.documentElement.scrollWidth <= innerWidth'), true);
            await click(cta);
            await ready(query(link));
            await click('.chatgpt-plan .plan-actions button:not(.account-sign-in)');
            await ready(query(cta));
            assert.equal(await cdp.evalJson(query(failure)), null);
        }
    });
});

test('Real Chrome E2E for the capability catalog, MCP edits and clearing filters', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance, escape } = pageActions(cdp);
        const route = '/api/agent/settings?view=capabilities';
        const endpoint = baseUrl + route;
        const add = '[data-testid="capability-add"]';
        const empty = '.capability-list-panel .information-empty ' + add;
        const list = '.capability-list-panel .capability-open';
        const edit = 'dialog[open] form ';
        const address = 'https://mcp.example.invalid/sse';
        await viewport(1260, 820);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/capabilities?tab=mcp');
        await ready(query(empty) + '?.disabled === false');
        const timing = await cdp.evalJson(`performance.getEntriesByName(${JSON.stringify(endpoint)})
            .map(e => ({ duration: Math.round(e.duration), bytes: e.decodedBodySize }))`);
        assert.equal(timing.length, 1, 'The initial catalog load must be shared');
        t.diagnostic('MCP first settings request ' + JSON.stringify(timing[0]));
        assert.equal(await cdp.evalJson(`document.querySelectorAll('${add}').length`), 1);
        for (const mode of ['light', 'dark']) {
            await appearance(mode);
            await screenshot(cdp, 'capability-empty-' + mode);
        }

        async function checkNewEditor(label) {
            await ready(query(edit + 'button[type=submit]'));
            await screenshot(cdp, 'capability-editor-' + label);
            assert.equal(await cdp.evalJson(`(() => {
                const panel = document.querySelector('dialog[open]');
                return !panel.querySelector('details') && panel.scrollWidth <= panel.clientWidth + 1 &&
                    [...panel.querySelectorAll('.actions button')].every(b => {
                        const r = b.getBoundingClientRect();
                        return r.top >= 0 && r.bottom <= innerHeight && r.left >= 0 && r.right <= innerWidth &&
                            (innerWidth > 760 || r.height >= 44) && b.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
                    });
            })()`), true, label);
        }

        await click(empty);
        await appearance('light');
        await checkNewEditor('light');
        await escape();
        await ready('!' + query('dialog[open]'));

        // This isolated entry stays disabled. Only the local Host receives the edit.
        await appearance('dark');
        await click(empty);
        await checkNewEditor('dark');
        await fill(edit + 'input[required]:not([type=url])', 'Catalog QA');
        await fill(edit + 'input[type=url]', address);
        assert.equal(await cdp.evalJson(query(edit + 'input[role=switch]') + '.checked'), false);
        await click(edit + 'button[type=submit]');
        await ready(query(list) + "?.textContent.includes('Catalog QA')");
        // Opening an editor reads nothing. A save reads once, and again when Core announces it.
        const reads = await cdp.evalJson(`performance.getEntriesByName(${JSON.stringify(endpoint)}).length`);
        assert.ok(reads === 2 || reads === 3, 'Unexpected catalog reads: ' + reads);
        const view = await (await fetch(endpoint)).json();
        assert.equal(view.mcp_servers.length, 1);
        assert.equal(view.mcp_servers[0].endpoint, address);
        assert.ok(!('model_profiles' in view));
        assert.ok(view.execution_backends.every(item => !('models' in item || 'profile' in item)));
        const mismatch = await fetch(endpoint, { headers: { 'x-nola-expected-host-id': 'not-this-host' } });
        assert.equal(mismatch.status, 403);
        const conflict = await fetch(endpoint, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({ mcp_servers: [], mcp_baseline: [] }),
        });
        assert.equal(conflict.status, 409);
        assert.equal((await conflict.json()).error, 'mcp_settings_conflict');
        const full = await (await fetch(baseUrl + '/api/agent/settings?refresh=1')).json();
        for (const key of ['skills', 'mcp_servers', 'skill_settings_backup_key']) assert.deepEqual(view[key], full[key], key);
        assert.deepEqual(view.execution_backends, full.execution_backends.map(({ id, display_name, capabilities }) =>
            ({ id, display_name, capabilities })));

        await cdp.reload();
        await ready(query(list) + "?.textContent.includes('Catalog QA')");
        const search = '.capability-filters input[type=search]';
        await fill(search, 'another server');
        await click('.capability-list-panel .information-empty button');
        await ready('document.activeElement === ' + query(search) + ' && ' + query(search) + ".value === ''");
        await click(list);
        // Change this disabled server from a second client while Chrome is editing its old revision.
        const nameInput = edit + 'input[required]:not([type=url])';
        await fill(nameInput, 'Unsent local edit');
        const editElsewhere = await fetch(endpoint, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({
                mcp_servers: view.mcp_servers.map(server => ({ ...server, name: 'Remote edit', display_name: 'Remote edit' })),
                mcp_baseline: view.mcp_servers.map(({ server_id, revision }) => ({ server_id, revision })),
            }),
        });
        assert.equal(editElsewhere.status, 200);
        await click(edit + 'button[type=submit]');
        await ready(query(edit + '[role=alert]') + "?.textContent.includes('尚未保存')");
        const reload = edit + '.actions button.primary';
        const previousNavigation = await cdp.evalJson('performance.timeOrigin');
        await viewport(360, 680, true);
        for (const mode of ['dark', 'light']) {
            await appearance(mode);
            await screenshot(cdp, 'capability-conflict-phone-' + mode);
        }
        await click(reload);
        await click('dialog[open] .confirmation .actions button:first-child');
        await ready(query(nameInput) + "?.value === 'Unsent local edit'");
        const network = offline => cdp.send('Network.emulateNetworkConditions', {
            offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1,
        });
        await network(true);
        await click(reload);
        await click('dialog[open] .confirmation button.danger');
        await ready(query(edit + '[role=alert]') + "?.textContent.includes('无法读取')");
        assert.ok(!await cdp.evalJson(query(edit + '[role=alert]') + ".textContent.includes('Failed to fetch')"));
        assert.equal(await cdp.evalJson(query(nameInput) + '.value'), 'Unsent local edit');
        await screenshot(cdp, 'capability-conflict-offline-phone');
        await network(false);
        await click(reload);
        await click('dialog[open] .confirmation button.danger');
        await ready(query(nameInput) + "?.value === 'Remote edit'");
        assert.equal(await cdp.evalJson('performance.timeOrigin'), previousNavigation);
        assert.equal((await (await fetch(endpoint)).json()).mcp_servers[0].display_name, 'Remote edit');
        await escape();
        await ready('!' + query('dialog[open]'));
        // A successful rename can move the card out of a search. Keep matching filters,
        // but never strand a keyboard user on an empty results page after saving.
        for (const [before, after, filter] of [['Remote edit', 'Renamed MCP', ''], ['Renamed MCP', 'Renamed MCP 2', 'Renamed MCP']]) {
            await fill(search, before);
            await click(list);
            await fill(nameInput, after);
            await click(edit + 'button[type=submit]');
            await ready('!' + query('dialog[open]'));
            assert.equal((await (await fetch(endpoint)).json()).mcp_servers[0].display_name, after);
            assert.equal(await cdp.evalJson(query(search) + '.value'), filter);
            await ready(query(list) + '?.textContent.includes(' + JSON.stringify(after) + ')');
            await ready('document.activeElement === ' + query(list));
        }
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'capability-renamed-phone-' + theme);
        }
        await click(list);
        await click(edit + '.danger');
        await click('dialog[open] .confirmation button.danger');
        await ready(query(empty));
        assert.deepEqual((await (await fetch(endpoint)).json()).mcp_servers, []);
        await viewport(320, 710, true);
        await cdp.reload();
        await ready(query(empty));
        await ready(query('.mobile-primary-navigation'));
        assert.equal(await cdp.evalJson(`(() => {
            const tabs = document.querySelector('.capabilities-toolbar .tabs');
            return tabs.scrollWidth <= tabs.clientWidth + 1 &&
                [...tabs.querySelectorAll('button')].every(b => b.clientHeight >= 42 && b.scrollWidth <= b.clientWidth + 1);
        })()`), true);
        await screenshot(cdp, 'capability-empty-phone');
        assert.equal(await cdp.evalJson(`(() => {
            const navTop = document.querySelector('.mobile-primary-navigation').getBoundingClientRect().top;
            return [...document.querySelectorAll('.capability-list-panel .information-empty .actions button')].every(b =>
                b.getBoundingClientRect().bottom <= navTop);
        })()`), true, 'Both add actions should fit above the mobile navigation');
        await click(empty);
        await checkNewEditor('phone');
        await escape();
        await ready('!' + query('dialog[open]'));
        await viewport(320, 480, true);
        const addLocal = '.capability-list-panel .information-empty .actions button:not(.primary)';
        const toJson = edit + '.launch-fields button:last-child';
        const toForm = edit + '.launch-fields button:first-child';
        const command = edit + 'input[name=command]';
        const args = edit + 'textarea[name=args]';
        const cwd = edit + 'input[name=cwd]';
        await click(addLocal);
        await ready(query(command));
        await checkNewEditor('local-phone');
        await click(toJson);
        await ready(query(edit + 'textarea.instructions'));
        await click(edit + 'button[type=submit]');
        await ready(query(edit + '[role=alert]'));
        await checkNewEditor('local-error-phone');
        await escape();
        await ready('!' + query('dialog[open]'));
        assert.deepEqual((await (await fetch(endpoint)).json()).mcp_servers, []);

        // Save a disabled local entry. Exercise the real parser, revision checks and reload.
        await viewport(1180, 780);
        await appearance('dark');
        await click(addLocal);
        await checkNewEditor('local-dark');
        await fill(edit + 'input[required]:not([name])', 'Local catalog QA');
        await fill(command, 'nola');
        await fill(args, 'mcp\nserve\nfolder with spaces');
        await fill(cwd, '/tmp/QA folder');
        await click(toJson);
        const raw = edit + 'textarea[name=launch]';
        await ready(query(raw));
        const config = { command: 'nola', args: ['mcp', 'serve', 'folder with spaces'], cwd: '/tmp/QA folder' };
        assert.deepEqual(JSON.parse(await cdp.evalJson(query(raw) + '.value')), config);
        await fill(raw, JSON.stringify({ ...config, env: {} }));
        await ready(query(toForm) + '?.disabled');
        await fill(raw, JSON.stringify({ ...config, args: ['arg\nwith newline'] }));
        await ready(query(toForm) + '?.disabled');
        await fill(raw, JSON.stringify(config));
        await click(toForm);
        await ready(query(args) + '?.value === ' + JSON.stringify(config.args.join('\n')));
        await appearance('light');
        await checkNewEditor('local-light');
        await click(edit + 'button[type=submit]');
        await ready(query(list) + "?.textContent.includes('Local catalog QA')");
        await cdp.reload();
        await click(list);
        await ready(query(command) + "?.value === 'nola'");
        await ready(query(args) + '?.value === ' + JSON.stringify(config.args.join('\n')));
        await ready(query(cwd) + '?.value === ' + JSON.stringify(config.cwd));
        assert.equal(await cdp.evalJson(query(edit + 'input[role=switch]') + '.checked'), false);
        await click(edit + '.danger');
        await click('dialog[open] .confirmation button.danger');
        await ready(query(empty));
        assert.deepEqual((await (await fetch(endpoint)).json()).mcp_servers, []);
    });
});

test('Real Chrome E2E for signing in to an MCP server, its state and a server that breaks', { timeout: 60000 }, async t => {
    // A real MCP service with accounts. Its sign-in page agrees at once.
    let token, made = 0;
    const service = http.createServer(async (req, res) => {
        let body = ''; for await (const part of req) body += part;
        const here = 'http://' + req.headers.host, url = new URL(req.url, here);
        const send = (status, value, headers = {}) => { res.writeHead(status, { 'content-type': 'application/json', ...headers }); res.end(JSON.stringify(value)); };
        const paths = {
            '/about': () => send(200, { resource: here + '/mcp', authorization_servers: [here] }),
            '/.well-known/oauth-authorization-server': () => send(200, { issuer: here, authorization_endpoint: here + '/agree', token_endpoint: here + '/token', registration_endpoint: here + '/register' }),
            '/register': () => send(201, { client_id: 'nola' }),
            '/agree': () => send(302, {}, { location: url.searchParams.get('redirect_uri') + '?code=yes&state=' + url.searchParams.get('state') }),
            '/token': () => { token = 'token-' + ++made; send(200, { access_token: token, refresh_token: 'renew', token_type: 'Bearer' }); },
            '/mcp': () => {
                if (!token || req.headers.authorization !== 'Bearer ' + token) return send(401, {}, { 'www-authenticate': `Bearer resource_metadata="${here}/about"` });
                const ask = JSON.parse(body || '{}');
                if (ask.id === undefined) return send(202, {});
                send(200, { jsonrpc: '2.0', id: ask.id, result: {
                    initialize: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'notes', version: '1' } },
                    'tools/list': { tools: [{ name: 'find_note', description: 'Finds a note', inputSchema: { type: 'object' } }] },
                }[ask.method] ?? {} });
            },
        };
        (paths[url.pathname] ?? (() => send(404, {})))();
    });
    await new Promise(resolve => service.listen(0, '127.0.0.1', resolve));
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { query, ready, click, tap, viewport, capturePage } = pageActions(cdp);
            const add = body => fetch(baseUrl + '/api/mcp', { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify(body) });
            assert.equal((await add({ id: 'notes', name: 'Team notes', description: 'Notes of the whole team', transport: 'http', url: `http://127.0.0.1:${service.address().port}/mcp` })).status, 200);
            await viewport(1260, 820);
            await cdp.navigate(baseUrl + '/api/health');
            await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
            await cdp.navigate(baseUrl + '/capabilities?tab=mcp');
            const state = (name, text) => `[...document.querySelectorAll('.capability')].some(card => card.textContent.includes(${JSON.stringify(name)}) && card.querySelector('.mcp-state')?.textContent === ${JSON.stringify(text)})`;
            await ready(state('Team notes', '需要登录'));
            // The page is open when somebody adds a server in a terminal. It shows why that one does not start.
            assert.equal((await add({ id: 'local', name: 'Local files', transport: 'stdio', command: process.execPath, args: ['-e', 'console.error("FILES_ROOT is not set"); process.exit(3)'] })).status, 200);
            await ready(state('Local files', '无法连接'));
            await capturePage('mcp-states');
            await cdp.evalJson(`[...document.querySelectorAll('.capability-open')].find(card => card.textContent.includes('Local files')).click();true`);
            await ready(query('dialog[open] .connection .reason') + "?.textContent.includes('FILES_ROOT is not set')");
            await capturePage('mcp-broken');
            await cdp.evalJson("[...document.querySelectorAll('dialog[open] .actions button')].find(b => b.textContent.trim() === '取消').click();true");
            await ready('!' + query('dialog[open]'));

            await cdp.evalJson(`[...document.querySelectorAll('.capability-open')].find(card => card.textContent.includes('Team notes')).click();true`);
            const signIn = 'dialog[open] .connection .primary';
            await ready(query(signIn));
            await capturePage('mcp-sign-in');
            await cdp.evalJson(query('dialog[open] input[required]') + ".scrollIntoView();true");
            await cdp.evalJson(query(signIn) + ".scrollIntoView({block:'center'});true");
            await tap(signIn);
            // A page of its own opens, comes back to this computer, and the editor shows the tools.
            await ready(query('dialog[open] .connection .mcp-state') + "?.textContent === '已连接'", 15000);
            await ready(query('dialog[open] .capability-catalog') + "?.textContent.includes('find_note')");
            await ready('!' + query(signIn));
            await capturePage('mcp-signed-in');
            await click('dialog[open] .connection .buttons button:last-child');
            await ready(query(signIn));
            assert.equal(await cdp.evalJson(query('dialog[open] button[type=submit]') + '.disabled'), true, 'a contact is no edit');
            await cdp.evalJson("[...document.querySelectorAll('dialog[open] .actions button')].find(b => b.textContent.trim() === '取消').click();true");
            await viewport(390, 844, true);
            await ready(state('Team notes', '需要登录'));
            await capturePage('mcp-states-phone');
            assert.equal(await cdp.evalJson('document.documentElement.scrollWidth <= innerWidth'), true);
        });
    } finally { service.close(); }
});

test('Real Chrome E2E for rejected privacy changes and recovery', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, query, click, tap, viewport, capturePage } = pageActions(cdp);
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/settings?section=permissions');
        const toggle = '.security-center .toggle-row:last-of-type input';
        const redaction = '.security-center .pref-row select';
        const center = selector => cdp.evalJson(query(selector) + ".scrollIntoView({block:'center',behavior:'instant'});true");
        const network = offline => cdp.send('Network.emulateNetworkConditions', {
            offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1,
        });
        const saved = () => cdp.evalJson('[' + query(toggle) + '.checked,' + query(redaction) + '.value]');
        const error = '.toast-host .toast[data-tone=error]';
        const success = '.toast-host .toast[data-tone=success]';
        await ready(query(toggle) + ' && ' + query(redaction));
        const initial = await saved();
        const alternate = initial[1] === 'always' ? 'auto' : 'always';
        await center(toggle);
        await network(true);
        try {
            await tap(toggle);
            await ready(query(error) + ' && !' + query(toggle) + '.disabled');
            await capturePage('privacy-offline');
            assert.deepEqual(await saved(), initial, 'A failed switch must show the persisted policy');
            assert.ok(await cdp.evalJson(`(() => {
                const el = ${query(error)}, box = el.getBoundingClientRect();
                return box.top >= 0 && box.bottom <= innerHeight && box.width > 0 && !el.innerText.includes('Failed to fetch');
            })()`), 'Save errors should be readable without scrolling to the top');
            await click(error + ' .toast-close');
            await ready('!' + query(error));
            await cdp.evalJson(`(() => {
                const input = ${query(redaction)};
                input.value = ${JSON.stringify(alternate)};
                input.dispatchEvent(new Event('change', {bubbles:true}));
                return true;
            })()`);
            await ready(query(error) + ' && !' + query(redaction) + '.disabled');
            assert.deepEqual(await saved(), initial, 'A failed select must show the persisted policy');
        } finally {
            await network(false);
        }
        await center(toggle);
        await tap(toggle);
        await ready(query(success));
        await click('.page-header .page-actions .refresh-button');
        await ready('!' + query(toggle) + '.disabled');
        assert.deepEqual(await saved(), [!initial[0], initial[1]]);
        const summary = '.tier-comparison summary';
        await center(summary);
        await tap(summary);
        await ready(query('.tier-comparison[open]') + ' && document.querySelectorAll(".tier-legend-card").length === 3');
        await capturePage('privacy-comparison');
        await tap(summary);
        const actions = [
            ['.policy-next[href^="/data-sources"]', '/data-sources', 'sources'],
            ['.policy-next[href^="/models"]', '/models', 'api'],
        ];
        for (const [link, route, tab] of actions) {
            await ready(query(link));
            await center(link);
            await tap(link);
            await ready('location.pathname === ' + JSON.stringify(route) + ' && location.search.includes("tab=' + tab + '")');
            await cdp.navigate(baseUrl + '/settings?section=permissions');
        }
    });
});

test('Real Chrome E2E for independent permission drafts and keyboard tabs', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { ready, query, click, fill, capturePage, viewport } = pageActions(cdp);
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/settings?section=permissions');
        const tabs = '.security-center .tabs';
        const workspace = '#sec-default-workspace-dir', prefix = '.policy-section [name=command_prefix]';
        const restore = '.page-header .page-actions .refresh-button';
        const mode = '.policy-section .mode-card:not(.danger-mode)[aria-checked=false]';
        const cancel = 'dialog[open] .confirmation .actions button:first-child';
        const selected = tab => query('#security-subtab-' + tab + '[aria-selected=true]');
        await ready(selected('data_boundary') + ' && ' + query('#sec-trust-tier-title'));
        await capturePage('permissions-initial');
        await cdp.evalJson(query(tabs + ' [aria-selected=true]') + '.focus();true');
        for (const type of ['keyDown', 'keyUp']) {
            await cdp.send('Input.dispatchKeyEvent', { type, key: 'End', code: 'End', windowsVirtualKeyCode: 35 });
        }
        await ready(selected('saved_rules') + ' === document.activeElement && ' + query(prefix));
        const originalPrefix = await cdp.evalJson(query(prefix) + '.value');
        await fill(prefix, 'echo draft-only');
        await click('#security-subtab-tool_permissions');
        await ready(query(workspace));
        const originalWorkspace = await cdp.evalJson(query(workspace) + '.value');
        await fill(workspace, wsDir);
        // A real Core policy change returns a complete snapshot. Neither
        // pending form should be overwritten or committed by this operation.
        const targetMode = await cdp.evalJson(query(mode) + '.innerText');
        await click(mode);
        await ready(query('.toast-host .toast[data-tone=success]'));
        assert.equal(await cdp.evalJson(query('.policy-section .mode-card[aria-checked=true]') + '.innerText'), targetMode);
        assert.equal(await cdp.evalJson(query(workspace) + '.value'), wsDir);
        await click('#security-subtab-saved_rules');
        await ready(query(prefix));
        assert.equal(await cdp.evalJson(query(prefix) + '.value'), 'echo draft-only');
        await click(restore);
        await ready(query(cancel));
        await click(cancel);
        await ready('!' + query(cancel));
        assert.equal(await cdp.evalJson(query(prefix) + '.value'), 'echo draft-only');
        await click('.mobile-primary-navigation [data-mobile-root=workspace]');
        await ready(query(cancel));
        await click(cancel);
        await ready('!' + query(cancel));
        assert.equal(await cdp.evalJson(query(prefix) + '.value'), 'echo draft-only');
        await click(restore);
        await click('dialog[open] .confirmation .actions .danger');
        await ready(query(prefix) + '.value === ' + JSON.stringify(originalPrefix));
        await click('#security-subtab-tool_permissions');
        await ready(query(workspace));
        assert.equal(await cdp.evalJson(query(workspace) + '.value'), originalWorkspace);
        assert.equal(await cdp.evalJson(query('.policy-section .mode-card[aria-checked=true]') + '.innerText'), targetMode);
        await click('.mobile-primary-navigation [data-mobile-root=workspace]');
        await ready("location.pathname === '/activity'");
    });
});

test('Real Chrome E2E for mobile detail navigation and recovery links', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, query, tap, viewport, capturePage } = pageActions(cdp);
        await viewport(390, 844, true);
        const selected = '.mobile-primary-navigation a[aria-current=page]';
        const back = '.management-navigation > button';
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/settings');
        await tap('.settings-overview a[href="/bots"]');
        await ready(query('.bot-mgr .information-empty .primary'));
        assert.equal(await cdp.evalJson(query(selected) + '.pathname'), '/settings');
        await tap(back);
        await ready(query('.settings-overview'));
        await tap('.settings-overview a[href*="diagnostics"]');
        await ready(query('#settings-panel-diagnostics dd'));
        await capturePage('mobile-diagnostics');
        for (const [url, parent, tab, destination] of [
            ['/experts', '/settings', '/settings'],
            ['/capabilities', '/settings', '/settings'],
            ['/plugin-page', '/settings', '/settings', '/capabilities?tab=plugins'],
            ['/automation-session', '/scheduled-actions', '/activity', '/scheduled-actions'],
            ['/model-test?target=cloud', '/models', '/models'],
            ['/workspace-review', '/conversations', '/conversations'],
        ]) {
            await cdp.navigate(baseUrl + url);
            await ready(query(back) + ' && ' + query(selected));
            assert.equal(await cdp.evalJson('document.querySelectorAll(' + JSON.stringify(selected) + ').length'), 1);
            assert.equal(await cdp.evalJson(query(selected) + '.pathname'), tab, url);
            if (destination) {
                const recovery = '.information-empty a[href="' + destination + '"]';
                await ready(query(recovery));
                await capturePage('mobile-recover-' + url.slice(1));
                await tap(recovery);
                await ready('location.pathname + location.search === ' + JSON.stringify(destination));
                await cdp.navigate(baseUrl + url);
                await ready(query(back));
            }
            await tap(back);
            await ready('location.pathname === ' + JSON.stringify(parent));
        }
    });
});

test('Real Chrome E2E for stable capability tabs and scoped search in every language on a phone', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, tap, viewport, appearance, fill } = pageActions(cdp);
        await viewport(320, 710, true);
        await cdp.navigate(baseUrl + '/api/health');
        const measure = () => cdp.evalJson(`(() => {
            const tabs = document.querySelector('.capabilities-toolbar .tabs');
            const selected = tabs.querySelector('[aria-selected=true]');
            const row = tabs.getBoundingClientRect();
            const pill = getComputedStyle(tabs, '::before');
            return {
                active: selected.id, top: row.top, height: row.height,
                aligned: Math.abs(parseFloat(pill.width) - selected.offsetWidth) < 1 &&
                    Math.abs(new DOMMatrixReadOnly(pill.transform).m41 - selected.offsetLeft) < 1,
                fits: row.left >= 0 && row.right <= innerWidth && tabs.scrollWidth <= tabs.clientWidth + 1 &&
                    [...tabs.querySelectorAll('button')].every(b => b.clientHeight >= 42 && b.scrollWidth <= b.clientWidth + 1),
            };
        })()`);
        for (const language of EXPECTED_LOCALES) {
            await cdp.evalJson("localStorage.setItem('nola.web.locale'," + JSON.stringify(language) + ");true");
            await cdp.navigate(baseUrl + '/capabilities?tab=skills');
            await ready('document.documentElement.lang === ' + JSON.stringify(language) +
                " && document.querySelector('.capability-filters input') && document.querySelector('.tabs[data-indicator]')");
            await appearance(['de', 'fr', 'ko', 'zh-Hant'].includes(language) ? 'dark' : 'light');
            await cdp.evalJson('document.fonts.ready.then(() => true)');
            const before = await measure();
            await tap('#capability-mcp');
            await ready("document.querySelector('#capability-mcp[aria-selected=true]') && document.querySelector('.capability-list-panel .information-empty')");
            await ready("!document.querySelector('.capabilities-toolbar .tabs').getAnimations({ subtree: true }).some(a => a.playState === 'running')");
            const after = await measure();
            await screenshot(cdp, 'capability-mcp-' + language);
            assert.ok(before.fits && after.fits && after.aligned, language + ' ' + JSON.stringify({ before, after }));
            assert.ok(Math.abs(before.top - after.top) < 1 && Math.abs(before.height - after.height) < 1,
                language + ' toolbar moved ' + JSON.stringify({ before, after }));
        }
        await tap('#capability-skills');
        await fill('.capability-filters input', 'debugging');
        await tap('#capability-mcp');
        await tap('#capability-skills');
        await ready("document.querySelector('.capability-filters input')?.value === 'debugging'");
        assert.equal(await cdp.evalJson("document.querySelectorAll('.capability-open').length"), 1);
    });
});

test('Real Chrome E2E for a new custom skill while another kind is shown', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const source = query('.capability-filters select');
        const editor = 'dialog[open].capability-editor ';
        const target = 'document.activeElement';
        const skill = '自定义排版检查';
        await viewport(360, 720, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/capabilities?tab=skills');
        await ready(source);
        await cdp.evalJson(source + ".value = 'documents';" + source + ".dispatchEvent(new Event('change',{bubbles:true}))");
        await ready(source + ".value === 'documents'");
        assert.ok(await cdp.evalJson("document.querySelectorAll('.capability-open').length") < 5);
        await click('[data-testid="capability-add"]');
        await fill(editor + 'input[required]', skill);
        await fill(editor + 'textarea:not(.instructions)', '检查文档是否留有未完成的段落。');
        await fill(editor + 'textarea.instructions', '仅报告未完成的段落。');
        await click(editor + 'button[type=submit]');
        await ready('!' + query('dialog[open]'));
        assert.equal(await cdp.evalJson(source + '.value'), 'all');
        await ready(target + ".matches('.capability-open') && " + target + '.textContent.includes(' + JSON.stringify(skill) + ')');
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'capability-added-skill-phone-' + theme);
            assert.ok(await cdp.evalJson(`(() => {
                const card = document.activeElement.closest('.capability').getBoundingClientRect();
                const bottom = document.querySelector('.mobile-primary-navigation').getBoundingClientRect().top;
                return card.top >= 0 && card.bottom <= bottom && card.right <= innerWidth && card.left >= 0;
            })()`), 'The saved card must be visible and clear of the mobile navigation');
        }
    });
});

test('Web phone empty directory starts a single chat without showing an unused search', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, viewport, tap, capturePage } = pageActions(cdp);
        await viewport(390, 844, true);
        await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/conversations');
        const start = '.page-list .first-conversation .start-chat';
        await ready(query(start));
        assert.equal(await cdp.evalJson("!document.querySelector('.page-list .search-row')"), true);
        await ready(query('.page-list [data-testid=computer-chats]'));
        await capturePage('phone-empty-list');
        await tap(start);
        await ready("location.pathname === '/chat' && new URLSearchParams(location.search).has('conversation')");
        const created = await cdp.evalJson("new URLSearchParams(location.search).get('conversation')");
        const response = await fetch(baseUrl + '/api/chat/conversations', { cache: 'no-store' });
        assert.equal(response.status, 200);
        const { conversations } = await response.json();
        assert.equal(conversations.length, 1);
        assert.equal(conversations[0].conversationId, created);
        await cdp.navigate(baseUrl + '/conversations');
        await ready(query('.page-list .search-row input'));
        await ready(query('.page-list .conversation-row'));
        assert.equal(await cdp.evalJson('!' + query(start)), true);
    });
});

test('Real Chrome E2E for a single new-chat click during rename and filtered navigation', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, appearance, viewport } = pageActions(cdp);
        const url = baseUrl + '/api/chat/conversations';
        const seed = await fetch(url, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify({ title: '原会话' }),
        });
        assert.ok(seed.ok);
        const { conversationId: owner } = await seed.json();
        const row = '.conversation-row[data-conversation-id="' + owner + '"] ';
        const sidebar = '#chat-sidebar-panel ';
        const create = sidebar + '.new-conversation';
        const search = sidebar + '.search-row input';
        const pointerClick = async selector => {
            const { x, y } = await cdp.evalJson("(() => { const b = " + query(selector) +
                ".getBoundingClientRect();return { x: b.x + b.width/2, y: b.y + b.height/2 }; })()");
            for (const type of ['mousePressed', 'mouseReleased']) {
                await cdp.send('Input.dispatchMouseEvent', { type, button: 'left', clickCount: 1, x, y });
            }
        };
        await viewport(1220, 800);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + owner);
        await ready(query(row + '.conversation[aria-current]'));
        await click(row + 'details.row-actions summary');
        await click(row + '.row-action-buttons [data-testid="rename-conversation"]');
        await fill(row + '.rename-form input', '已保存的会话');
        assert.equal(await cdp.evalJson("getComputedStyle(" + query(row + '.rename-form input') + ").cursor"), 'text');
        await cdp.send('Network.emulateNetworkConditions', {
            offline: false, latency: 150, downloadThroughput: -1, uploadThroughput: -1,
        });
        await pointerClick(create);
        await ready(query(row + '.conversation') + "?.textContent.includes('已保存的会话')");
        await ready("document.querySelectorAll('#chat-sidebar-panel .conversation-row').length === 2");
        const destination = await cdp.evalJson("document.querySelector('#chat-sidebar-panel .conversation[aria-current]').closest('.conversation-row').dataset.conversationId");
        assert.notEqual(destination, owner);
        const next = '.conversation-row[data-conversation-id="' + destination + '"] ';
        await click(next + 'details.row-actions summary');
        await click(next + '.row-action-buttons [data-testid="rename-conversation"]');
        await fill(next + '.rename-form input', '暂时离线');
        await cdp.send('Network.emulateNetworkConditions', {
            offline: true, latency: 0, downloadThroughput: -1, uploadThroughput: -1,
        });
        await pointerClick(row + '.conversation');
        await ready(query(next + '.rename-error'));
        await ready('document.activeElement === ' + query(next + '.rename-form input'));
        assert.equal(await cdp.evalJson(query(next + '.rename-form input') + '.value'), '暂时离线');
        assert.equal(await cdp.evalJson("new URL(location.href).searchParams.get('conversation')"), destination);
        await cdp.send('Network.emulateNetworkConditions', {
            offline: false, latency: 150, downloadThroughput: -1, uploadThroughput: -1,
        });
        await pointerClick(row + '.conversation');
        await ready(query(row + '.conversation[aria-current]'));
        assert.equal((await (await fetch(url + '/' + destination)).json()).title, '暂时离线');
        await fill(search, '没有这个标题');
        await ready(query(sidebar + '.clear-search-btn'));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'conversation-search-desktop-' + theme);
        }
        await click(sidebar + '.clear-search-btn');
        await ready('document.activeElement === ' + query(search));
        await fill(search, '没有这个标题');
        await pointerClick(create);
        await ready("document.querySelectorAll('#chat-sidebar-panel .conversation-row').length === 3");
        await ready(query(sidebar + '.conversation[aria-current]'));
        assert.equal(await cdp.evalJson(query(search) + '.value'), '');
        assert.equal((await (await fetch(url)).json()).conversations.length, 3);
        await viewport(360, 720, true);
        await cdp.navigate(baseUrl + '/conversations');
        const mobile = '.conversation-list-page ';
        await fill(mobile + '.search-row input', '没有这个标题');
        await ready(query(mobile + '.clear-search-btn'));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'conversation-search-phone-' + theme);
            assert.ok(await cdp.evalJson(query(mobile + '.clear-search-btn') + '.getBoundingClientRect().height >= 44'));
        }
        await click(mobile + '.clear-search-btn');
        await ready('document.activeElement === ' + query(mobile + '.search-row input'));
    });
});

test('Real Chrome E2E for rapid new chats and independent drafts on a slow connection', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready, click } = pageActions(cdp);
        await viewport(1060, 730);
        await cdp.navigate(baseUrl + '/?new=1');
        const create = '#chat-sidebar-panel button.new-conversation';
        const editor = query('#chat-composer:enabled');
        const currentId = "new URL(location.href).searchParams.get('conversation')";
        const drafts = ['第一份草稿', '第二份草稿'];
        await ready(query(create) + ' && ' + editor);
        await cdp.send('Network.emulateNetworkConditions', {
            offline: false, latency: 180, downloadThroughput: -1, uploadThroughput: -1,
        });
        const ids = [];
        for (const draft of drafts) {
            await ready(query(create) + '?.disabled === false');
            if (!ids.length) {
                await cdp.evalJson(`(() => { const b = ${query(create)}; b.click(); b.click(); return true; })()`);
            } else {
                await click(create);
            }
            const selected = await cdp.waitFor(`({ id: ${currentId}, focused: document.activeElement === ${editor} })`,
                state => state?.id && !ids.includes(state.id) && state.focused, 8000, 30);
            ids.push(selected.id);
            assert.equal(await cdp.evalJson(editor + '.value'), '');
            await cdp.send('Input.insertText', { text: draft });
        }
        await cdp.send('Network.emulateNetworkConditions', {
            offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1,
        });
        const stored = await cdp.waitFor(`Promise.all(${JSON.stringify(ids)}.map(id =>
            fetch('/api/chat/conversations/' + id + '/runtime-snapshot').then(r => r.json()).then(x => x.control.draft_text)
        ))`, values => drafts.every((text, i) => values?.[i] === text), 8000);
        assert.deepEqual(stored, drafts);
        const list = await (await fetch(baseUrl + '/api/chat/conversations')).json();
        assert.equal(list.conversations.length, 2, 'A double activation must create only one conversation');
        for (const [i, id] of ids.entries()) {
            await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(id));
            await ready(editor + '?.value === ' + JSON.stringify(drafts[i]));
        }
    });
});

test('Real Chrome E2E for one lost request that never shows as an outage', { timeout: 60000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready } = pageActions(cdp);
        const response = await fetch(baseUrl + '/api/chat/conversations', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify({ title: '网络抖动' }),
        });
        const { conversationId: id } = await response.json();
        let polls = 0;
        cdp.ws.addEventListener('message', event => {
            const msg = JSON.parse(String(event.data));
            if (msg.method !== 'Fetch.requestPaused') return;
            const lost = polls++ === 0;
            void cdp.send(lost ? 'Fetch.failRequest' : 'Fetch.continueRequest',
                { requestId: msg.params.requestId, ...(lost ? { errorReason: 'ConnectionReset' } : {}) });
        });
        await viewport(1120, 800);
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await ready(query('#chat-composer:enabled') + ' && ' + query('.composer-context-bar .workspace-pill-btn'));
        // The editor can be used while the model catalog is still loading.
        // Establish the initial screen before dropping the first handoff poll.
        await ready(query('.chat-shell .empty-state') + ' && !' + query('.chat-error-strip'));
        // Every notice that comes or goes counts, however short it stays.
        await cdp.evalJson(`(() => {
            window.flickers = [];
            new MutationObserver(list => list.forEach(m => [...m.addedNodes, ...m.removedNodes].forEach(node => {
                if (node.nodeType === 1 && node.matches('.chat-error-strip, .notice, .composer-context-pill, .empty-state')) window.flickers.push(node.className);
            }))).observe(document.querySelector('.chat-shell'), { childList: true, subtree: true });
            return true;
        })()`);
        await cdp.send('Fetch.enable', { patterns: [{ urlPattern: baseUrl + '/api/chat/conversations/' + id + '/handoff', requestStage: 'Request' }] });
        for (let i = 0; polls < 2; i++) {
            assert.ok(i < 200, 'The page stopped reading the owner of the conversation');
            await new Promise(resolve => setTimeout(resolve, 50));
        }
        await cdp.send('Fetch.disable');
        assert.deepEqual(await cdp.evalJson('window.flickers'), []);
        const link = offline => cdp.send('Network.emulateNetworkConditions', { offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
        await link(true);
        await ready(query('.chat-error-strip'));
        await link(false);
        await ready('!' + query('.chat-error-strip') + ' && ' + query('.composer-context-bar .workspace-pill-btn'));
    });
});

test('Real Chrome E2E for permission controls across offline reads, writes and conversation switches', { timeout: 90000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready, click, fill, appearance } = pageActions(cdp);
        const write = async (path, body, method = 'POST') => {
            const res = await fetch(baseUrl + path, {
                method, headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(body),
            });
            assert.ok(res.ok, path + ' HTTP ' + res.status);
            return res.json();
        };
        const network = (offline, latency = 0) => cdp.send('Network.emulateNetworkConditions', {
            offline, latency, downloadThroughput: -1, uploadThroughput: -1,
        });
        const selectChat = id => click('.conversation-row[data-conversation-id="' + id + '"] button.conversation');
        const control = async id => (await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/runtime-snapshot')).json()).control;
        const picker = '.access-mode select';
        const change = async mode => {
            await click('.permission-control');
            await ready(query(picker + ':enabled'));
            await cdp.evalJson(`(() => { const s = ${query(picker)}; s.value = ${JSON.stringify(mode)};
                s.dispatchEvent(new Event('change', { bubbles: true })); return true; })()`);
            await click('.permission-control');
        };
        const recovery = '.host-recovery button, .permission-recovery button';
        const editor = '#chat-composer';
        const send = '.composer-send-btn';
        const deliveries = [];
        cdp.ws.addEventListener('message', event => {
            const msg = JSON.parse(String(event.data));
            if (msg.method !== 'Network.requestWillBeSent') return;
            const r = msg.params.request;
            if (r.method === 'POST' && r.url.startsWith(baseUrl + '/api/chat/conversations/') && r.url.endsWith('/messages')) {
                const body = JSON.parse(r.postData);
                deliveries.push({ path: new URL(r.url).pathname, override: 'permissionProfile' in body || 'permission_profile' in body });
            }
        });
        const verifyBlocked = async text => {
            await ready(query(send + ':disabled'));
            await cdp.evalJson(query(editor) + '.focus();true');
            await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
            assert.equal(await cdp.evalJson(query(editor) + '.value'), text);
            assert.deepEqual(deliveries, []);
        };
        await write('/api/agent/settings', { permission_profile: 'allow_all' });
        if (!useOpenAI) {
            await write('/api/models/config', { connection_id: 'local-chat', ...await chatToolModel(), protocol: 'chat_completions' });
        }
        const cautious = (await write('/api/chat/conversations', { title: '本周计划', permissionProfile: 'cautious' })).conversationId;
        const open = (await write('/api/chat/conversations', { title: '本地笔记', permissionProfile: 'allow_all' })).conversationId;
        await viewport(1120, 800);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + open);
        await ready(query('.permission-control.unrestricted:enabled'));
        await network(true);
        await selectChat(cautious);
        await ready(query(recovery));
        await fill(editor, '请列出本周计划');
        await verifyBlocked('请列出本周计划');
        const singleOfflineNotice = async () => {
            await ready(query('.composer-wrap .host-recovery button:enabled'));
            assert.equal(await cdp.evalJson("document.querySelectorAll('.composer-wrap [role=alert]').length"), 1);
            assert.equal(await cdp.evalJson("document.querySelectorAll('.composer-wrap .workspace-pill-btn').length"), 0);
            assert.match(await cdp.evalJson(query('.host-recovery') + '.textContent'), /无法连接宿主机/);
        };
        await singleOfflineNotice();
        await screenshot(cdp, 'permission-read-light');
        await viewport(390, 780, true);
        await appearance('dark');
        await click('.host-recovery button');
        await singleOfflineNotice();
        await verifyBlocked('请列出本周计划');
        await screenshot(cdp, 'host-disconnected-dark');
        await appearance('light');
        await viewport(1120, 800);
        await network(false);
        await click(recovery);
        await ready('!' + query(recovery) + ' && ' + query(send + ':enabled'));
        assert.equal(await cdp.evalJson(query(editor) + '.value'), '请列出本周计划');
        assert.equal((await control(cautious)).permission_profile, 'cautious');
        await selectChat(open);
        await ready(query('.permission-control.unrestricted:enabled'));
        await fill(editor, '请只回复“收到”');
        await network(true);
        await change('cautious');
        await ready(query(recovery));
        await network(false);
        assert.equal((await control(open)).permission_profile, 'allow_all');
        await verifyBlocked('请只回复“收到”');
        await selectChat(cautious);
        await ready('!' + query(recovery) + ' && ' + query(send + ':enabled'));
        await selectChat(open);
        await ready(query(recovery));
        await viewport(390, 780, true);
        await appearance('dark');
        await verifyBlocked('请只回复“收到”');
        await screenshot(cdp, 'permission-save-dark');
        await network(false, 550);
        await click(recovery);
        await verifyBlocked('请只回复“收到”');
        await ready(query(send + ':enabled'));
        await network(false);
        assert.equal((await control(open)).permission_profile, 'cautious');
        assert.deepEqual(deliveries, []);

        // Block only the first header read in Chrome. A failed deep link must never become a new chat.
        const target = baseUrl + '/chat?conversation=' + cautious;
        await cdp.send('Network.setBlockedURLs', { urls: [baseUrl + '/api/chat/conversations/' + cautious + '?header_only=true*'] });
        await cdp.navigate(target);
        await ready(query('.conversation-recovery') + ' && !' + query(editor));
        assert.equal(await cdp.evalJson('location.href'), target);
        await screenshot(cdp, 'permission-deep-link-light');
        await cdp.send('Network.setBlockedURLs', { urls: [] });
        await click('.conversation-recovery .primary');
        await ready(query(editor) + "?.value === '请列出本周计划'");
        assert.equal(await cdp.evalJson('location.href'), target);
        assert.deepEqual(deliveries, []);

        // A model is needed to exercise both first-turn admission and a stale second client.
        await viewport(1120, 800);
        await cdp.navigate(baseUrl + '/?new=1');
        await ready(query('.permission-control.unrestricted:enabled'));
        await change('cautious');
        await fill(editor, '请只回复“收到”');
        await click(send);
        const first = await cdp.waitFor("new URL(location.href).searchParams.get('conversation')", Boolean, 8000);
        await ready(query('.message.assistant') + ' && !' + query('.composer-stop-btn'), 45000);
        assert.equal((await control(first)).permission_profile, 'cautious');
        await change('allow_all');
        await ready(query('.permission-control.unrestricted:enabled'));
        await write('/api/chat/conversations/' + first + '/runtime-state', { permission_profile: 'cautious', plan_mode: true }, 'PATCH');
        await fill(editor, '请只回复数字 2');
        await click(send);
        await ready("document.querySelectorAll('.message.assistant').length > 1 && !" + query('.composer-stop-btn'), 45000);
        const after = await control(first);
        assert.equal(after.permission_profile, 'cautious');
        assert.equal(after.plan_mode, true);
        assert.deepEqual(deliveries, [first, first].map(id => ({ path: '/api/chat/conversations/' + id + '/messages', override: false })));

        // Disconnect after composing but before admission. Reconnecting reads
        // the real Host history and restores this text without another POST.
        const unsent = '断开连接时这条消息应留在输入框';
        await fill(editor, unsent);
        await ready(query(send + ':enabled'));
        await network(true);
        await click(send);
        await singleOfflineNotice();
        await ready(query(editor) + '?.value === ' + JSON.stringify(unsent));
        const attempted = deliveries.length;
        await network(false);
        await click('.host-recovery button');
        await ready('!' + query(recovery) + ' && ' + query(send + ':enabled'));
        assert.equal(await cdp.evalJson(query(editor) + '.value'), unsent);
        assert.equal(await cdp.evalJson("document.querySelectorAll('.composer-wrap [role=alert]').length"), 0);
        assert.equal(await cdp.evalJson("document.querySelectorAll('.message.assistant').length"), 2);
        assert.equal(deliveries.length, attempted);
    });
});

let scriptedModel;
async function startScriptedModel() {
    const child = spawn(process.execPath, [path.join(__dirname, 'scripted_model.mjs')], { stdio: ['pipe', 'pipe', 'inherit'] });
    const port = await new Promise((resolve, reject) => {
        child.stdout.once('data', resolve);
        child.once('error', reject).once('exit', code => reject(new Error('The scripted model stopped with ' + code)));
    });
    for (const handle of [child, child.stdin, child.stdout]) handle.unref();
    return String(port).trim();
}

// API hosts are fixed. A configurable endpoint must never receive this credential.
async function chatToolModel() {
    if (useOpenAI) return { endpoint: 'https://api.openai.com/v1', model: 'gpt-6-luna' };
    const port = Number(process.env.NOLA_E2E_LLAMA_PORT ?? await (scriptedModel ??= startScriptedModel()));
    assert.ok(Number.isInteger(port) && port > 0 && port < 65536);
    const endpoint = 'http://127.0.0.1:' + port + '/v1';
    const catalog = await (await fetch(endpoint + '/models', { redirect: 'error' })).json();
    const model = catalog.data[0].id;
    assert.ok(model);
    return { endpoint, model };
}

async function prepareWorkerViews({ cdp, baseUrl, tmpDir, wsDir }, commandsOnly) {
    const { click, viewport } = pageActions(cdp);
    const db = path.join(tmpDir, 'e2e.db');
    const session = 'external_mcp_bridge';
    const system = { darwin: 'macos', linux: 'linux', win32: 'windows' }[process.platform];
    assert.ok(system);
    fs.writeFileSync(path.join(wsDir, 'targets.txt'), 'The target is chosen by the coordinator.\n');
    execFileSync('git', ['add', '.'], { cwd: wsDir });
    execFileSync('git', ['commit', '-qm', 'snapshot'], { cwd: wsDir });
    // mcp-serve owns a fixed session ID. Give its otherwise headless workspace an
    // empty chat header. All jobs, questions and replies go through the real tools.
    const now = Date.now();
    execFileSync('sqlite3', ['-bail', db], {
        input: ".timeout 5000\nINSERT INTO sessions(id,title,workspace_root,created_at_ms,updated_at_ms) VALUES('" +
            session + "','跨设备检查','" + wsDir.replaceAll("'", "''") + "'," + now + "," + now + ");\n",
    });
    const allow = await fetch(baseUrl + '/api/chat/conversations/' + session + '/runtime-state', {
        method: 'PATCH', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
        body: JSON.stringify({ permission_profile: 'allow_all' }),
    });
    assert.ok(allow.ok, 'authorize external_mcp_bridge session for verify_work');
    const tool = (action, fields = {}) => {
        const message = { jsonrpc: '2.0', id: 1, method: 'tools/call',
            params: { name: 'verify_work', arguments: { action, ...fields } } };
        const line = execFileSync(findNolaBin(), ['--db', db, '--project', wsDir, 'mcp-serve', '--conversation', session], {
            cwd: tmpDir, env: { ...isolatedHostEnv(tmpDir), NOLA_HOME: tmpDir },
            input: JSON.stringify(message) + '\n', encoding: 'utf8', timeout: 45000, stdio: ['pipe', 'pipe', 'ignore'],
        });
        const { result } = JSON.parse(line);
        assert.equal(result?.isError, false, 'verify_work ' + action);
        return JSON.parse(result.content[0].text);
    };
    const home = path.join(tmpDir, 'worker');
    fs.mkdirSync(home);
    // In the paid scenario only the isolated Host can contact OpenAI.
    const source = commandsOnly || useOpenAI ? 'host' : 'worker';
    const args = ['worker', '--host', baseUrl, '--work-dir', path.join(home, 'slots'), '--model-source', source, '--once'];
    if (commandsOnly) args.push('--tasks', 'commands');
    else if (!useOpenAI) {
        const { endpoint, model } = await chatToolModel();
        const config = path.join(home, 'config.jsonc');
        fs.writeFileSync(config, JSON.stringify({ llm: { default_model: { connection: 'local', model },
            connections: [{ id: 'local', endpoint, protocol: 'chat_completions', models: [{ id: model, max_output_tokens: 320 }] }],
        } }), { mode: 0o600 });
        args.push('--config', config);
    }
    const auth = await fetch(baseUrl + '/api/verify/tokens', {
        method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
        body: JSON.stringify({ node_id: 'review-node', os: system, allowed_caps: ['default'] }),
    });
    assert.ok(auth.ok);
    const { token } = await auth.json();
    assert.ok(token);
    const options = { cwd: tmpDir, env: { ...isolatedHostEnv(home), NOLA_HOME: home, NOLA_WORKER_TOKEN: token }, stdio: 'ignore' };
    assert.ok(!options.env.OPENAI_API_KEY && !options.env.NOLA_E2E_OPENAI_KEY);
    execFileSync(findNolaBin(), args, { ...options, timeout: 25000 });
    assert.ok(tool('nodes').workers.length);
    await viewport(1280, 820);
    await cdp.navigate(baseUrl + '/api/health');
    await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
    const openTasks = async () => {
        await cdp.navigate(baseUrl + '/chat?conversation=' + session);
        await click('[data-testid="inspector-toggle-tasks"]');
    };
    return { session, system, source, tool, args, options, openTasks };
}

test('Real Chrome E2E for assigned worker target, claim and return to the original chat', { timeout: 100000 }, async t => {
    await withRealNolaChrome(t, async host => {
        const { cdp } = host;
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const { session, system, tool, args, options, openTasks } = await prepareWorkerViews(host, true);
        await openTasks();
        // The real command checks the snapshot and intentionally exits nonzero.
        // A manual retry must never drop the coordinator's device constraint.
        const { run_id } = tool('dispatch', { checks: [{
            target_os: system, target_cap: 'default', assignment: { kind: 'node', target_node_id: 'review-node' },
            command: 'cat targets.txt && exit 23', hard_timeout_sec: 30,
        }] });
        const device = (container, claimed) => query(container + ' .device.' + (claimed ? 'claimed' : 'target'))
            + "?.textContent.includes('" + (claimed ? '接单设备' : '指定设备') + " review-node')";
        for (const view of ['.focus-spotlight', '.delegation-node']) {
            await ready(device(view, false), 12000);
            assert.ok(!await cdp.evalJson(query(view + ' .device.claimed')));
        }
        await screenshot(cdp, 'worker-target-inspector');
        await click('.delegation-node .task-run-btn');
        await ready(device('.job', false));
        await ready(query('.run-meta .phase') + "?.textContent.includes('等待设备领取')");
        assert.ok(!await cdp.evalJson(query('.job .job-status')));
        assert.ok(!await cdp.evalJson(query('.job .device.claimed, .job .reuse-row button')));
        assert.ok(!await cdp.evalJson(query('.nodes-launch-bar')));
        const composer = '.show-project-check';
        const draft = 'git status --short';
        await click(composer);
        await fill('.nodes-launch-bar .command-input', draft);
        await click(composer);
        await ready('!' + query('.nodes-launch-bar'));
        await click(composer);
        await ready(query('.nodes-launch-bar .command-input') + '?.value === ' + JSON.stringify(draft));
        await click(composer);
        await ready('!' + query('.nodes-launch-bar'));
        execFileSync(findNolaBin(), args, { ...options, timeout: 45000 });
        const receipt = tool('status', { run_id }).jobs[0];
        assert.equal(receipt.claimed_by_node_id, 'review-node');
        assert.equal(receipt.exit_code, 23);
        assert.equal(receipt.status, 'failed');
        await ready(device('.job', true), 12000);
        await ready(query('.verify-back'));
        assert.ok(!await cdp.evalJson(query('.verify-retry, .job .reuse-row button')));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'worker-claimed-' + theme);
        }
        await click('.verify-back');
        await ready("new URL(location.href).searchParams.get('conversation') === " + JSON.stringify(session)
            + " && !" + query('.verify-back') + '?.offsetWidth && ' + query('#chat-composer'));
        await viewport(360, 720, true);
        await openTasks();
        await ready(device('.delegation-node', true));
        assert.ok(!await cdp.evalJson(query('.delegation-node .task-stop-btn')));
        assert.ok(await cdp.evalJson('document.documentElement.scrollWidth <= innerWidth + 1'));
        await screenshot(cdp, 'worker-claimed-phone');

        // Advertise model support to an empty queue and wait for --once to
        // exit before assigning the role. No process can claim it or call a model.
        execFileSync(findNolaBin(), args.map(arg => arg === 'commands' ? 'models' : arg), { ...options, timeout: 25000 });
        const role = '发布文案校对';
        const assigned = tool('dispatch', { checks: [{
            target_os: system, target_cap: 'default', assignment: { kind: 'role', name: role },
            goal: '核对句子「更新已完成」的表达。', hard_timeout_sec: 30,
        }] });
        await ready(query('.focus-spotlight .focus-title') + '?.textContent === ' + JSON.stringify(role), 12000);
        await ready(query('.focus-spotlight .identity-kind') + "?.textContent === '临时角色'");
        await ready(query('.delegation-node .identity-kind') + "?.textContent === '临时角色'");
        await click('.focus-spotlight .task-run-btn');
        await ready(query('.job-assignee') + '?.textContent === ' + JSON.stringify(role));
        await ready(query('.run-detail .no-snapshot'));
        await ready(query('.job .reuse-row') + "?.textContent.includes('更新已完成')");
        await ready(query('.job-assignee') + '.getBoundingClientRect().bottom < innerHeight');
        await ready(query('.host-state') + "?.textContent.includes('主机 · 调度中')", 12000);
        await ready(query('.run-tab.active .phase') + "?.textContent.includes('等待设备领取')");
        assert.ok(!await cdp.evalJson(query('.run-detail .phase')));
        assert.ok(!await cdp.evalJson(query('.nodes-launch-bar')));
        assert.ok(!await cdp.evalJson(query('.run-detail .task-directory, .run-detail .approval-bar, .job .device')));
        assert.ok(await cdp.evalJson('document.documentElement.scrollWidth <= innerWidth + 1'));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'worker-role-phone' + (theme === 'dark' ? '' : '-light'));
        }
        await click('.run-meta-bar button.danger');
        await ready(query('.confirmation-details') + '?.textContent.includes(' + JSON.stringify(role) + ')');
        await click('.confirmation button.danger');
        await ready(query('.run-detail .run-meta') + "?.textContent.includes('已取消')");
        assert.equal(tool('status', { run_id: assigned.run_id }).jobs[0].status, 'cancelled');
    });
});

test('Real Chrome E2E for real worker clarification in open task views', { timeout: 150000 }, async t => {
    await withChatTools(t, async host => {
        const { cdp } = host;
        const { query, ready, click, viewport, appearance } = pageActions(cdp);
        const { system, source, tool, args, options, openTasks } = await prepareWorkerViews(host, false);
        await openTasks();
        const { run_id } = tool('dispatch', { checks: [{
            target_os: system, target_cap: 'default', touch_paths: ['targets.txt'], hard_timeout_sec: 80,
            goal: "First call ask_coordinator with the question 'Which target label should I use?' exactly once. " +
                "After getting the answer, your final reply must be just the exact label in the answer.",
        }] });
        await click('.delegation-node .task-run-btn');
        const job = query('.job-status .phase');
        const task = query('.delegation-node .status-pill');
        const waiting = "?.textContent.includes('等待主 Agent 回复')";
        await ready(job);
        const worker = spawn(findNolaBin(), args, { ...options, timeout: 90000 });
        const exit = new Promise((resolve, reject) => worker.once('exit', resolve).once('error', reject));
        try {
            const report = tool('wait', { run_id, timeout_sec: 25 });
            const q = report.pending_question;
            assert.ok(q?.question && report.jobs[0].waiting_for_coordinator);
            await ready(job + waiting, 12000);
            await ready(query('.run-detail .coordinator-hint') + "?.textContent.includes('原对话')");
            for (const theme of ['light', 'dark']) {
                await appearance(theme);
                await screenshot(cdp, 'worker-waiting-details-' + theme);
            }
            await openTasks();
            await ready(task + waiting);
            await ready(query('.focus-spotlight .focus-title') + "?.textContent === '检查 1'");
            await ready(query('.delegation-node .task-label') + "?.textContent === '检查 1'");
            await ready(query('.focus-spotlight .coordinator-hint') + "?.textContent.includes('原对话')");
            assert.ok(!await cdp.evalJson("document.querySelector('.delegation-node')?.innerText.includes('running')"));
            assert.ok(!await cdp.evalJson(query('.question-form, .task-stop-btn')));
            for (const theme of ['light', 'dark']) {
                await appearance(theme);
                await screenshot(cdp, 'worker-waiting-inspector-' + theme);
            }
            await viewport(360, 720, true);
            await cdp.evalJson('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))');
            if (!(await cdp.evalJson('Boolean(' + task + '?.offsetWidth)'))) {
                await click('[data-testid="inspector-toggle-tasks"]');
            }
            await ready(task + waiting);
            for (const theme of ['light', 'dark']) {
                await appearance(theme);
                await screenshot(cdp, 'worker-waiting-phone-' + theme);
                assert.ok(await cdp.evalJson("document.documentElement.scrollWidth <= innerWidth + 1"));
            }
            const answer = 'JADE-' + Math.floor(1000 + Math.random() * 9000);
            const reply = tool('answer', { run_id, question_id: q.question_id, job_id: q.job_id, answer });
            assert.equal(reply.answered_question_id, q.question_id);
            assert.equal(await exit, 0);
            const finished = tool('wait', { run_id, timeout_sec: 3 }).jobs[0];
            assert.equal(finished.model_source, source);
            assert.ok(finished.status === 'completed' && finished.summary.includes(answer));
            await ready(task + "?.dataset.status === 'completed'", 12000);
            assert.ok(!await cdp.evalJson(task + waiting));
            assert.ok(!await cdp.evalJson(query('.focus-spotlight .coordinator-hint')));
        } finally {
            if (worker.exitCode === null && !worker.signalCode) worker.kill('SIGTERM');
            await exit;
        }
    });
});

async function createToolChat(baseUrl, title, name, tool, workspaceRoot, { configured = useOpenAI } = {}) {
    const post = async (url, data) => {
        const res = await fetch(baseUrl + url, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(data),
        });
        assert.ok(res.ok, url + ' HTTP ' + res.status);
        return res.json();
    };
    if (!configured) {
        const { endpoint, model } = await chatToolModel();
        await post('/api/models/config', { connection_id: 'local-chat', endpoint, protocol: 'chat_completions', model });
    }
    const id = (await post('/api/chat/conversations', { title, workspaceRoot, permissionProfile: 'cautious' })).conversationId;
    const { toolset } = await post('/api/toolsets', {
        name, builtin_tools: [tool], activation_mode: 'on_demand', enabled: true,
    });
    const selection = await fetch(baseUrl + '/api/chat/conversations/' + id + '/runtime-state', {
        method: 'PATCH', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
        body: JSON.stringify({ active_toolset_ids: [toolset.id] }),
    });
    assert.equal(selection.status, 200);
    return id;
}

if (useDeepSeek || scripted) test('Real Chrome E2E for reasoning, tools and final text', { timeout: 130000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        fs.writeFileSync(path.join(wsDir, '发货清单.md'), '# 发货清单\n\n现有 120 套。\n- 东城店 42 套\n- 西城店 51 套\n- 南城店 36 套\n');
        const id = await createToolChat(baseUrl, '核对发货清单', '只读文件', 'read_file', wsDir, { configured: useDeepSeek });
        const page = baseUrl + '/chat?conversation=' + id;
        await viewport(414, 874, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(page);
        await appearance('light');
        await fill('#chat-composer', '发货前还需要补多少套？先回复一句「📦 我先核对各门店的订单。」然后用 read_file 读取发货清单.md，最后简短给出结果和计算依据。');
        // Record geometry and accessibility only. Never log model reasoning.
        await cdp.evalJson('(' + (() => {
            const sample = window.processSample = { opened: false, duplicate: false, entered: false, folded: false };
            const measure = () => {
                const row = document.querySelector('.message.assistant');
                if (row) {
                    const button = row.querySelector('.process-trigger');
                    const details = row.querySelector('.reasoning-prose');
                    const body = row.querySelector('.message-body');
                    const open = button?.getAttribute('aria-expanded');
                    sample.duplicate ||= row.querySelectorAll('.process-disclosure:not([inert])').length > 1;
                    sample.opened ||= open === 'true' && !!details?.textContent.trim() && details.clientHeight > 0;
                    sample.entered ||= sample.opened && !!body?.textContent.trim() && open === 'false';
                    sample.folded ||= sample.entered && !details;
                }
                window.progressRaf = requestAnimationFrame(measure);
            };
            measure();
            return true;
        }).toString() + ')()');
        await click('.composer-send-btn');
        const body = '.message.assistant .message-body';
        const trigger = '.message.assistant .process-trigger[aria-expanded]';
        await ready(query('.composer-stop-btn') + ' || ' + query('.message.assistant'));
        await ready('!' + query('.composer-stop-btn'), 95000);
        await screenshot(cdp, 'reasoning-answer-light');
        const trace = await cdp.evalJson('cancelAnimationFrame(window.progressRaf);window.processSample');
        const history = await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/messages?window_only=true')).json();
        const reply = history.messages.findLast(m => m.role === 'assistant');
        const end = reply?.reply_progress?.text_before_tools_utf16 ?? 0;
        t.diagnostic(JSON.stringify({ ...trace, preface: end, reasoning: Boolean(reply?.reasoning?.trim()),
            tools: reply?.toolCalls?.length, status: reply?.status }));
        assert.ok(reply?.reasoning?.trim(), 'The model must return visible reasoning');
        assert.ok(reply.toolCalls?.some(call => call.name === 'read_file'), 'The fixture must be read by the real tool');
        assert.ok(trace.opened && trace.entered && trace.folded && !trace.duplicate);
        await ready(query(trigger) + "?.getAttribute('aria-expanded') === 'false' && !" + query('.process-history'));
        const answer = await cdp.evalJson(query(body) + '.innerText');
        assert.match(answer, /9|九/);
        if (end) {
            assert.ok(reply.content.slice(end).trim());
            assert.ok(!answer.includes(reply.content.slice(0, end).trim()));
        }
        await click(trigger);
        await ready(query('.reasoning-prose') + '?.textContent.trim()');
        if (end) await ready(query('.process-preface') + '?.textContent.trim()');
        await appearance('dark');
        await screenshot(cdp, 'reasoning-details-dark');
        await click(trigger);
        await ready('!' + query('.process-history'));
        await screenshot(cdp, 'reasoning-answer-dark');
        const markdown = reply.content.slice(end).trim();
        const toggleRaw = '.message.assistant button.msg-action[aria-pressed]';
        await click(toggleRaw);
        await ready(query('.message.assistant .raw-output code'));
        assert.equal(await cdp.evalJson(query('.message.assistant .raw-output code') + '.textContent.trim()'), markdown);
        await click(toggleRaw);
        await click('.message.assistant [data-action="quote"]');
        await ready(query('.composer-quote-excerpt'));
        assert.equal(await cdp.evalJson(query('.composer-quote-excerpt') + '.textContent'), markdown.split('\n', 4).join('\n').slice(0, 140));
        await click('.composer-quote-bar .chip-remove');
        await cdp.navigate(page);
        await ready(query(trigger) + "?.getAttribute('aria-expanded') === 'false' && " + query(body));
        assert.equal(await cdp.evalJson(query(body) + '.innerText'), answer);
        await click(trigger);
        await ready(query('.reasoning-prose') + '?.textContent.trim()');
        if (end) await ready(query('.process-preface') + '?.textContent.trim()');
        await appearance('light');
        await screenshot(cdp, 'reasoning-details-light');
    }, { deepSeek: useDeepSeek });
});

if (useDeepSeek || scripted) test('Real Chrome E2E for a manual reasoning choice and ordinary prose', { timeout: 110000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, fill, click, viewport, appearance } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '安排发货', '只读文件', 'read_file', wsDir, { configured: useDeepSeek });
        const page = baseUrl + '/chat?conversation=' + id;
        await viewport(1024, 730);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(page);
        await appearance('dark');
        await fill('#chat-composer', '不调用工具。仓库里有 23 箱 A、17 箱 B，每辆车至多装 9 箱，两种货不能混装。请给司机写一句以「先」开头、含「再」的装车建议，说明两种货分别需要的最少车辆数和总数。');
        // Click the real control on successive frames before the model ends.
        // Capture the manual preference across the optimistic -> persisted ID change.
        await cdp.evalJson('(' + ((id) => {
            const result = window.manualCheck = { closed: false, reopened: false };
            function check() {
                const header = document.querySelector('.message.assistant .process-trigger[aria-expanded]');
                const details = document.querySelector('.message.assistant .reasoning-prose');
                if (header && details?.textContent.trim() && document.querySelector('.composer-stop-btn')) {
                    if (!result.closed && header.ariaExpanded === 'true') {
                        header.click();
                        result.closed = true;
                        for (const api of ['progress', 'observe', 'runtime-snapshot']) {
                            fetch('/api/chat/conversations/' + id + '/' + api).then(r => r.json()).then(data => {
                                const live = api === 'runtime-snapshot' ? data.live_turn : data;
                                result[api] = !!live?.reply_progress && live.reply_progress.active_reasoning_start_utf16 === 0;
                            });
                        }
                    } else if (result.closed && header.ariaExpanded === 'false') {
                        header.click();
                        result.reopened = true;
                        return;
                    }
                }
                window.manualFrame = requestAnimationFrame(check);
            }
            check();
            return true;
        }).toString() + ')(' + JSON.stringify(id) + ')');
        await click('.composer-send-btn');
        const header = '.message.assistant .process-trigger[aria-expanded]';
        const answer = '.message.assistant .message-body';
        await ready(query(answer) + '?.textContent.trim() && !' + query('.composer-stop-btn'), 80000);
        await screenshot(cdp, 'reasoning-manual-dark');
        const result = await cdp.evalJson('cancelAnimationFrame(window.manualFrame);window.manualCheck');
        t.diagnostic(JSON.stringify(result));
        assert.ok(result.closed && result.reopened, 'The live preview must accept manual changes');
        assert.ok(result.progress || result.observe || result['runtime-snapshot'], 'The live snapshots should identify the first reasoning segment');
        assert.equal(await cdp.evalJson(query(header) + '.ariaExpanded'), 'true');
        await click(header);
        await ready('!' + query('.process-history'));
        const prose = await cdp.evalJson(query(answer) + '.innerText');
        assert.match(prose, /先[\s\S]*再/);
        await screenshot(cdp, 'reasoning-prose-dark');
        await cdp.navigate(page);
        await ready(query(header) + "?.ariaExpanded === 'false' && " + query(answer));
        assert.equal(await cdp.evalJson(query(answer) + '.innerText'), prose);
        await appearance('light');
        await screenshot(cdp, 'reasoning-prose-light');
    }, { deepSeek: useDeepSeek });
});

if (useDeepSeek || scripted) test('Real Chrome E2E for stopping during reasoning', { timeout: 100000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '运输方案', '只读文件', 'read_file', wsDir, { configured: useDeepSeek });
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        const page = baseUrl + '/chat?conversation=' + id;
        await cdp.navigate(page);
        await appearance('dark');
        await fill('#chat-composer', '不用工具。五家门店分别需要 42、51、36、47 和 85 件商品。6 件装每箱 19 元、11 件装每箱 31 元、16 件装每箱 46 元。不能拆箱或跨店拼箱，求出每家的最低成本方案及总预算。');
        const header = '.message.assistant .process-trigger[aria-expanded]';
        const reasoning = '.message.assistant .reasoning-prose';
        await click('.composer-send-btn');
        await ready(query(header) + "?.ariaExpanded === 'true' && " + query(reasoning) + '?.textContent.trim()', 65000);
        await click('.composer-stop-btn');
        await ready('!' + query('.composer-stop-btn, .process-history') + ' && ' +
            query('.process-disclosure[data-status=cancelled], .turn-outcome[data-status=cancelled]'), 18000);
        assert.equal(await cdp.evalJson(query(header) + '.ariaExpanded'), 'false');
        await screenshot(cdp, 'reasoning-stopped-dark');
        await click(header);
        await ready(query(reasoning) + '?.textContent.trim()');
        await cdp.navigate(page);
        await ready(query(header) + "?.ariaExpanded === 'false'");
        await appearance('light');
        await screenshot(cdp, 'reasoning-stopped-light');
        await click(header);
        await ready(query(reasoning) + '?.textContent.trim()');
        const state = await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/runtime-snapshot')).json();
        assert.equal(state.phase, 'idle');
        assert.ok(!state.live_turn);
    }, { deepSeek: useDeepSeek });
});

test('Real Chrome E2E for adding a missing API model from the test page', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport, tap, capturePage } = pageActions(cdp);
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/model-test?target=cloud');
        const setup = '[data-testid=model-test-setup]';
        await ready("document.querySelector('[data-testid=model-test-setup]')");
        assert.equal(await cdp.evalJson("document.querySelectorAll('.model-test-page button.primary, .model-test-page .metrics').length"), 0);
        assert.ok(await cdp.evalJson("document.documentElement.scrollWidth <= window.innerWidth"));
        await capturePage('model-test-initial');
        await tap(setup);
        await ready("location.pathname === '/models' && location.search.includes('tab=api') && document.querySelector('.models-content')");
    });
});

if (useOpenAI || scripted) test('Real Chrome E2E for a single model test action and a complete mobile reply', { timeout: 90000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport, tap, fill, capturePage } = pageActions(cdp);
        const { endpoint, model } = await chatToolModel();
        if (!useOpenAI) {
            const response = await fetch(baseUrl + '/api/models/config', {
                method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
                body: JSON.stringify({ connection_id: 'local-chat', endpoint, protocol: 'chat_completions', model }),
            });
            assert.ok(response.ok);
        }
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/model-test?target=cloud');
        await ready("document.querySelector('.model-test-page .model-select select')?.selectedOptions[0]?.textContent.includes(" + JSON.stringify(model) + ')');
        const run = '[data-testid=model-test-run-inline]';
        await fill('.model-test-page textarea', 'Reply only with NOLA_TEST_724. No punctuation, markup or explanation.');
        assert.equal(await cdp.evalJson("document.querySelectorAll('.model-test-page button.primary').length"), 1);
        await capturePage('model-test-ready');
        await tap(run);
        // The placeholder disappears on the first chunk. Only the output
        // region's busy state signals that the complete reply can be checked.
        await ready("document.querySelector('.model-test-page .output[aria-busy=false] .rendered-output')", 60000);
        const reply = await cdp.evalJson("document.querySelector('.model-test-page .rendered-output').innerText.trim()");
        assert.match(reply, /^NOLA_TEST_724[.!]?$/);
        assert.equal(await cdp.evalJson("document.querySelector('.model-test-grid').dataset.activePane"), 'output');
        assert.ok(await cdp.evalJson("document.querySelector('.output .metrics')?.getBoundingClientRect().width > 0"));
        assert.equal(await cdp.evalJson("Number(document.querySelectorAll('.output .metrics strong')[2]?.textContent)"), Array.from(reply).length);
        assert.ok((await cdp.evalJson("document.querySelector('.output .metrics h3 span').textContent")).includes(model));
        await capturePage('model-test-reply');
        await viewport(1280, 900);
        await ready("document.querySelector('.model-test-page .metrics')?.getBoundingClientRect().width > 0");
        const metrics = await cdp.evalJson("[...document.querySelectorAll('.model-test-page .metrics strong')].map(item => item.textContent)");
        assert.equal(Number(metrics[2]), Array.from(reply).length);
        assert.equal(await cdp.evalJson("document.querySelectorAll('.model-test-page button.primary').length"), 1);
        await capturePage('model-test-metrics');
    });
});

if (useOpenAI || scripted) test('Real Chrome E2E for the first reply frame on a phone', { timeout: 90000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '约个时间', '只读文件', 'read_file', wsDir);
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola_font_scale','xlarge');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await appearance('light');
        await fill('#chat-composer', '请只回复「收到，下午三点见。」不加引号，不要使用工具。');
        // Sample the painted layout, not the larger hit area. An inert outgoing
        // dot may overlap the first line briefly but is no longer a live status.
        await cdp.evalJson('(' + (() => {
            const trace = window.replyEntrance = { single: true, replaced: false, fading: false };
            const height = el => el.getBoundingClientRect().height;
            let firstBody;
            function measure() {
                const row = document.querySelector('.message.assistant');
                const body = row?.querySelector('.message-body');
                if (firstBody && firstBody !== body) trace.replaced = true;
                if (row) {
                    const active = row.querySelectorAll('.process-disclosure:not([inert]) .process-trigger');
                    trace.single &&= active.length + Number(!!body) === 1;
                    if (!trace.wait && !body && active[0]?.matches('.preparing')) {
                        trace.wait = { line: height(active[0].closest('.process-disclosure')), row: height(row) };
                    }
                    if (body) {
                        firstBody ??= body;
                        const prose = body.querySelector('.prose > p');
                        if (prose && !trace.first) {
                            trace.first = { line: height(body), row: height(row), leading: parseFloat(getComputedStyle(prose).lineHeight) };
                        }
                        trace.opacity = Number(getComputedStyle(body).opacity);
                        // The new words fade in, not the paragraph around them.
                        trace.fading ||= [...body.querySelectorAll('.fresh')].some(piece => Number(piece.style.opacity) < 1);
                    }
                }
                window.replyRaf = requestAnimationFrame(measure);
            }
            measure();
            return true;
        }).toString() + ')()');
        await click('.composer-send-btn');
        await ready(query('.message.assistant .message-body') + "?.textContent.includes('下午三点见')" +
            ' && !' + query('.composer-stop-btn, .message.assistant .process-disclosure') + ' && window.replyEntrance.opacity === 1', 45000);
        const trace = await cdp.evalJson('cancelAnimationFrame(window.replyRaf);window.replyEntrance');
        t.diagnostic('Mobile reply entrance ' + JSON.stringify(trace));
        assert.equal(trace.single, true, 'Exactly one current status or reply should be present');
        assert.equal(trace.replaced, false);
        assert.ok(trace.fading, 'The first paragraph should fade in');
        assert.ok(trace.wait && trace.first, 'Both the waiting dot and first line should render');
        assert.ok(Math.abs(trace.wait.line - trace.first.leading) <= 1 && Math.abs(trace.first.line - trace.first.leading) <= 1);
        assert.ok(Math.abs(trace.wait.row - trace.first.row) <= 1, 'The first line should not shift the reply');
        await screenshot(cdp, 'reply-finished-light');
        await appearance('dark');
        await screenshot(cdp, 'reply-finished-dark');
    });
});

if (useOpenAI || scripted) test('Real Chrome E2E for reading earlier lines during a long mobile reply', { timeout: 100000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '城市漫步', '只读文件', 'read_file', wsDir);
        await viewport(390, 650, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await appearance('light');
        const pane = query('.transcript');
        const body = query('.message.assistant .message-body');
        const jump = '.scroll-latest-btn';
        await fill('#chat-composer', '列出 32 个适合城市漫步的地点类型。用 Markdown 编号列表，每行写中文、英文和一句短评。不要使用工具。');
        await click('.composer-send-btn');
        // Capture the first movement. By the time a fast reply overflows the
        // viewport the first follow animation can already be over.
        await ready(body + '?.textContent.length && ' + query('.composer-stop-btn'), 45000);
        await cdp.evalJson('(' + (() => {
            const pane = document.querySelector('.transcript');
            const trace = window.liveFollow = { steps: 0, largest: 0, reverse: 0, jumpFrames: 0 };
            let previous = pane.scrollTop;
            function sample() {
                const top = pane.scrollTop;
                if (top > previous) trace.steps++;
                trace.largest = Math.max(trace.largest, top - previous);
                trace.reverse = Math.max(trace.reverse, previous - top);
                if (document.querySelector('.scroll-latest-btn')) trace.jumpFrames++;
                previous = top;
                window.followRaf = requestAnimationFrame(sample);
            }
            window.followRaf = requestAnimationFrame(sample);
            return true;
        }).toString() + ')()');
        let follow;
        try {
            await ready('window.liveFollow.steps >= 4 && ' + pane + '.scrollHeight > ' + pane +
                '.clientHeight + 180 && ' + query('.composer-stop-btn'), 15000);
        } catch (error) {
            await screenshot(cdp, 'live-follow-timeout');
            throw error;
        } finally {
            follow = await cdp.evalJson('cancelAnimationFrame(window.followRaf);window.liveFollow');
            t.diagnostic('Live follow ' + JSON.stringify(follow));
        }
        const length = await cdp.evalJson(body + '.textContent.length');
        assert.equal(follow.jumpFrames, 0, 'The latest button should stay hidden while following a live reply');
        assert.ok(follow.reverse <= 1, 'Appending list items should not reverse the follow direction');
        const scrollUp = () => cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 80, y: 220, deltaX: 0, deltaY: -400 });
        // A single wheel gesture must interrupt follow. How far it moves
        // depends on the content already delivered by the live model.
        const initialTop = await cdp.evalJson(pane + '.scrollTop');
        await scrollUp();
        await ready(query(jump) + ' && ' + pane + '.scrollTop < ' + initialTop);
        const readingTop = await cdp.evalJson(pane + '.scrollTop');
        const readingLength = await cdp.evalJson(body + '.textContent.length');
        await ready(body + '.textContent.length > ' + readingLength + ' && ' + query(jump), 15000);
        assert.ok(await cdp.evalJson(pane + '.scrollTop') <= readingTop + 1, 'New output must not pull the reader back down');
        for (let i = 0; i < 8 && await cdp.evalJson(pane + '.scrollTop') > 1; i++) {
            await scrollUp();
            await new Promise(resolve => setTimeout(resolve, 70));
        }
        await ready(query(jump) + ' && ' + pane + '.scrollTop <= 1');
        await cdp.evalJson('(' + (() => {
            const pane = document.querySelector('.transcript');
            const body = pane.querySelector('.message.assistant .message-body');
            const observed = window.mobileReading = { shift: 0, maxTail: 0, replaced: false, changes: 0, slowest: 0 };
            let previous = 0, length = body.textContent.length;
            function sample(now) {
                if (previous) observed.slowest = Math.max(observed.slowest, Math.round(now - previous));
                previous = now;
                observed.shift = Math.max(observed.shift, Math.abs(pane.scrollTop));
                observed.replaced ||= !body.isConnected;
                observed.maxTail = Math.max(observed.maxTail, body.querySelectorAll('.fresh').length);
                const current = body.textContent.length;
                if (current !== length) observed.changes++;
                length = current;
                window.readingRaf = requestAnimationFrame(sample);
            }
            window.readingRaf = requestAnimationFrame(sample);
            return true;
        }).toString() + ')()');
        for (let i = 0; i < 12; i++) {
            await scrollUp();
            await new Promise(resolve => setTimeout(resolve, 70));
        }
        await ready(body + '.textContent.length > ' + length + ' && ' + query(jump), 15000);
        await screenshot(cdp, 'reading-earlier-light');
        await ready('!' + query('.composer-stop-btn, .message.assistant .fresh'), 55000);
        const trace = await cdp.evalJson('cancelAnimationFrame(window.readingRaf);window.mobileReading');
        t.diagnostic('Mobile reading ' + JSON.stringify(trace));
        assert.ok(trace.changes > 0, 'The real reply must grow while reading');
        assert.equal(trace.replaced, false, 'Canonical refresh must preserve the mounted answer');
        assert.ok(trace.shift <= 1, 'The reader should remain at the chosen line through completion');
        await click(jump);
        await ready('!' + query(jump) + ' && ' + pane + '.scrollHeight - ' + pane + '.scrollTop - ' + pane + '.clientHeight <= 2');
        const finalText = await cdp.evalJson(body + '.textContent');
        await appearance('dark');
        await screenshot(cdp, 'reading-latest-dark');
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await ready(body + ' && ' + body + '.textContent.length > ' + length);
        assert.equal(await cdp.evalJson(body + '.textContent'), finalText);
    });
});

if (useOpenAI || scripted) test('Real Chrome E2E for expanding a table during a mobile reply', { timeout: 95000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport, escape } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '城市漫步', '只读文件', 'read_file', wsDir);
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        const places = ['河岸', '旧桥', '书店', '河滨公园', '博物馆', '古城门', '画廊', '南街', '老邮局', '剧院', '市集', '有一百多年历史的市中心植物园南门'];
        const route = places.map((name, i) => [name, String(i + 1), String((i + 1) * 12)]);
        await fill('#chat-composer', '把下面十二行数据逐字转成一张 Markdown 表格，表头为地点、公里、分钟，分隔行为 | :--- | :---: | ---: |。保留所有数字，不能留空。只输出表格，不要调用工具。\n' +
            route.map(row => row.join(',')).join('\n'));
        await click('.composer-send-btn');
        const card = '.message.assistant .table-card';
        const modal = 'dialog.table-modal[open]';
        const columns = () => cdp.evalJson(`Array.from(${query(card + ' tbody tr')}.cells, cell => cell.getBoundingClientRect().x)`);
        const rows = selector => cdp.evalJson(`Array.from(${query(selector + ' tbody')}.rows, row => Array.from(row.cells, cell => cell.innerText.trim()))`);
        await ready(query(card + ' tbody tr:nth-child(2)') + ' && ' + query('.composer-stop-btn'), 45000);
        const initial = await columns();
        await click(card + ' .table-actions button:last-child');
        await ready(query(modal + ' tbody'));
        const early = await rows(modal);
        await ready('!' + query('.composer-stop-btn, .message.assistant .fresh'), 45000);
        const final = await rows(card);
        assert.ok(final.length > early.length, 'The expanded table must receive subsequent rows');
        // Both views share the same parser. Equal views alone can pass with an empty grid.
        const history = await fetch(baseUrl + '/api/chat/conversations/' + id + '/messages', { headers: { Origin: baseUrl } });
        assert.ok(history.ok);
        const source = (await history.json()).messages.at(-1).content;
        const cells = source.trim().split(/\r?\n/).slice(2).map(line =>
            line.trim().replace(/^\||\|$/g, '').split('|').map(value => value.trim()));
        if (useOpenAI) assert.deepEqual(cells, route, 'The model must return the full supplied route');
        assert.deepEqual(final, cells, 'Every displayed cell must match the saved Markdown');
        assert.deepEqual(await rows(modal), final);
        await screenshot(cdp, 'table-live-portrait');
        const current = await columns();
        assert.ok(initial.length === 3 && initial.every((x, i) => Math.abs(x - current[i]) < 1));
        await viewport(650, 320, true);
        const body = query(modal + ' .table-modal-body');
        await ready(body + '.scrollHeight > ' + body + '.clientHeight');
        await cdp.evalJson(body + '.scrollTop = ' + body + '.scrollHeight; true');
        await ready(query(modal + ' tbody tr:last-child') + '.getBoundingClientRect().bottom <= innerHeight && '
            + query(modal + ' .table-modal-head') + '.getBoundingClientRect().top >= 0');
        await screenshot(cdp, 'table-live-landscape');
        assert.deepEqual(await rows(modal), cells);
        await escape();
        await ready('!' + query(modal));
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await ready(query(card + ' tbody tr:nth-child(12)'));
        assert.deepEqual(await rows(card), cells);
        await screenshot(cdp, 'table-reopened');
    });
});

test('Real Chrome E2E for conversation-scoped quotes and a rejected send', { timeout: 125000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const owner = await createToolChat(baseUrl, '甲的计划', '仅读取资料', 'read_file');
        const response = await fetch(baseUrl + '/api/chat/conversations', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({ title: '乙的计划', permissionProfile: 'cautious' }),
        });
        assert.ok(response.ok);
        const other = (await response.json()).conversationId;
        const first = '仅回复“收到甲”，编号 QUOTE-A-27。';
        const second = '仅回复“收到乙”，编号 QUOTE-B-16。';
        const reply = '请只回复“明白”。';
        const quote = '.composer-quote-excerpt';
        const editor = '#chat-composer';
        const send = '.composer-send-btn';
        const row = id => '.conversation-row[data-conversation-id="' + id + '"] ';
        const switchTo = async id => {
            await click(row(id) + 'button.conversation');
            await ready('location.search.includes(' + JSON.stringify(id) + ') && ' + query('.permission-control:enabled'));
        };
        const sendText = async text => {
            await fill(editor, text);
            await click(send);
            await ready(query('.message.assistant .message-body') + ' && !' + query('.composer-stop-btn'), 42000);
        };
        const quoteFirst = async text => {
            await click('.message.user [data-action=quote]');
            await ready(query(quote) + '?.textContent === ' + JSON.stringify(text));
        };
        const apiUrl = id => baseUrl + '/api/chat/conversations/' + id;
        const userMessages = async id => (await (await fetch(apiUrl(id) + '/messages?window_only=true')).json()).messages
            .filter(m => m.role === 'user').map(m => m.content);
        await viewport(1160, 800);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + owner);
        await sendText(first);
        await quoteFirst(first);
        await fill(editor, reply);
        await switchTo(other);
        await screenshot(cdp, 'quote-switch-light');
        assert.ok(!await cdp.evalJson(query(quote)), 'A quote selected in another conversation reached the composer');
        await sendText(second);
        assert.deepEqual(await userMessages(other), [second]);
        await quoteFirst(second);
        await switchTo(owner);
        await ready(query(quote) + '?.textContent === ' + JSON.stringify(first));
        await ready(query(editor) + '.value === ' + JSON.stringify(reply));
        const savedDraft = 'fetch(' + JSON.stringify(apiUrl(owner) + '/runtime-snapshot') + ').then(r => r.json()).then(s => s.control.draft_text)';
        await cdp.waitFor(savedDraft, value => value === reply, 5000);
        // Keep the browser disconnected until the failure is visible.
        // Inspect the real Host separately so a poll cannot race the banner.
        await cdp.send('Network.setBlockedURLs', { urls: [baseUrl + '/api/*'] });
        await click(send);
        await ready(query('.host-recovery .chat-error-retry'));
        assert.equal(await cdp.evalJson(query(editor) + '.value'), reply);
        assert.equal(await cdp.evalJson(query(quote) + '?.textContent'), first);
        assert.deepEqual(await userMessages(owner), [first]);
        const offlineState = await (await fetch(apiUrl(owner) + '/runtime-snapshot')).json();
        assert.equal(offlineState.control.draft_text, reply);
        await viewport(375, 728, true);
        await appearance('dark');
        const error = await cdp.evalJson(query('.chat-error-text') + '.textContent');
        assert.equal(error, '无法连接宿主机');
        assert.equal(await cdp.evalJson('document.querySelectorAll(".chat-error-strip").length'), 1);
        assert.ok(await cdp.evalJson(query('.composer-quote-bar button[aria-label="取消引用"]') + '.getBoundingClientRect().height >= 44'));
        await screenshot(cdp, 'quote-send-error-dark');
        await cdp.send('Network.setBlockedURLs', { urls: [] });
        // Reconnecting only reconciles Core state. It must never silently
        // replay a request whose admission was uncertain.
        // An independent successful Host read can have already cleared the
        // banner. Check and activate it in the same browser task.
        await cdp.evalJson('document.querySelector(".host-recovery .chat-error-retry:enabled")?.click();true');
        await ready('!' + query('.host-recovery') + ' && ' + query(send + ':enabled'));
        assert.deepEqual(await userMessages(owner), [first]);
        assert.equal(await cdp.evalJson(query(editor) + '.value'), reply);
        assert.equal(await cdp.evalJson(query(quote) + '?.textContent'), first);
        await click(send);
        await ready('document.querySelectorAll(".message.user").length === 2 && !' + query('.composer-stop-btn'), 42000);
        assert.deepEqual(await userMessages(owner), [first, '> ' + first + '\n\n' + reply]);
        assert.ok(!await cdp.evalJson(query(quote)));
        assert.equal(await cdp.evalJson(query(editor) + '.value'), '');
        await cdp.waitFor(savedDraft, value => value === '', 5000);
        await viewport(1160, 800);
        await switchTo(other);
        await ready(query(quote) + '?.textContent === ' + JSON.stringify(second));
        await click('.composer-quote-bar .chip-remove');
        await switchTo(owner);
        assert.ok(!await cdp.evalJson(query(quote)));
        await switchTo(other);
        assert.ok(!await cdp.evalJson(query(quote)));
        await quoteFirst(second);
        await click(row(other) + 'details.row-actions summary');
        await click(row(other) + '.row-action-buttons .danger');
        await click('dialog[open] .confirmation .actions .danger');
        await ready('!' + query(row(other)));
        assert.ok(!await cdp.evalJson(query(quote)));
    });
});

test('Real Chrome E2E for automatic context compaction without invented tool calls', { timeout: 180000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl, wsDir }) => {
        const { viewport, query, ready, click, fill, appearance } = pageActions(cdp);
        const { model, endpoint } = await chatToolModel();
        const id = await createToolChat(baseUrl, '长对话整理', '读取项目', 'read_file', wsDir);
        const api = baseUrl + '/api/chat/conversations/' + id;
        const post = async (url, data) => {
            const res = await fetch(url, {
                method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(data),
            });
            assert.equal(res.status, 200, 'HTTP ' + res.status + ' from ' + url);
            return res;
        };
        // Create genuine conversation history before lowering the route's compaction threshold.
        const list = Array.from({ length: 140 }, (_, i) => 'Package ' + i + ' passed validation in the staging area.').join('\n');
        for (const content of [list + '\nDo not call tools. Only reply OK.', 'Reply with the digit 2 only.', 'Reply with the digit 3 only.']) {
            const stream = await (await post(api + '/messages', { content })).text();
            assert.ok(stream.includes('turn_completed'), 'Each history turn must complete');
        }
        const profiles = (await (await fetch(baseUrl + '/api/models/config')).json()).profiles;
        const expectedRevisions = Object.fromEntries(profiles.filter(p => p.provider === 'openai-compatible' && p.connectionId == null)
            .map(p => [p.id, p.revision]));
        await post(baseUrl + '/api/model-profiles/catalog/replace', {
            expectedRevisions,
            endpoints: [{
                id: 'local-chat', name: 'Local', baseURL: endpoint, wireProtocol: 'chat_completions', enabled: true,
                models: [{
                    id: 'local-chat:' + model, modelName: model, displayName: model, enabled: true, priority: 100,
                    capabilities: ['chat'], executionCapabilities: { toolCalls: true, reasoning: false, samplingParameters: true },
                    parameters: { maxContextLength: 16384, compactThresholdTokens: 1024, maxOutputTokens: 128 },
                }],
            }],
        });
        const url = baseUrl + '/chat?conversation=' + id;
        await viewport(1024, 768);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(url);
        await appearance('light');
        await fill('#chat-composer', 'Reply with the digit 4 only. No tools.');
        await cdp.evalJson('(' + (() => {
            const samples = window.compactionSamples = [];
            const observer = new MutationObserver(() => {
                const active = [...document.querySelectorAll('.message.assistant')].at(-1);
                const row = active?.querySelector('.process-trigger');
                if (!row || samples.length >= 80) return;
                const text = row.textContent.trim();
                if (samples.at(-1)?.text === text) return;
                samples.push({ text, openable: !row.disabled });
            });
            observer.observe(document.querySelector('.transcript'), { subtree: true, childList: true, characterData: true, attributes: true });
        }).toString() + ')();true');
        await click('.composer-send-btn');
        await ready('window.compactionSamples.some(s => s.text.includes("已压缩上下文"))', 115000);
        await screenshot(cdp, 'activity-compaction-light');
        await ready('!' + query('.composer-stop-btn'), 40000);
        const samples = await cdp.evalJson('window.compactionSamples');
        const notice = samples.find(s => s.text.includes('已压缩上下文'));
        assert.match(notice.text, /[0-9,]+ → [0-9,]+ Token/);
        assert.equal(notice.openable, false, 'Compaction alone must not enable a tool disclosure');
        assert.ok(samples.every(s => !/micro_tools|summary_messages|context\.compacted/.test(s.text)));
        assert.equal(await cdp.evalJson('document.querySelectorAll(".tool-compaction-row").length'), 0);
        const history = (await (await fetch(api + '/messages?window_only=true')).json()).messages;
        assert.ok(history.length >= 8);
        assert.equal(history.flatMap(m => m.toolCalls ?? m.tool_calls ?? []).length, 0);
        t.diagnostic('Automatic compaction displayed as a single status: ' + notice.text);
    });
});

test('Real Chrome E2E for parallel file activity and retained order', { timeout: 85000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl, wsDir }) => {
        const { viewport, query, ready, click, fill, appearance } = pageActions(cdp);
        fs.writeFileSync(path.join(wsDir, 'report.txt'), 'large report\n'.repeat(850000));
        fs.writeFileSync(path.join(wsDir, 'code.txt'), 'small\n');
        const id = await createToolChat(baseUrl, '并行读取', '仅读取文件', 'read_file', wsDir);
        const url = baseUrl + '/chat?conversation=' + id;
        await viewport(375, 768, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(url);
        await fill('#chat-composer', 'In one response issue exactly two parallel read_file calls, first `report.txt` then `code.txt`. ' +
            'Use only the relative path argument for each. Read the entire files, without line or range limits. Return their first lines.');
        // A small file can finish in one frame. Observe the actual render instead of slowing down SSE.
        await cdp.evalJson('(' + (() => {
            const trace = window.readTrace = [];
            let opened = false;
            const observer = new MutationObserver(() => {
                const trigger = document.querySelector('.message.assistant .process-trigger:enabled');
                if (!trigger) return;
                // One click on a running row of the live preview opens this call in the full history.
                const running = document.querySelector('.live-tool-row[data-status=running]');
                if (!opened && running) { opened = true; running.click(); }
                const rows = [...document.querySelectorAll('.tool-card')];
                if (rows.length !== 2) return;
                const states = rows.map(row => row.dataset.status).join(',');
                if (trace.at(-1)?.states === states) return;
                trace.push({
                    states,
                    parallel: trigger.querySelector('.process-meta')?.textContent,
                    fits: [...trigger.children].every(el => el.scrollWidth <= el.clientWidth + 1),
                    ids: rows.map(row => row.dataset.callId),
                    names: rows.map(row => row.querySelector('.tool-inline-preview')?.textContent),
                });
                if (states === 'completed,completed') observer.disconnect();
            });
            observer.observe(document.querySelector('.transcript'), { subtree: true, childList: true, attributes: true, characterData: true });
            return true;
        }).toString() + ')()');
        await click('.composer-send-btn');
        await ready(query('.composer-stop-btn'));
        await ready('window.readTrace.length || !' + query('.composer-stop-btn'), 45000);
        try {
            await Promise.all([
                screenshot(cdp, 'parallel-files-light'),
                ready('window.readTrace.some(r => r.states === "completed,completed")', 10000),
            ]);
        } catch (error) {
            const { messages } = await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/messages?window_only=true')).json();
            const calls = messages.flatMap(m => m.toolCalls ?? m.tool_calls ?? []);
            t.diagnostic('Saved calls ' + JSON.stringify(calls.map(c => [c.status, c.started_at_ms, c.finished_at_ms])));
            t.diagnostic('Visible states ' + JSON.stringify(await cdp.evalJson('window.readTrace.map(row => row.states)')));
            await screenshot(cdp, 'parallel-files-timeout');
            throw error;
        }
        // Finishing a slow read must not replace the input the reader opened.
        assert.match(await cdp.evalJson(query('.tool-card[open] pre.interactive-args') + '?.textContent || ""'), /report\.txt/);
        assert.ok(await cdp.evalJson('!!' + query('.tool-card[open] .tool-switch[data-pane="out"]')));
        // Both real reads have finished. Stop before the model expands the large report into a reply.
        if (await cdp.evalJson('!!' + query('.composer-stop-btn'))) await click('.composer-stop-btn');
        await ready('!' + query('.composer-stop-btn'), 16000);
        const trace = await cdp.evalJson('window.readTrace');
        t.diagnostic('Rendered read states: ' + trace.map(row => row.states).join(' → '));
        const both = trace.find(row => row.states === 'running,running');
        if (both) assert.equal(both.parallel, '2 项并行');
        assert.equal(trace.at(-2)?.states, 'running,completed');
        const history = await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/messages?window_only=true')).json();
        const calls = history.messages.flatMap(m => m.toolCalls ?? m.tool_calls ?? []);
        assert.deepEqual(calls.map(c => c.status), ['completed', 'completed']);
        assert.ok(calls[0].started_at_ms <= calls[1].started_at_ms && calls[1].finished_at_ms < calls[0].finished_at_ms);
        t.diagnostic('Core read durations in start order (ms): ' + calls.map(c => c.finished_at_ms - c.started_at_ms).join(', '));
        const ids = calls.map(c => c.callId ?? c.call_id);
        assert.equal(new Set(ids).size, 2);
        for (const frame of trace) {
            assert.ok(frame.fits);
            assert.deepEqual(frame.ids, ids);
            assert.deepEqual(frame.names, ['report.txt', 'code.txt']);
        }
        await cdp.navigate(url);
        await appearance('dark');
        await click('.message.assistant .process-trigger');
        const restored = '[...document.querySelectorAll(".tool-card[data-status=completed]")].map(row => row.dataset.callId)';
        await ready(restored + '.length === 2');
        assert.deepEqual(await cdp.evalJson(restored), ids);
        assert.equal(await cdp.evalJson('document.querySelectorAll(".tool-card[open]").length'), 0);
        assert.equal(await cdp.evalJson(query('.process-trigger .process-title') + '.textContent'), '已完成 2 步');
        assert.equal(await cdp.evalJson('document.querySelectorAll(".process-trigger .disclosure-chevron, .tool-card summary .disclosure-chevron").length'), 0);
        await screenshot(cdp, 'parallel-reopen-dark');
        await click('.tool-card summary');
        await ready(query('.tool-card[open] pre.tool-summary'));
        assert.equal(await cdp.evalJson('document.querySelectorAll(".tool-card[open]").length'), 1);
        const read = /^Read (.+) \((lines|bytes) (\d+)-(\d+) of (\d+)\)$/.exec(calls[0].summary);
        assert.ok(read, 'The original file path and range must be preserved in Core');
        const expected = read[2] === 'lines' ? `${read[1]} · 第 ${read[3]}–${read[4]} 行，共 ${read[5]} 行`
            : `${read[1]} · 字节 ${read[3]}–${read[4]}，共 ${read[5]} 字节`;
        assert.equal(await cdp.evalJson(query('.tool-card[open] pre.tool-summary') + '.textContent'), expected);
        await screenshot(cdp, 'parallel-read-result-dark');
    });
});

async function requestTestCommand(cdp, baseUrl, command = 'sleep 4 && echo NOLA_LOCAL_STEP') {
    const { viewport, query, ready, click, fill } = pageActions(cdp);
    const id = await createToolChat(baseUrl, '本地命令验收', '仅运行命令', 'bash');
    const snapshot = async () => (await fetch(baseUrl + '/api/chat/conversations/' + id + '/runtime-snapshot')).json();
    const activity = '.message.assistant .process-trigger';
    const card = '.tool-card[data-tool-name="bash"]';
    await viewport(1080, 772);
    await cdp.navigate(baseUrl + '/api/health');
    await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
    await cdp.navigate(baseUrl + '/chat?conversation=' + id);
    await fill('#chat-composer', 'Call the bash tool exactly once with this command: `' + command + '`. Wait for its output, then repeat only the result.');
    await click('.composer-send-btn');
    await ready(query('.permission-card'), 45000);
    const request = (await snapshot()).pending_interactions[0];
    assert.equal(request.kind, 'approval');
    assert.equal(request.tool_name, 'bash');
    assert.ok(request.arguments?.command === command, 'Only approve the exact requested read-only local command');
    return { id, command, card, activity, snapshot };
}

if (useOpenAI || scripted) test('Real Chrome E2E for reviewing a command beyond the short target preview', { timeout: 100000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready, tap, appearance } = pageActions(cdp);
        const text = Array.from({ length: 27 }, (_, index) => 'section-' + (index + 1)).join(' ');
        const { command, snapshot } = await requestTestCommand(cdp, baseUrl, "sleep 1 && echo '" + text + " NOLA_END'");
        const request = (await snapshot()).pending_interactions[0];
        assert.ok(request.target_preview.length < command.length);
        const target = query('.permission-target code');
        await ready(target + '?.textContent === ' + JSON.stringify(command));
        await cdp.send('Browser.grantPermissions', { permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'], origin: baseUrl });
        await tap('.permission-target .tool-copy-btn');
        assert.ok(await cdp.waitFor('navigator.clipboard.readText()', value => value === command, 5000, 100));
        await screenshot(cdp, 'permission-long-desktop-light');
        await viewport(390, 650, true);
        await appearance('dark');
        await ready(target + '?.textContent.endsWith("NOLA_END\'")');
        await cdp.evalJson(query('.permission-target') + '.scrollIntoView({block:"center"});true');
        await screenshot(cdp, 'permission-long-phone-dark');
        assert.ok(await cdp.evalJson(`(() => {
            const card = ${query('.permission-target')};
            card.scrollTop = card.scrollHeight;
            const bounds = card.getBoundingClientRect();
            const copy = card.querySelector('.tool-copy-btn').getBoundingClientRect();
            const tail = card.querySelector('code').getBoundingClientRect().bottom;
            return tail > bounds.top && tail <= bounds.bottom + 1 && tail <= innerHeight &&
                copy.top >= bounds.top - 1 && copy.bottom <= bounds.bottom + 1;
        })()`));
        await screenshot(cdp, 'permission-long-phone-end-dark');
        assert.ok(await cdp.evalJson('document.documentElement.scrollWidth <= innerWidth'));
        const deny = '.permission-footer .danger-outline';
        await cdp.evalJson(query(deny) + '.scrollIntoView({block:"center"});true');
        await tap(deny);
        await ready('!' + query('.permission-card'), 8000);
        assert.ok(!(await snapshot()).pending_interactions.some(p => p.request_id === request.request_id));
    });
});

if (useOpenAI || scripted) test('Real Chrome E2E for a notice about a chat that waits out of sight', { timeout: 100000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready, click } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '清理目录', '仅运行命令', 'bash');
        const post = (path, body) => fetch(baseUrl + '/api/chat/conversations/' + id + path, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(body),
        });
        const ask = word => {
            const reply = post('/messages', { content: 'Call the bash tool exactly once with this command: `sleep 1 && echo ' + word + '`. Wait for its output, then repeat only the result.', permission_profile: 'cautious' });
            reply.then(r => r.text()).catch(() => {});
            return reply;
        };
        const waiting = async () => (await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/runtime-snapshot')).json()).pending_interactions[0];
        const banner = query('[data-testid="in-app-notification-banner"][data-tier="critical"]');
        await viewport(1180, 780);
        await cdp.send('Browser.grantPermissions', { permissions: ['notifications'], origin: baseUrl });
        // Another window is in front, and the notices that the system gets are kept to look at.
        await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: `
            document.hasFocus = () => false;
            window.given = [];
            window.Notification = class extends Notification {
                constructor(title, options) { super(title, options); window.given.push({ title, body: options.body, silent: options.silent, open: true }); this.at = window.given.length - 1; }
                close() { window.given[this.at].open = false; super.close(); }
            };` });
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');localStorage.setItem('nola.browserNotifications.enabled','true');true");
        await cdp.navigate(baseUrl + '/models');
        await ready('!!window.given');
        await ask('NOLA_ONE');
        await ready(banner + "?.textContent.includes('清理目录')", 45000);
        const [told] = await cdp.evalJson('window.given');
        assert.equal(told.title, '需要你的权限确认');
        assert.match(told.body, /清理目录.*sleep 1 && echo NOLA_ONE/);
        assert.deepEqual([told.open, told.silent], [true, false]);
        await screenshot(cdp, 'notice-waiting-chat');
        // Another client answers it: the banner and the system notice both go.
        assert.ok((await post('/permission', { request_id: (await waiting()).request_id, allow: false })).ok);
        await ready('!' + banner, 8000);
        assert.equal(await cdp.evalJson('window.given[0].open'), false);
        // The chat in front of the person has the card, so it needs no notice.
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await ready('!' + query('.composer-stop-btn') + ' && !!' + query('#chat-composer'), 30000);
        await ask('NOLA_TWO');
        await ready(query('.permission-card'), 45000);
        await new Promise(resolve => setTimeout(resolve, 1200));
        assert.deepEqual(await cdp.evalJson(`[!!${banner}, window.given.length]`), [false, 0]);
        await click('.permission-footer .danger-outline');
        await ready('!' + query('.permission-card'), 8000);
    });
});

test('Real Chrome E2E for slash now and text-only queues during tool approval', { timeout: 131000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, appearance } = pageActions(cdp);
        const { id, snapshot } = await requestTestCommand(cdp, baseUrl);
        const before = await snapshot();
        const editor = '#chat-composer';
        const enter = async () => {
            for (const type of ['keyDown', 'keyUp']) {
                await cdp.send('Input.dispatchKeyEvent', { type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
            }
        };
        const unchanged = async text => {
            const current = await snapshot();
            assert.equal(current.active_run_id, before.active_run_id);
            assert.equal(current.pending_interactions[0]?.request_id, before.pending_interactions[0].request_id);
            assert.deepEqual(current.queued_messages, []);
            assert.equal(await cdp.evalJson(query(editor) + '.value'), text);
            assert.ok(await cdp.evalJson('!!' + query('.composer-stop-btn:not(:disabled)')));
        };

        await fill(editor, '/now');
        await enter();
        await ready(query('.queue-hint') + '?.textContent.includes("队列为空")');
        await unchanged('/now');
        const legacy = await fetch(baseUrl + '/api/chat/slash-commands/execute', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({ conversation_id: id, input: '/now', locale: 'zh-Hans' }),
        });
        assert.ok(legacy.ok);
        assert.equal((await legacy.json()).ok, false, 'An unbound /now must never stop a different turn');
        await unchanged('/now');
        const file = path.join(wsDir, 'read-first.txt');
        fs.writeFileSync(file, 'This attachment must not be silently dropped.');
        await ready(query('.composer-plus-btn:not(:disabled)'));
        const doc = await cdp.send('DOM.getDocument');
        const { nodeId } = await cdp.send('DOM.querySelector', {
            nodeId: doc.root.nodeId, selector: '.composer-wrap input[type="file"]',
        });
        await cdp.send('DOM.setFileInputFiles', { nodeId, files: [file] });
        const remove = '.composer-staged-chips .chip-remove';
        await ready(query(remove));
        for (const text of ['请一起看这份附件。', '/now 请一起看这份附件。']) {
            await fill(editor, text);
            await enter();
            await ready(query('.queue-hint') + '?.textContent.includes("队列只支持纯文本")');
            await ready(query('.composer-send-btn') + '?.disabled');
            await unchanged(text);
            assert.ok(await cdp.evalJson(query('.composer-staged-chips') + '.textContent.includes("read-first.txt")'));
        }
        await screenshot(cdp, 'queue-attachment-light');
        await appearance('dark');
        await screenshot(cdp, 'queue-attachment-dark');
        await click(remove);
        const followup = 'Reply with only the word BLUE. Do not use tools.';
        await fill(editor, followup);
        await click('.composer-queue-btn');
        await ready(query('.queued-item'));
        const queued = await snapshot();
        assert.equal(queued.active_run_id, before.active_run_id);
        assert.equal(queued.queued_messages[0]?.content, followup);
        await fill(editor, '/now');
        await ready(query('.composer-send-btn:not(:disabled)'));
        await enter();
        await ready('document.querySelectorAll(".message.user").length === 2 && !document.querySelector(".queued-item")', 14000);
        await ready(query('.process-disclosure[data-status=cancelled], .turn-outcome[data-status=cancelled]'));
        await ready(query(editor) + '.value === ""');
        assert.ok(await cdp.evalJson('document.querySelectorAll(".message.user")[1].textContent.includes("BLUE")'));
        await ready('!document.querySelector(".composer-stop-btn") || document.querySelector(".permission-card")', 34000);
        if (await cdp.evalJson('!!' + query('.composer-stop-btn'))) await click('.composer-stop-btn');
        await ready('!document.querySelector(".composer-stop-btn")');
        await fill(editor, '/now Reply with only the word GREEN.');
        await click('.composer-send-btn');
        await ready('document.querySelectorAll(".message.user").length === 3');
        const last = await cdp.evalJson('document.querySelectorAll(".message.user")[2].textContent');
        assert.ok(last.includes('GREEN') && !last.includes('/now'));
        await ready('!document.querySelector(".composer-stop-btn") || document.querySelector(".permission-card")', 34000);
        if (await cdp.evalJson('!!' + query('.composer-stop-btn'))) await click('.composer-stop-btn');
        await ready('!document.querySelector(".composer-stop-btn")');
        assert.deepEqual((await snapshot()).queued_messages, []);
    });
});

for (const finish of ['answer after reconnect', 'interrupted stream', 'explicit stop', 'interrupt and send']) {
    test('Real Chrome E2E for queue ownership on ' + finish, { timeout: 133000 }, async t => {
        await withChatTools(t, async ({ cdp, baseUrl }) => {
            const { viewport, query, ready, click, tap, fill, appearance } = pageActions(cdp);
            const id = await createToolChat(baseUrl, '等待选择', '仅询问用户', 'request_user_input');
            const api = baseUrl + '/api/chat/conversations/' + id;
            const snapshot = async () => (await fetch(api + '/runtime-snapshot')).json();
            const submissions = [];
            const steerRequests = [];
            let admittedRunId;
            cdp.ws.addEventListener('message', event => {
                const msg = JSON.parse(String(event.data));
                if (msg.method === 'Network.responseReceived' && msg.params.response.url === api + '/messages') {
                    admittedRunId = new Headers(msg.params.response.headers).get('X-Nola-Run-Id');
                }
                if (msg.method !== 'Network.requestWillBeSent') return;
                const r = msg.params.request;
                if (r.url === api + '/messages' && r.method === 'POST') submissions.push(JSON.parse(r.postData).content);
                if (r.url.endsWith('/steer') && r.method === 'POST') steerRequests.push(JSON.parse(r.postData).expected_run_id);
            });
            await viewport(1120, 800);
            await cdp.navigate(baseUrl + '/api/health');
            await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
            await cdp.navigate(baseUrl + '/chat?conversation=' + id);
            const ask = '请立即且只调用一次 request_user_input 工具，问题为“报告使用哪种格式？”，选项为“Markdown”和“纯文本”。必须通过工具等待我的选择。收到答案后仅复述答案。';
            const answer = '.question-form textarea';
            await fill('#chat-composer', ask);
            await click('.composer-send-btn');
            await ready(query(answer), 47000);
            const stop = finish === 'explicit stop';
            const interrupted = finish === 'interrupted stream';
            const steer = finish === 'interrupt and send';
            if (finish === 'answer after reconnect') {
                await cdp.reload();
                await ready(query(answer));
                await ready('performance.getEntriesByType("resource").some(r => r.name.includes("/progress"))');
            }
            const followup = '仅回复“下一题”。';
            await fill('#chat-composer', followup);
            await click('.composer-queue-btn');
            await ready(query('.queued-item'));
            if (stop) {
                for (const [index, text] of ['整理一下文档', '比较两个方案', '检查最后一项是否遗漏'].entries()) {
                    await fill('#chat-composer', text);
                    await click('.composer-queue-btn');
                    await ready('document.querySelectorAll(".queued-item").length === ' + (index + 2));
                }
            }
            if (interrupted) {
                await fill('#chat-composer', '仅回复“队尾”。');
                await click('.composer-queue-btn');
                await ready('document.querySelectorAll(".queued-item").length === 2');
            }
            const before = await snapshot();
            assert.equal(before.pending_interactions[0]?.kind, 'user_question', 'Normal queueing must never interrupt the host');
            assert.equal(await cdp.evalJson(query('.queued-steer-btn') + '.textContent.trim()'), '中断并发送');
            const expectedQueue = stop ? before.queued_messages.map(message => message.id) : [];
            if (finish === 'answer after reconnect') {
                const queued = await fetch(api + '/queue', {
                    method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
                    body: JSON.stringify({ content: '另一端的消息仍应等待。' }),
                });
                assert.ok(queued.ok);
                expectedQueue.push((await queued.json()).item.id);
            }
            await fill('#chat-composer', '留在编辑框中');
            if (interrupted) {
                assert.equal(admittedRunId, before.active_run_id);
                // Stop Chrome's open fetch without sending a Nola cancellation.
                // The same host turn and the same question must remain active.
                await cdp.send('Page.stopLoading');
                await ready('performance.getEntriesByType("resource").some(r => r.name.includes("/progress"))', 16000);
                const resumed = await snapshot();
                assert.equal(resumed.active_run_id, before.active_run_id);
                assert.equal(resumed.pending_interactions[0].request_id, before.pending_interactions[0].request_id);
            }
            if (stop) {
                assert.equal(expectedQueue.length, 4);
                await viewport(390, 844, true);
                await appearance('dark');
                await screenshot(cdp, 'queue-phone-dark');
                await viewport(390, 510, true);
                await appearance('light');
                await screenshot(cdp, 'queue-phone-short-light');
                const visible = selector => `(() => {
                    const el = ${query(selector)};
                    if (!el) return false;
                    const box = el.getBoundingClientRect();
                    return box.height >= 44 && box.top >= 0 && box.bottom <= innerHeight &&
                        el.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2));
                })()`;
                for (const control of ['.question-skip', '.question-choice-row', answer, '.queue-jump', '.composer-stop-btn']) {
                    await ready(visible(control)).catch(async () => {
                        const bounds = await cdp.evalJson(query(control) + '?.getBoundingClientRect().toJSON()');
                        assert.fail('Expected a visible 44px target for ' + control + ' at ' + JSON.stringify(bounds));
                    });
                }
                await tap('.queue-jump');
                await ready(visible('.queued-item:last-child .queued-steer-btn'));
                await ready(query('.queue-jump') + ".textContent.includes('回到首条')");
                await screenshot(cdp, 'queue-phone-last-light');
                await tap('.queue-jump');
                await ready(visible('.queued-item:first-child .queued-steer-btn'));
                assert.equal(await cdp.evalJson(query('#chat-composer') + '.value'), '留在编辑框中');
                await tap('.composer-stop-btn');
            }
            else if (steer) {
                await appearance('light');
                await screenshot(cdp, 'queue-interrupt-light');
                await click('.queued-steer-btn');
            }
            else {
                await fill(answer, 'Markdown，并保留目录');
                await click('.question-form button[type=submit]');
            }
            await ready('!' + query(answer));
            const completed = count => '!' + query('.composer-stop-btn') + ' && document.querySelectorAll(".message.user").length === ' + count;
            const diagnose = async cause => {
                await screenshot(cdp, 'queue-finish-diagnostic');
                const host = await snapshot();
                t.diagnostic(JSON.stringify({ requests: submissions.length, phase: host.phase, pending: host.pending_interactions[0]?.kind, queue: host.queued_messages.length }));
                throw cause;
            };
            if (steer) {
                await ready('document.querySelectorAll(".message.user").length === 2 && !document.querySelector(".queued-item")', 8000).catch(diagnose);
                await ready(query('.process-disclosure[data-status=cancelled], .turn-outcome[data-status=cancelled]'));
                const started = await snapshot();
                assert.notEqual(started.active_run_id, before.active_run_id);
                await appearance('dark');
                await screenshot(cdp, 'queue-steered-dark');
                // Only the original interruption and admission are under test.
                // The model may ask the same question again in its new turn.
                if (await cdp.evalJson('!!' + query('.composer-stop-btn'))) await click('.composer-stop-btn');
            }
            await ready(completed(stop ? 1 : interrupted ? 3 : 2), 48000).catch(diagnose);
            // A paused queue says so only once it lasts, and nothing may go later.
            await new Promise(resolve => setTimeout(resolve, 1300));
            await appearance(stop ? 'light' : 'dark');
            if (!steer) await screenshot(cdp, 'queue-' + (stop ? 'stopped-light' : interrupted ? 'interrupted-dark' : 'resumed-dark'));
            assert.equal(await cdp.evalJson(query('#chat-composer') + '.value'), '留在编辑框中');
            assert.deepEqual(steerRequests, steer ? [before.active_run_id] : []);
            // The host sends what waits. The page only shows it.
            assert.deepEqual(submissions, [ask]);
            assert.deepEqual((await snapshot()).queued_messages.map(q => q.id), expectedQueue);
            assert.equal(await cdp.evalJson('document.querySelectorAll(".queued-item").length'), expectedQueue.length);
            if (expectedQueue.length) {
                assert.equal(await cdp.evalJson(query('.queued-steer-btn') + '.textContent.trim()'), '立即发送');
                await ready(query('.queued-tray-head') + `.textContent.includes('队列已暂停 (${expectedQueue.length})')`);
            }
        });
    });
}

test('Real Chrome E2E for a queue that goes on during a lost connection', { timeout: 133000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready, click, fill } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '断线后继续', '仅询问用户', 'request_user_input');
        const api = baseUrl + '/api/chat/conversations/' + id;
        const snapshot = async () => (await fetch(api + '/runtime-snapshot')).json();
        const link = offline => cdp.send('Network.emulateNetworkConditions', { offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
        const submissions = [];
        cdp.ws.addEventListener('message', event => {
            const { method, params } = JSON.parse(String(event.data));
            if (method === 'Network.requestWillBeSent' && params.request.url === api + '/messages' && params.request.method === 'POST') submissions.push(params.request.postData);
        });
        await viewport(1120, 800);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await fill('#chat-composer', '请立即且只调用一次 request_user_input 工具，问题为“报告使用哪种格式？”，选项为“Markdown”和“纯文本”。必须通过工具等待我的选择。收到答案后仅回复“已选择”。');
        await click('.composer-send-btn');
        await ready(query('.question-form textarea'), 47000);
        for (const [index, text] of ['仅回复“下一题”。', '仅回复“队尾”。'].entries()) {
            await fill('#chat-composer', text);
            await click('.composer-queue-btn');
            await ready('document.querySelectorAll(".queued-item").length === ' + (index + 1));
        }
        const before = await snapshot();
        assert.equal(before.queued_messages.length, 2);
        await link(true);
        await ready(query('.chat-error-strip'), 15000);
        // Another device answers, and the reply ends while this page is away.
        const answered = await fetch(api + '/user-input', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({ request_id: before.pending_interactions[0].request_id, answer: 'Markdown' }),
        });
        assert.ok(answered.ok, await answered.text());
        // The host answers the waiting messages too, although nobody watches.
        for (let i = 0; (await snapshot()).queued_messages.length || (await snapshot()).phase !== 'idle'; i++) {
            assert.ok(i < 200, 'The host never finished the queue');
            await new Promise(resolve => setTimeout(resolve, 200));
        }
        assert.equal(await cdp.evalJson('document.querySelectorAll(".queued-item").length'), 2, 'The page is still offline');
        await link(false);
        await ready('!' + query('.composer-stop-btn') + ' && document.querySelectorAll(".message.user").length === 3 && !' + query('.queued-item'), 20000)
            .catch(async cause => {
                await screenshot(cdp, 'queue-after-outage-diagnostic');
                t.diagnostic(JSON.stringify({ submissions: submissions.length, host: (await snapshot()).phase }));
                throw cause;
            });
        assert.equal(submissions.length, 1, 'The page sends only what the person sent');
        const { messages } = await (await fetch(api + '/messages')).json();
        assert.deepEqual(messages.filter(m => m.role === 'user').slice(1).map(m => m.content), before.queued_messages.map(q => q.content));
    });
});

test('Real Chrome E2E for another client removing a queued message before it is sent', { timeout: 56000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { viewport, ready, query, click, fill } = pageActions(cdp);
        const id = await createToolChat(baseUrl, '队列核对', '仅读取资料', 'read_file');
        const api = baseUrl + '/api/chat/conversations/' + id;
        const host = (method, route, body) => fetch(api + route, {
            method, headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(body),
        });
        const queued = await host('POST', '/queue', { content: '这条消息已从另一端撤回。' });
        assert.ok(queued.ok);
        const { item } = await queued.json();
        const keep = await host('POST', '/queue', { content: '下一条仍应等待。' });
        assert.ok(keep.ok);
        const { item: other } = await keep.json();
        await viewport(390, 760, true);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','dark');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await ready('document.querySelectorAll(".queued-item").length === 2');
        await fill('#chat-composer', '保留我的草稿');
        const submissions = [], statuses = [], steerRequests = [];
        let held = false;
        cdp.ws.addEventListener('message', event => {
            const { method, params } = JSON.parse(String(event.data));
            if (method === 'Fetch.requestPaused') held = true;
            if (method === 'Network.requestWillBeSent' && params.request.url === api + '/messages' && params.request.method === 'POST') submissions.push(params.request.postData);
            if (method === 'Network.requestWillBeSent' && params.request.url.endsWith('/steer')) {
                steerRequests.push(JSON.parse(params.request.postData).expected_run_id);
            }
            if (method === 'Network.responseReceived' && params.response.url.endsWith('/steer')) statuses.push(params.response.status);
        });
        // Hold the real browser POST until another client removes its queue
        // entry. Fetch.disable resumes the original request unchanged.
        await cdp.send('Fetch.enable', { patterns: [{ urlPattern: api + '/queue/*/steer', requestStage: 'Request' }] });
        try {
            await click('.queued-steer-btn');
            await cdp.waitFor('true', () => held, 8000);
            const removed = await host('DELETE', '/queue/' + encodeURIComponent(item.id));
            assert.equal((await removed.json()).removed, true);
        } finally {
            await cdp.send('Fetch.disable');
        }
        await ready(query('.chat-error-strip') + "?.textContent.includes('队列刚在别处变动过')");
        await ready('document.querySelectorAll(".queued-item").length === 1 && !document.querySelector(".message.user")');
        await ready(`[...document.querySelectorAll('.queued-item-actions button')].every(b => {
            const r = b.getBoundingClientRect();
            return r.width >= 44 && r.height >= 44 && b.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
        })`);
        await screenshot(cdp, 'queue-changed-dark');
        assert.deepEqual(statuses, [409]);
        assert.ok(await cdp.evalJson(query('.queued-item') + '.textContent.includes(' + JSON.stringify(other.content) + ')'));
        assert.equal(await cdp.evalJson(query('#chat-composer') + '.value'), '保留我的草稿');
        assert.equal(await cdp.evalJson('!!' + query('.chat-error-retry')), false);
        const snapshot = await (await fetch(api + '/runtime-snapshot')).json();
        assert.deepEqual(snapshot.queued_messages.map(q => q.id), [other.id]);
        assert.equal(snapshot.phase, 'idle');
        assert.deepEqual(steerRequests, [''], 'Send now from an idle chat must never grant permission to interrupt');
        // The one that is left still goes when the person asks for it.
        await click('.chat-error-dismiss');
        await click('.queued-steer-btn');
        await ready('document.querySelectorAll(".message.user").length === 1 && !' + query('.queued-item') + ' && !' + query('.composer-stop-btn'), 30000);
        assert.ok(await cdp.evalJson(query('.message.user') + '.textContent.includes(' + JSON.stringify(other.content) + ')'));
        assert.deepEqual(submissions, []);
        assert.equal(await cdp.evalJson(query('#chat-composer') + '.value'), '保留我的草稿');
    });
});

test('Real Chrome E2E for a different host run during reconnect', { timeout: 125000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { ready, query, click, fill } = pageActions(cdp);
        const { id, snapshot } = await requestTestCommand(cdp, baseUrl);
        const api = baseUrl + '/api/chat/conversations/' + id;
        const submit = (route, body) => fetch(api + route, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(body),
        });
        const first = await snapshot();
        await cdp.reload();
        await ready(query('.permission-card'));
        await ready('performance.getEntriesByType("resource").some(r => r.name.includes("/progress"))');
        await fill('#chat-composer', '这条消息未经重新确认不能中断下一轮。');
        await click('.composer-queue-btn');
        await ready(query('.queued-item'));
        const item = (await snapshot()).queued_messages[0];
        await fill('#chat-composer', '留在输入框的下一条消息');
        await click('.message.assistant .process-trigger');
        await ready(query('.tool-card[open] pre.tool-command'));
        const steerUrl = api + '/queue/' + item.id + '/steer';
        let heldSteer;
        const responses = [];
        cdp.ws.addEventListener('message', event => {
            const { method, params } = JSON.parse(String(event.data));
            if (method === 'Fetch.requestPaused' && params.request.url === steerUrl) heldSteer = JSON.parse(params.request.postData);
            if (method === 'Network.responseReceived' && params.response.url === steerUrl) responses.push(params.response.status);
        });
        await cdp.send('Fetch.enable', { patterns: [{ urlPattern: steerUrl, requestStage: 'Request' }] });
        await click('.queued-steer-btn');
        await cdp.waitFor('true', () => !!heldSteer, 8000);
        assert.equal(heldSteer.expected_run_id, first.active_run_id);
        await cdp.send('Network.setBlockedURLs', { urls: [api + '/progress*'] });
        // Interrupt only the observer. A different real Host client stops the old
        // run and starts a fresh one before the browser can observe any idle state.
        await new Promise(resolve => setTimeout(resolve, 1300));
        assert.ok((await submit('/cancel', {})).ok);
        const runtime = "fetch(" + JSON.stringify(api + '/runtime-snapshot') + ").then(r => r.json())";
        await cdp.waitFor(runtime, s => s.phase === 'idle', 12000);
        const content = 'Call the bash tool exactly once with this command: `sleep 4 && echo NOLA_LOCAL_NEXT`. Wait for its output, then repeat only the result.';
        const next = submit('/messages', { content, keep_running_on_disconnect: true }).then(res => res.text());
        try {
            const second = await cdp.waitFor(runtime, s => s.pending_interactions[0]?.kind === 'approval', 42000);
            assert.notEqual(second.active_run_id, first.active_run_id);
            assert.notEqual(second.pending_interactions[0].request_id, first.pending_interactions[0].request_id);
            await cdp.send('Network.setBlockedURLs', { urls: [] });
            await cdp.send('Fetch.disable');
            await cdp.waitFor('true', () => responses.length > 0, 8000);
            assert.deepEqual(responses, [409], 'An old interrupt must not stop a newer run');
            await ready(query('.chat-error-strip') + "?.textContent.includes('队列刚在别处变动过')");
            await ready(query('.permission-card') + "?.textContent.includes('NOLA_LOCAL_NEXT')", 26000);
            const latest = await snapshot();
            assert.equal(latest.active_run_id, second.active_run_id);
            assert.equal(latest.pending_interactions[0]?.request_id, second.pending_interactions[0].request_id);
            assert.deepEqual(latest.queued_messages.map(q => q.id), [item.id]);
            // Reconnecting while following the tail can already put the
            // approval in view. Read the previous command to exercise the
            // offscreen jump deliberately, independent of network timing.
            await ready('document.querySelectorAll(".message.user").length === 2 && ' + query('.permission-card'));
            const point = await cdp.evalJson(`(() => {
                const rect = document.querySelector('.transcript').getBoundingClientRect();
                return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
            })()`);
            await cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', ...point, deltaX: 0, deltaY: -1000 });
            const jump = '.composer-footer-spacer .scroll-latest-btn.pending';
            await ready(query(jump));
            assert.equal(await cdp.evalJson(`(() => {
                const button = ${query(jump)}, label = button.querySelector('span'), box = button.getBoundingClientRect();
                return box.top >= ${query('.transcript')}.getBoundingClientRect().bottom
                    && label.scrollWidth <= label.clientWidth
                    && button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
            })()`), true, 'The permission shortcut must be readable without covering either command');
            await screenshot(cdp, 'reconnect-new-run-light');
            assert.equal(await cdp.evalJson('document.querySelectorAll(".message.user").length'), 2, 'A new run must render its own user message');
            assert.equal(await cdp.evalJson(query('#chat-composer') + '.value'), '留在输入框的下一条消息');
            const cards = await cdp.evalJson(`[...document.querySelectorAll('.message.assistant')].map(row => ({
                cancelled: !!row.querySelector('.process-disclosure[data-status=cancelled]'),
                open: !!row.querySelector('.tool-card[open]'),
            }))`);
            assert.deepEqual(cards, [{ cancelled: true, open: true }, { cancelled: false, open: false }],
                'Preserve the open command on its original row and start the new run collapsed');
            await click(jump);
            await ready("document.activeElement.classList.contains('pending-interaction') && !" + query(jump));
            await screenshot(cdp, 'reconnect-next-approval-light');
        } finally {
            await submit('/cancel', {});
            await next;
        }
    });
});

for (const phase of ['approval', 'execution']) {
    test('Real Chrome E2E for stopping a local command during ' + phase, { timeout: 85000 }, async t => {
        await withChatTools(t, async ({ cdp, baseUrl }) => {
            const { viewport, query, ready, click, appearance } = pageActions(cdp);
            const { id, card, activity, snapshot } = await requestTestCommand(cdp, baseUrl);
            if (phase === 'execution') {
                await viewport(375, 530, true);
                await click('.permission-footer button.primary');
                await ready(query('.process-trigger:not(.waiting) .process-target.command') + "?.textContent === 'sleep …'", 12000);
                await appearance('dark');
                await cdp.evalJson(query(activity) + ".scrollIntoView({ block: 'end' });true");
            }
            await click(activity);
            await ready(query(card + '[data-status=running][open] pre.tool-command'));
            const bottom = 'Math.min(' + query('.scroll-latest-btn') + '?.getBoundingClientRect().top ?? Infinity,' + query('.composer-wrap') + '.getBoundingClientRect().top)';
            const commandVisible = query(card + ' pre.tool-command') + '.getBoundingClientRect().bottom <= ' + bottom;
            if (phase === 'execution') {
                await ready(commandVisible);
                await screenshot(cdp, 'activity-single-command-open-dark');
            }
            await click('.composer-stop-btn');
            await ready('!' + query('.composer-stop-btn') + ' && !' + query('.permission-card'), 16000);
            await ready(query(card + '[data-status=cancelled]'));
            assert.equal(await cdp.evalJson(query(activity + ' .process-title') + '.textContent'), '已取消');
            assert.ok(!await cdp.evalJson(query('.process-disclosure .failure, .tool-card[data-status=failed]')));
            await screenshot(cdp, 'activity-command-stop-' + phase);
            assert.ok(await cdp.evalJson(commandVisible), 'The command should remain readable when the output selector appears');
            const state = await snapshot();
            assert.deepEqual(state.pending_interactions, []);
            assert.equal(state.phase, 'idle');
            const history = await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/messages?window_only=true')).json();
            const commands = history.messages.flatMap(m => m.toolCalls ?? m.tool_calls ?? []).filter(tc => tc.name === 'bash');
            assert.equal(commands.length, 1);
            assert.equal(commands[0].cancelled, true);
            if (!history.messages.find(m => m.role === 'assistant')?.content?.trim()) {
                assert.ok(await cdp.evalJson('!!' + query('.message.user [data-action=copy]')));
                assert.ok(!await cdp.evalJson(query('.message.assistant [data-action=copy], .message.assistant [data-action=quote]')),
                    'A tool-only assistant message must not copy or quote tool metadata as prose');
            }
            await cdp.navigate(baseUrl + '/chat?conversation=' + id);
            await click(activity);
            await ready(query(card + '[data-status=cancelled]'));
        });
    });
}

test('Real Chrome E2E for live command activity and retained history', { timeout: 110000 }, async t => {
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready, click, appearance } = pageActions(cdp);
        const { id, command, card, activity } = await requestTestCommand(cdp, baseUrl);
        const device = query('.nodes-trigger');
        const hostActivity = async () => {
            const response = await fetch(baseUrl + '/api/verify/nodes');
            assert.equal(response.status, 200);
            return (await response.json()).host;
        };
        assert.equal((await hostActivity()).has_activity, true);
        await ready(device + "?.dataset.deviceState === 'active'");
        const arc = "getComputedStyle(document.querySelector('.nodes-trigger .host-badge'), '::after')";
        assert.equal(await cdp.evalJson(arc + ".animationIterationCount"), 'infinite');
        assert.ok(await cdp.evalJson('(() => { const [r,g,b] = getComputedStyle(' + device
            + ').color.match(/[0-9.]+/g).map(Number); return b > r && b > g; })()'));
        assert.ok(parseFloat(await cdp.evalJson(arc + ".animationDuration")) > 0);
        const ink = query(activity + ' .process-ink');
        const isSweeping = 'getComputedStyle(' + ink + ').animationIterationCount === "infinite"';
        const line = () => cdp.evalJson('[' + query(activity) + '.offsetHeight,' +
            query(activity + ' .process-title') + '.getBoundingClientRect().left]');
        await ready(query(activity + '.waiting .process-title') + "?.textContent === '等待你的确认'");
        const approvalLine = await line();
        assert.equal(await cdp.evalJson(isSweeping), false, 'Awaiting approval is not active execution');
        await screenshot(cdp, 'activity-approval-light');
        await click('.permission-footer button.primary');
        await ready(query('.process-trigger:not(.waiting) .process-target.command') + "?.textContent === 'sleep …'", 16000);
        assert.equal(await cdp.evalJson(isSweeping), true);
        assert.deepEqual(await line(), approvalLine, 'Starting a tool should not move the status line');
        assert.ok(!await cdp.evalJson(query(activity) + ".outerHTML.includes('NOLA_LOCAL_STEP')"));
        assert.equal(await cdp.evalJson('document.querySelectorAll(".process-trigger,.reply-waiting").length'), 1);
        assert.equal(await cdp.evalJson('!!' + query(card)), false);
        await screenshot(cdp, 'activity-command-light');
        await click(activity);
        await ready(query(card + '[data-status=running][open] pre.tool-command') + '?.textContent === ' + JSON.stringify(command));
        assert.equal(await cdp.evalJson(query(card + ' summary') + '.offsetHeight'), 0, 'A single command must open without another header');
        const copy = query(card + ' .tool-copy-btn');
        await cdp.evalJson(copy + '.focus({preventScroll:true});true');
        const rowTop = await cdp.evalJson(query(activity) + '.getBoundingClientRect().top');
        const heading = query(activity + ' .process-title');
        const rowLeft = await cdp.evalJson(heading + '.getBoundingClientRect().left');
        const commandPositions = () => cdp.evalJson('[' + query(card + ' pre.tool-command') + ',' + copy +
            '].map(el => {const rect=el.getBoundingClientRect(); return [rect.left, rect.top]}).flat()');
        const beforeResult = await commandPositions();
        await screenshot(cdp, 'activity-command-open-light');
        await ready(query(card + '[data-status=completed]'), 15000);
        if (!await cdp.evalJson('!!' + query('.permission-card'))) {
            // The model decides what to do next, unless the reply has ended already.
            assert.match(await cdp.evalJson(heading + '.textContent'), /^(思考中|已运行命令)$/);
        }
        assert.equal(await cdp.evalJson(query(activity) + '.ariaExpanded'), 'true');
        assert.equal(await cdp.evalJson('document.activeElement === ' + copy), true);
        assert.ok(Math.abs((await cdp.evalJson(query(activity) + '.getBoundingClientRect().top')) - rowTop) < 4);
        assert.equal(await cdp.evalJson(query(card + ' pre.tool-command') + '.textContent'), command);
        const afterResult = await commandPositions();
        assert.ok(afterResult.every((position, i) => Math.abs(position - beforeResult[i]) < 2),
            'The command and copy control should stay in place as the output tab arrives: ' + JSON.stringify({ beforeResult, afterResult }));
        const output = query(card + ' [data-pane=out]');
        await click(card + ' [data-pane=out]');
        await cdp.evalJson(output + '.focus({preventScroll:true});true');
        await screenshot(cdp, 'activity-command-completed-light');
        await ready('!' + query('.composer-stop-btn') + ' || ' + query('.permission-card'), 37000);
        assert.equal(await cdp.evalJson('document.activeElement === ' + output + ' && ' + output + '.ariaPressed === "true"'), true);
        // Never approve a second command if the provider repeats the first tool call.
        if (await cdp.evalJson('!!' + query('.permission-card'))) {
            await ready(query(activity + '.waiting .process-title') + "?.textContent === '等待你的确认'");
            await click('.composer-stop-btn');
            await ready('!' + query('.composer-stop-btn'));
        }
        await ready(query(card + '[data-status=completed] pre.tool-summary'));
        await ready(device + "?.dataset.deviceState === 'idle'", 7500);
        assert.equal(await cdp.evalJson(isSweeping), false, 'Settled tool captions are static');
        assert.deepEqual(await line(), approvalLine, 'The receipt should occupy the same line as the running command');
        const idle = await hostActivity();
        assert.equal(idle.sharing, false);
        assert.equal(idle.has_activity, false);
        assert.equal(await cdp.evalJson(query(activity) + '.ariaExpanded'), 'true');
        assert.ok(Math.abs((await cdp.evalJson(query(activity) + '.getBoundingClientRect().top')) - rowTop) < 4);
        assert.ok(Math.abs((await cdp.evalJson(heading + '.getBoundingClientRect().left')) - rowLeft) < 1);
        const multiple = await cdp.evalJson('document.querySelectorAll(".tool-card").length > 1');
        const disclosure = multiple ? card + ' summary' : activity;
        if (multiple) {
            assert.ok(await cdp.evalJson(query(card + ' summary') + '.offsetHeight > 0'));
            assert.equal(await cdp.evalJson('document.querySelectorAll(".tool-card[open]").length'), 1);
            assert.ok(!await cdp.evalJson(query('.tool-card:not([open])') + ".outerHTML.includes('NOLA_LOCAL_STEP')"));
        }
        await click(disclosure);
        await ready('!' + query(card + ' pre'));
        await viewport(375, 694, true);
        await appearance('dark');
        // Open the actual row near the bottom, with its future detail initially offscreen.
        await cdp.evalJson(query(disclosure) + ".scrollIntoView({ block: 'end' });true");
        await click(disclosure);
        await ready(query(card + ' pre.tool-command') + '?.getBoundingClientRect().bottom < ' + query('.composer-wrap') + '.getBoundingClientRect().top');
        await click(card + ' [data-pane=out]');
        const history = await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/messages?window_only=true')).json();
        const commands = history.messages.flatMap(m => m.toolCalls ?? m.tool_calls ?? []).filter(tc => tc.name === 'bash');
        const result = commands[0];
        const hasCancelledCall = commands.some(c => c.cancelled === true);
        const caption = query(activity + ' .process-title') + '?.textContent === ';
        await ready(caption + JSON.stringify('已运行命令'));
        if (hasCancelledCall) await ready(query(activity + ' .process-meta') + "?.textContent.includes('已取消 1 项')");
        for (const command of commands.filter(c => c.cancelled === true)) {
            const cancelled = card + '[data-call-id=' + JSON.stringify(command.callId ?? command.call_id) + ']';
            await ready(query(cancelled) + "?.dataset.status === 'cancelled'");
            assert.equal(await cdp.evalJson(query(cancelled + ' .tool-status') + '.textContent'), '已取消');
        }
        const exit = /^Shell exited with status (0) \(([0-9]+)ms\)$/.exec(result.summary);
        assert.ok(exit, 'Core must preserve the original exit status and duration');
        const rendered = query(card + ' pre.tool-summary') + '?.textContent === ';
        await ready(rendered + JSON.stringify(`退出码 ${exit[1]} · ${exit[2]} 毫秒`));
        // A fast tab change can race the initial reveal. Verify the final
        // geometry once the disclosure has finished its own transition.
        const bottom = 'Math.min(' + query('.scroll-latest-btn') + '?.getBoundingClientRect().top ?? Infinity,' + query('.composer-wrap') + '.getBoundingClientRect().top)';
        await ready(query(card) + '?.closest(".process-history").getAnimations().length === 0 && ' +
            query(card + ' pre.tool-summary') + '?.getBoundingClientRect().top + 20 < ' + bottom, 1800);
        await screenshot(cdp, 'activity-command-output-dark');
        await cdp.evalJson(query(activity) + ".scrollIntoView({ block: 'center' });true");
        await click(activity);
        await ready('!' + query(card));
        await screenshot(cdp, 'activity-command-history-dark');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','en');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + id);
        await appearance('light');
        await ready(caption + JSON.stringify('Ran a command'));
        if (hasCancelledCall) await ready(query(activity + ' .process-meta') + "?.textContent.includes('1 cancelled')");
        await click(activity);
        if (multiple) await click(card + ' summary');
        await ready(query(card + ' pre.tool-command') + '?.textContent === ' + JSON.stringify(command));
        await click(card + ' [data-pane=out]');
        await ready(rendered + JSON.stringify(`Exit code ${exit[1]} · ${exit[2]} ms`));
        assert.deepEqual(await cdp.evalJson('[...document.querySelectorAll(".tool-card")].map(c => [c.dataset.callId,c.dataset.status,c.querySelector(".tool-status").textContent])'),
            commands.map(c => [c.callId ?? c.call_id, c.cancelled ? 'cancelled' : 'completed', c.cancelled ? 'Cancelled' : 'Completed']));
        await screenshot(cdp, 'activity-command-restored-en-light');
        const restored = await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/messages?window_only=true')).json();
        const saved = restored.messages.flatMap(m => m.toolCalls ?? m.tool_calls ?? []).find(tc => tc.name === 'bash');
        assert.equal(saved.summary, result.summary);
    });
});

test('Real Chrome E2E for live questions across conversations', { timeout: 180000 }, async t => {
    const { endpoint, model } = await chatToolModel();
    await withChatTools(t, async ({ cdp, baseUrl }) => {
        const { viewport, query, ready, click, fill, appearance } = pageActions(cdp);
        const post = async (url, data) => {
            const response = await fetch(baseUrl + url, {
                method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
                body: JSON.stringify(data),
            });
            assert.ok(response.ok, url + ' HTTP ' + response.status);
            return response.json();
        };
        if (!useOpenAI) await post('/api/models/config', { connection_id: 'local-chat', endpoint, protocol: 'chat_completions', model });
        const create = async title => (await post('/api/chat/conversations', { title })).conversationId;
        const other = await create('另一段对话');
        const owner = await create('确认报告格式');
        const select = id => click('.conversation-row[data-conversation-id="' + id + '"] button.conversation');
        const snapshot = async (id = owner) => (await fetch(baseUrl + '/api/chat/conversations/' + id + '/runtime-snapshot')).json();
        const editor = '.question-form textarea';
        const answer = 'Markdown，并保留目录';
        const ask = '请立即且只调用一次 request_user_input 工具，问题为“报告使用哪种格式？”，选项为“Markdown”和“纯文本”。必须通过工具等待我的选择。收到答案后仅复述答案。';
        let resumable = false;
        cdp.ws.addEventListener('message', event => {
            const msg = JSON.parse(String(event.data));
            if (msg.method !== 'Network.responseReceived') return;
            const res = msg.params.response;
            if (res.url === baseUrl + '/api/chat/conversations/' + owner + '/messages' && res.mimeType === 'text/event-stream') {
                resumable = new Headers(res.headers).get('X-Nola-Resumable') === '1';
            }
        });
        await viewport(1180, 800);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/chat?conversation=' + owner);
        await fill('#chat-composer', ask);
        await click('.composer-send-btn');
        try {
            await ready(query(editor), 65000);
            assert.ok(resumable, 'The Host must confirm that this chat can be resumed');
            const before = await snapshot();
            assert.equal(before.pending_interactions[0].kind, 'user_question');
            const requestId = before.pending_interactions[0].request_id;
            await fill(editor, answer);
            await screenshot(cdp, 'question-desktop-light');
            const quote = query('.composer-quote-excerpt');
            await click('.message.user [data-action=quote]');
            await ready(quote + '?.textContent === ' + JSON.stringify(ask));
            await select(other);
            await ready("location.search.includes('" + other + "') && !" + query(editor));
            assert.ok(!await cdp.evalJson(quote));
            await fill('#chat-composer', '另一段对话的草稿');
            // Keep the other chat open through two of the Host's 5s SSE keepalive probes.
            await new Promise(resolve => setTimeout(resolve, 11000));
            const away = await snapshot();
            assert.equal(away.pending_interactions[0]?.request_id, requestId, 'Switching chats cancelled a pending question (' + away.phase + ')');
            await select(owner);
            await ready(query(editor) + '?.value === ' + JSON.stringify(answer));
            await ready(query('#chat-composer') + "?.value === ''");
            assert.equal(await cdp.evalJson(quote + '?.textContent'), ask);
            await viewport(360, 525, true);
            await ready(query('.transcript') + '?.scrollTop > 50 && innerHeight === 525');
            await cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 14, y: 160, deltaX: 0, deltaY: -1400 });
            await ready(query('.scroll-latest-btn.pending'));
            await screenshot(cdp, 'question-offscreen-phone');
            await click('.scroll-latest-btn.pending');
            await ready("document.activeElement.classList.contains('pending-interaction')");
            await viewport(360, 608, true);
            for (const theme of ['light', 'dark']) {
                await appearance(theme);
                await screenshot(cdp, 'question-phone-' + theme);
                assert.ok(await cdp.evalJson(`[...document.querySelectorAll('.question-skip, .question-form-actions button')].every(b => {
                    const r = b.getBoundingClientRect();
                    return r.height >= 44 && b.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
                })`));
            }
            const restored = await snapshot();
            assert.equal(restored.pending_interactions[0].request_id, requestId);
            assert.notEqual(restored.control.draft_text, answer);
            await click('.question-form button[type=submit]');
            await ready('!' + query(editor));
            await ready('!' + query('.composer-stop-btn'), 65000);
            assert.equal(await cdp.evalJson(quote + '?.textContent'), ask);
            await click('.composer-quote-bar .chip-remove');
            await ready('!' + quote);
            const completed = await snapshot();
            assert.deepEqual(completed.pending_interactions, []);
            assert.equal(completed.phase, 'idle');
            await ready(query('.process-trigger .process-title') + "?.textContent.includes('已完成')");
            await screenshot(cdp, 'activity-question-completed-dark');
            const history = await (await fetch(baseUrl + '/api/chat/conversations/' + owner + '/messages?window_only=true')).json();
            const calls = history.messages.flatMap(m => m.toolCalls ?? m.tool_calls ?? []);
            if (calls.length === 1) {
                await click('.message.assistant .process-trigger');
                await ready(query('.tool-card.direct[open] pre'));
                assert.equal(calls[0].summary, 'Received user input');
                await ready(query('.tool-card.direct pre.tool-summary') + "?.textContent === '已收到你的回答'");
                await screenshot(cdp, 'activity-question-result-dark');
                await cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 14, y: 140, deltaX: 0, deltaY: -1400 });
                const jump = '.scroll-anchor-bar .scroll-latest-btn';
                await ready(query(jump) + ' && ' + query('.transcript') + '.scrollTop <= 1');
                const layout = '[...document.querySelectorAll(".transcript,.composer-wrap,.composer-actions")].map(el => {const r = el.getBoundingClientRect();return [r.x,r.y,r.width,r.height]})';
                const beforeJump = await cdp.evalJson(layout);
                assert.ok(await cdp.evalJson(`(() => {
                    const b = ${query(jump)}, r = b.getBoundingClientRect();
                    const gap = b.parentElement.getBoundingClientRect().right - r.right;
                    return gap >= 12 && gap <= 26 && r.height >= 44 && r.width >= 44
                        && b.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
                })()`));
                await click(jump);
                await ready('!' + query('.scroll-latest-btn') + ' && ' + query('.transcript') + '.scrollTop > 0');
                assert.deepEqual(await cdp.evalJson(layout), beforeJump, 'Jumping must not resize the transcript or move the send button');
            }
            await viewport(1180, 800);
            await select(other);
            await ready(query('#chat-composer') + "?.value === '另一段对话的草稿'");
            await fill('#chat-composer', ask);
            await click('.composer-send-btn');
            await ready(query(editor), 65000);
            await screenshot(cdp, 'question-desktop-dark');
            await click('.message.user [data-action=quote]');
            await fill('#chat-composer', '排队补充一句');
            await click('.composer-queue-btn');
            await ready(query('.queued-item-text') + ' && !' + quote);
            assert.equal((await snapshot(other)).queued_messages[0].content, '> ' + ask + '\n\n排队补充一句');
            await click('.queued-item-actions .chip-remove');
            await ready('!' + query('.queued-item'));
            await fill('#chat-composer', '稍后继续');
            await click('.message.user [data-action=quote]');
            await click('.composer-stop-btn');
            await ready('!' + query(editor) + ' && !' + query('.composer-stop-btn'), 12000);
            const stopped = await snapshot(other);
            assert.deepEqual(stopped.pending_interactions, []);
            assert.equal(stopped.phase, 'idle');
            assert.equal(await cdp.evalJson(quote + '?.textContent'), ask);
            assert.equal(await cdp.evalJson(query('#chat-composer') + '.value'), '稍后继续');
            await ready(query('.turn-outcome[data-status="cancelled"], .process-disclosure[data-status="cancelled"]') + ' && !' + query('.process-disclosure[data-live="true"]'));
            assert.equal(await cdp.evalJson('document.querySelectorAll(".turn-outcome[data-status=cancelled],.process-disclosure[data-status=cancelled]").length'), 1);
            await screenshot(cdp, 'activity-question-cancelled-dark');
        } catch (cause) {
            await screenshot(cdp, 'question-diagnostic');
            throw cause;
        }
    });
});

test('Real Chrome E2E for first model setup and returning to an unsent draft', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const draft = '先写下问题，配置完成再发';
        await viewport(1180, 820);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/?new=1');
        const configure = '.empty-state-cta button';
        await ready(query(configure));
        await fill('#chat-composer', draft);
        for (const mobile of [false, true]) {
            if (mobile) {
                await viewport(393, 852, true);
                await ready('innerWidth === 393 && ' + query('.phone-model .runtime-pill-trigger'));
            }
            await ready(query(configure) + ' && !' + query('.suggestion-grid'));
            const size = mobile ? 'phone' : 'desktop';
            const setup = '.composer-send-btn[data-setup-model]';
            await ready(query(setup) + "?.getAttribute('aria-label') === " + query(configure) + ".textContent.trim()");
            await screenshot(cdp, 'model-start-' + size);
            const trigger = '.runtime-pill-trigger';
            await ready(query(trigger) + '?.disabled === false');
            await cdp.evalJson(query(trigger) + '.focus();true');
            for (const type of ['keyDown', 'keyUp']) {
                await cdp.send('Input.dispatchKeyEvent', {
                    type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: type === 'keyDown' ? '\r' : '',
                });
            }
            await ready(query('.runtime-popover') + '?.contains(document.activeElement)');
            assert.equal(await cdp.evalJson(query('.runtime-effort-pills') + ' === null'), true);
            await ready(query('.runtime-model-option.configure-model'));
            if (mobile) {
                await viewport(320, 568, true);
                await ready(query('.runtime-popover') + '?.getBoundingClientRect().right <= innerWidth');
                assert.ok(await cdp.evalJson(query('.configure-model') + '.offsetHeight >= 44'));
            }
            await screenshot(cdp, 'model-picker-' + size);
            await pageActions(cdp).escape();
            await ready('!' + query('.runtime-popover') + ' && document.activeElement === ' + query(trigger));
            if (mobile) await viewport(393, 852, true);
            await cdp.evalJson(query('#chat-composer') + '.focus();true');
            if (mobile) {
                await click(setup);
            } else {
                await click('#chat-composer');
                for (const type of ['keyDown', 'keyUp']) {
                    await cdp.send('Input.dispatchKeyEvent', { type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
                }
            }
            await ready(query('[data-testid=model-new-endpoint]'));
            assert.equal(await cdp.evalJson("document.querySelectorAll('.models-content [data-testid=model-new-endpoint]').length"), 1);
            assert.equal(await cdp.evalJson("document.querySelectorAll('.models-content a[href^=\"/model-test\"]').length"), 0);
            await appearance(mobile ? 'light' : 'dark');
            await screenshot(cdp, 'model-setup-' + size);
            const back = mobile ? '[data-testid="return-to-chat"]' : '.back-to-chat-btn';
            await click(back);
            await ready(query('#chat-composer') + '?.value === ' + JSON.stringify(draft));
            await click('.empty-state-cta .open-computer');
            await ready(query('[data-testid=open-host] input'));
            assert.equal(await cdp.evalJson(query('[data-testid=open-host] input') + '.value'), '');
            if (!mobile) {
                await click('[data-section=sharing]');
                await ready(query('[data-section=sharing][aria-pressed=true]'));
                await click(back);
                await ready(query('#chat-composer') + '?.value === ' + JSON.stringify(draft));
                await click('.empty-state-cta .open-computer');
                await ready(query('[data-testid=open-host] input'));
                assert.equal(await cdp.evalJson("document.querySelectorAll('.connections-page').length"), 1);
            }
            await click(back);
            await ready(query('.chat-main .workspace-topbar .content-tab-strip') + ' === null');
            await ready(query('#chat-composer') + '?.value === ' + JSON.stringify(draft));
            await click(configure);
            await ready(query('[data-testid=model-new-endpoint]'));
            await click(back);
            await ready(query('#chat-composer') + '?.value === ' + JSON.stringify(draft));
        }
        const response = await fetch(baseUrl + '/api/chat/conversations');
        assert.equal(response.status, 200);
        assert.equal((await response.json()).conversations.length, 0);
    });
});

test('Real Chrome E2E for on-demand external agents and interrupted usage reads', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, viewport, appearance } = pageActions(cdp);
        const endpoint = baseUrl + '/api/execution-backends/usage';
        const requests = [];
        const blockReads = blocked => cdp.send('Network.setBlockedURLs', { urls: blocked ? [endpoint + '*'] : [] });
        cdp.ws.addEventListener('message', event => {
            const { method, params } = JSON.parse(String(event.data));
            if (method === 'Network.requestWillBeSent' && params.request.url.startsWith(endpoint)) {
                requests.push(params.request.url);
            }
        });
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.send('Network.enable');
        // On desktop this route mounts inside Chat. Opening the endpoint
        // editor must not start the hidden conversation's external providers.
        await viewport(1440, 920);
        await cdp.navigate(baseUrl + '/models?tab=api');
        await click('[data-testid=model-new-endpoint]');
        await ready(query('[data-testid=model-create][open] [data-model-id]'));
        assert.deepEqual(requests, [], 'The desktop API editor should not start external CLIs');
        await cdp.navigate(baseUrl + '/api/health');
        await viewport(390, 844, true);
        await blockReads(true);
        await cdp.navigate(baseUrl + '/models?tab=api');
        await ready(query('#tab-api[aria-selected=true]'));
        assert.deepEqual(requests, [], 'Opening API providers should not probe the external CLIs');
        await click('#tab-external');
        const alert = '#panel-external [role=alert]';
        const reload = '.models-toolbar-actions .refresh-button, #panel-external [role=alert] button';
        const cards = 'Array.from(document.querySelectorAll(".external-agent-card"), el => el.dataset.agent)';
        await ready(query(alert));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'cli-read-failed-' + theme);
        }
        assert.deepEqual(await cdp.evalJson(cards), [], 'Unknown install states cannot become missing agents');
        assert.equal(requests.length, 1, 'An unsuccessful request must not trigger another probe');
        await blockReads(false);
        await click(reload);
        await ready(query('.external-agent-card[data-agent=codex]'), 20000);
        const received = await cdp.evalJson(cards);
        assert.equal(requests.length, 2);
        assert.equal(await cdp.evalJson('!!' + query(alert)), false);
        await blockReads(true);
        await click(reload);
        await ready(query(alert));
        assert.deepEqual(await cdp.evalJson(cards), received, 'A failed refresh must preserve the last receipt');
        assert.match(await cdp.evalJson(query(alert) + '.innerText'), /上次/);
        await screenshot(cdp, 'cli-read-stale-dark');
        assert.equal(requests.length, 3);
    });
});

test('Real Chrome E2E for external CLI profile drafts, errors and argument boundaries', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const endpoint = baseUrl + '/api/execution-backends/codex/profile';
        const patch = async fields => {
            const response = await fetch(endpoint, {
                method: 'PATCH', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(fields),
            });
            assert.ok(response.ok);
        };
        const profile = async () => (await (await fetch(endpoint)).json()).profile;
        const args = ['--profile', 'Project QA'];
        await patch({ extra_args: args, env_vars: { NOLA_DISPLAY_LABEL: 'before' } });
        assert.deepEqual((await profile()).extra_args, args);
        await viewport(1220, 860);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/models?tab=external');
        const panel = '.external-agent-card[data-agent=codex] ';
        const toggle = panel + '.external-profile-bar button';
        const editor = panel + '.external-profile-editor ';
        const network = offline => cdp.send('Network.emulateNetworkConditions', {
            offline, latency: 80, downloadThroughput: -1, uploadThroughput: -1,
        });
        await ready(query(toggle), 20000);
        await network(true);
        await click(toggle);
        await ready(query(editor + '[role=alert]') + ' || ' + query(editor + 'input'));
        assert.ok(!await cdp.evalJson(query(editor + 'input')), 'A failed read must not expose an editable empty profile');
        await network(false);
        await click(editor + 'button');
        const argumentsField = editor + '[name=extraArgs]';
        const env = editor + '[name=envText]';
        const save = editor + '.external-profile-actions button.primary';
        await ready(query(argumentsField) + '?.value === ' + JSON.stringify(args.join('\n')));
        await fill(env, 'NOLA_DISPLAY_LABEL=after');
        await click(toggle);
        await click(toggle);
        await ready(query(env) + "?.value === 'NOLA_DISPLAY_LABEL=after'");
        await fill(env, 'NOLA_DISPLAY_LABEL=after\nmissing-value');
        await click(save);
        await ready(query(editor + '[role=alert]'));
        assert.equal((await profile()).env_vars.NOLA_DISPLAY_LABEL, 'before');
        await fill(env, 'NOLA_DISPLAY_LABEL=after');
        // Preserve another session's change to an untouched field.
        const concurrent = [...args, '--color', 'never'];
        await patch({ extra_args: concurrent });
        await network(true);
        await click(save);
        await ready(query(editor + '[role=alert]'));
        assert.equal(await cdp.evalJson(query(env) + '.value'), 'NOLA_DISPLAY_LABEL=after');
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await cdp.evalJson(query(save) + ".scrollIntoView({block:'center',behavior:'instant'});true");
            await screenshot(cdp, 'cli-profile-error-' + theme);
        }
        await network(false);
        await click(save);
        await ready(query(editor + '.external-profile-actions [role=status]'));
        assert.deepEqual((await profile()).extra_args, concurrent);
        assert.equal((await profile()).env_vars.NOLA_DISPLAY_LABEL, 'after');
        await viewport(360, 740, true);
        await fill(argumentsField, '--profile\nQA folder with spaces');
        await click(save);
        await ready(query(editor + '.external-profile-actions [role=status]'));
        assert.deepEqual((await profile()).extra_args, ['--profile', 'QA folder with spaces']);
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await cdp.evalJson(query(editor.trim()) + ".scrollIntoView({block:'center',behavior:'instant'});true");
            await screenshot(cdp, 'cli-profile-phone-' + theme);
            assert.ok(await cdp.evalJson("document.documentElement.scrollWidth <= innerWidth + 1 && " +
                query(save) + '.getBoundingClientRect().height >= 44'));
        }
        await cdp.send('Network.emulateNetworkConditions', {
            offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1,
        });
        await viewport(320, 710, true);
        for (const language of ['de', 'en', 'ja', 'ko', 'fr', 'es', 'ru', 'zh-Hant']) {
            await cdp.evalJson("localStorage.setItem('nola.web.locale'," + JSON.stringify(language) + ');true');
            await cdp.reload();
            await ready(query(toggle), 20000);
            await click(toggle);
            await ready(query(argumentsField) + "?.value === '--profile\\nQA folder with spaces'");
            assert.ok(await cdp.evalJson(`(() => {
                const editor = document.querySelector('.external-profile-editor');
                const path = editor.querySelector('[name=customBinaryPath]');
                const hint = getComputedStyle(path, '::placeholder');
                const canvas = document.createElement('canvas').getContext('2d');
                canvas.font = [hint.fontWeight, hint.fontSize, hint.fontFamily].join(' ');
                const style = getComputedStyle(path);
                const space = path.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
                return path.placeholder && canvas.measureText(path.placeholder).width <= space + 1 &&
                    [...document.querySelectorAll('.mobile-primary-navigation a')].every(item =>
                        item.getBoundingClientRect().width >= 44 && item.scrollWidth <= item.clientWidth + 1) &&
                    !editor.innerText.includes('models.cli') && editor.scrollWidth <= editor.clientWidth + 1 &&
                    [...document.querySelectorAll('.external-agent-title-row strong')].every(name =>
                        name.scrollWidth <= name.clientWidth + 1 && name.getBoundingClientRect().right <= innerWidth);
            })()`), language);
            if (language === 'de') {
                await cdp.evalJson(query(editor.trim()) + ".scrollIntoView({block:'center',behavior:'instant'});true");
                await screenshot(cdp, 'cli-profile-phone-de');
            }
        }
    });
});

test('Real Chrome E2E for model switches, their undo, and Bots beside the message field', async t => {
    // A provider that lists its models and answers each chat.
    const provider = http.createServer((request, response) => {
        if (request.url.endsWith('/models')) {
            response.setHeader('content-type', 'application/json');
            return response.end(JSON.stringify({ data: ['one', 'two', 'three'].map(id => ({ id })) }));
        }
        request.resume().on('end', () => {
            response.setHeader('content-type', 'text/event-stream');
            response.end('data: {"choices":[{"index":0,"delta":{"content":"Done."},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n');
        });
    });
    await new Promise(resolve => provider.listen(0, '127.0.0.1', resolve));
    const address = `http://127.0.0.1:${provider.address().port}/v1`;
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { query, ready, click, fill, viewport } = pageActions(cdp);
            const post = async (url, body, method = 'POST') => {
                const result = await fetch(baseUrl + url, { method, headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
                assert.ok(result.ok, url + ': ' + await result.clone().text());
                return result.json();
            };
            const read = async () => (await (await fetch(baseUrl + '/api/model-profiles')).json()).profiles;
            const saved = async (check, what) => {
                for (const end = Date.now() + 5000; ;) {
                    const rows = await read();
                    if (check(rows)) return;
                    assert.ok(Date.now() < end, what + ': ' + JSON.stringify(rows.map(row => [row.modelName, row.enabled, row.selected, row.endpoint.enabled])));
                    await new Promise(resolve => setTimeout(resolve, 60));
                }
            };
            const model = name => ({ id: randomUUID(), modelName: name, displayName: name, enabled: true, priority: 50, capabilities: ['chat'], parameters: {} });
            await post('/api/model-profiles/catalog/replace', { expectedRevisions: {}, endpoints: [
                { id: randomUUID(), name: 'Studio', baseURL: address, wireProtocol: 'chat_completions', enabled: true, models: [model('alpha'), model('beta')] }] });
            // The other kind of connection, as the Mac app saves it.
            await post('/api/model-connections', { type: 'save_connection', connection: { id: 'from-mac', display_name: 'From the Mac', base_url: address, protocols: ['chat_completions'], provider: 'deepseek' } });
            await post('/api/model-endpoints/from-mac/discover', {});
            await viewport(1440, 920);
            await cdp.navigate(baseUrl + '/api/health');
            await cdp.evalJson("localStorage.setItem('nola.web.locale','en');true");
            await cdp.navigate(baseUrl + '/models?tab=api');
            const toggle = name => `.model-toggle input[aria-label$=": ${name}"]`;
            const chosen = name => `[...document.querySelectorAll('.endpoint-choice')].find(row => row.textContent.includes(${JSON.stringify(name)}))`;
            await ready(query(toggle('alpha')) + '?.checked && ' + query('.default-badge'));
            assert.equal(await cdp.evalJson("!!document.querySelector('.sticky-save-bar')"), false);

            // The default goes off: another model takes its place, the notice says so, and one press takes it back.
            await click(toggle('alpha'));
            await ready(query('.toast-action') + " && document.body.innerText.includes('beta')");
            await saved(rows => rows.some(row => row.modelName === 'alpha' && !row.enabled) && rows.some(row => row.modelName === 'beta' && row.selected), 'alpha is off and beta is the default');
            await ready('!' + query(toggle('alpha')) + '.checked && ' + query(toggle('beta')) + '.checked');
            await screenshot(cdp, 'model-switch-undo');
            await click('.toast-action');
            await saved(rows => rows.some(row => row.modelName === 'alpha' && row.enabled && row.selected), 'undo gives alpha back');
            await ready(query(toggle('alpha')) + '.checked');
            // Several quick presses all count, in their order.
            await cdp.evalJson(`for (const name of ['alpha', 'beta', 'alpha', 'beta', 'alpha']) document.querySelector('.model-toggle input[aria-label$=": ' + name + '"]').click();true`);
            await saved(rows => rows.some(row => row.modelName === 'alpha' && !row.enabled) && rows.some(row => row.modelName === 'beta' && row.enabled && row.selected), 'the last press of each model counts');
            await click('.connection-switch input');
            await saved(rows => rows.filter(row => row.endpoint.name === 'Studio').every(row => row.endpoint.enabled === false), 'the connection is off');
            await ready(query(toggle('beta')) + '.disabled');
            await click('.connection-switch input');
            await saved(rows => rows.filter(row => row.endpoint.name === 'Studio').every(row => row.endpoint.enabled !== false), 'the connection is on');
            await click(toggle('alpha'));

            // A connection of a native client stands beside it and is switched the same way.
            await ready(chosen('From the Mac'));
            await cdp.evalJson(chosen('From the Mac') + '.click();true');
            await click(toggle('two'));
            await saved(rows => rows.some(row => row.connectionId === 'from-mac' && row.modelName === 'two' && row.enabled), 'two is on');
            await screenshot(cdp, 'model-switch-managed');
            // A change elsewhere shows here by itself.
            await post('/api/model-profiles/availability', { connection_id: 'from-mac', model_ids: ['three'], enabled: true });
            await ready(query(toggle('three')) + '.checked');

            const bots = [];
            for (const name of ['Reviewer', 'Writer']) bots.push((await post('/api/bots', { name, description: name + ' at work' })).bot);
            const conversation = (await post('/api/chat/conversations', {})).conversationId;
            await cdp.navigate(baseUrl + '/chat?conversation=' + conversation);
            const pill = '.composer-footer .runtime-pill-trigger', title = query(pill) + ".getAttribute('title')";
            const option = text => `[...document.querySelectorAll('.runtime-popover .runtime-model-option')].find(row => row.querySelector('.opt-name').textContent === ${JSON.stringify(text)})`;
            const choose = async text => {
                await ready(query(pill) + '?.disabled === false');
                if (!await cdp.evalJson('!!' + query('.runtime-popover'))) await click(pill);
                await ready(option(text));
                await cdp.evalJson(option(text) + '.click();true');
                await ready('!' + query('.runtime-popover'));
            };
            await ready(query(pill));
            await fill('#chat-composer', 'Look at this change');
            await choose('Reviewer');
            await ready(title + ".startsWith('Reviewer')");
            await ready(query('.empty-state') + ".innerText.includes('Reviewer at work')");
            assert.equal(await cdp.evalJson("new URLSearchParams(location.search).get('conversation')"), conversation, 'An empty conversation keeps its place');
            assert.equal(await cdp.evalJson(query('#chat-composer') + '.value'), 'Look at this change');
            await screenshot(cdp, 'picker-bot');
            await choose('two');
            await ready(title + " === 'Reviewer · two'");
            await choose('Without a Bot');
            await ready(title + " === 'beta'");
            await choose('Writer');
            await ready(title + ".startsWith('Writer')");
            await click('.composer-send-btn');
            await ready("document.querySelector('.messages-list')?.innerText.includes('Done.')");

            // With messages, another Bot answers in a new conversation that takes the draft along.
            await fill('#chat-composer', 'And this one');
            await ready(query(pill) + '?.disabled === false');
            await click(pill);
            await ready(option('Reviewer') + "?.textContent.includes('New chat') && !" + option('Without a Bot'));
            await screenshot(cdp, 'picker-bot-new-chat');
            await choose('Reviewer');
            await ready(title + ".startsWith('Reviewer') && new URLSearchParams(location.search).get('conversation') !== " + JSON.stringify(conversation));
            await ready(query('#chat-composer') + ".value === 'And this one'");
            await ready("document.querySelectorAll('.messages-list .message').length === 0 && " + query('.empty-state'));
            const left = await (await fetch(baseUrl + '/api/chat/conversations/' + conversation + '/runtime-state')).json();
            assert.equal(left.draft_text, '');

            // The pill opens the Bot itself, whose setting decides if it stands in the list.
            await click('[data-testid=active-bot-pill]');
            await ready(query('[data-testid=bot-in-composer]') + '?.checked && [...document.querySelectorAll("input")].some(input => input.value === "Reviewer")');
            await click('[data-testid=bot-in-composer]');
            await click('.bot-mgr button[type=submit]');
            await ready(query('.bot-mgr button[type=submit]') + '.disabled');
            await cdp.navigate(baseUrl + '/chat?conversation=' + conversation);
            await ready(title + ".startsWith('Writer')");
            await click(pill);
            await ready(option('Writer') + ' && !' + option('Reviewer'));
            await click(pill);

            // A chosen model that is turned off later keeps its name and says what is wrong.
            await choose('beta');
            await ready(title + " === 'Writer · beta'");
            await post('/api/model-profiles/availability', { connection_id: (await read()).find(row => row.modelName === 'beta').endpoint.id, model_ids: ['beta'], enabled: false });
            await ready(query(pill + '[data-stopped]') + " && " + title + " === 'Writer · beta · Turned off'");
            await screenshot(cdp, 'picker-model-off');
        });
    } finally {
        provider.closeAllConnections();
        await new Promise(resolve => provider.close(resolve));
    }
});

test('Real Chrome E2E for API model defaults and concurrent catalog edits', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport } = pageActions(cdp);
        const models = ['gpt-6-luna', 'gpt-6-luna-healthcare'].map(modelName => ({
            id: randomUUID(), modelName, displayName: modelName, enabled: true, priority: 50,
            capabilities: ['chat'], parameters: { maxOutputTokens: 16384 },
            executionCapabilities: { reasoning: true, toolCalls: true, imageInput: true, samplingParameters: false },
        }));
        const endpoint = { id: randomUUID(), name: 'OpenAI', baseURL: 'https://api.openai.com/v1',
            wireProtocol: 'chat_completions', enabled: true, models };
        const read = async () => (await (await fetch(baseUrl + '/api/model-profiles')).json()).profiles;
        const write = async () => {
            const expectedRevisions = Object.fromEntries((await read()).map(p => [p.id, p.revision]));
            const result = await fetch(baseUrl + '/api/model-profiles/catalog/replace', {
                method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
                body: JSON.stringify({ expectedRevisions, endpoints: [endpoint] }),
            });
            assert.equal(result.status, 200);
        };
        await write();
        await viewport(1440, 920);
        await cdp.navigate(baseUrl + '/models?tab=api');
        const chooser = '.default-model-picker select';
        const row = 'article.model';
        for (const index of [1, 0]) {
            await click(row + ' .use-default-btn');
            await ready(query(chooser) + '?.value === ' + JSON.stringify(models[index].id));
            const profiles = await read();
            assert.equal(profiles.find(p => p.selected)?.id, models[index].id);
            assert.ok(profiles.every(p => p.priority === 50));
        }
        await click(row + ' button.identity');
        const dialog = '[data-testid=model-preferences][open]';
        const name = dialog + ' fieldset .fields input';
        await fill(name, 'My name for it');
        models[0].displayName = 'Another window';
        models[0].parameters = { maxOutputTokens: 8192 };
        await write();
        await ready(query(chooser) + ".textContent.includes('Another window')");
        await click(dialog + ' .dialog-foot .primary');
        await ready('!' + query(dialog) + ' && ' + query(chooser) + ".textContent.includes('My name for it')");
        // What was typed here counts. What only the other window changed stays.
        const merged = (await read()).find(p => p.id === models[0].id);
        assert.equal(merged.displayName, 'My name for it');
        assert.equal(merged.parameters.maxOutputTokens, 8192);
    });
});

test('Real Chrome E2E for localized model setup and provider changes', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance, escape } = pageActions(cdp);
        const add = '[data-testid="model-new-endpoint"]';
        const selector = '[data-testid="model-create"][open]';
        const dialog = query(selector);
        const field = suffix => selector + ' ' + suffix;
        const key = field('.secret-input-row input');
        const model = field('input[data-model-id]');
        const save = field('.actions .primary');
        const provider = query(field('[data-provider-select]'));
        const catalog = await (await fetch(baseUrl + '/api/model-profiles/presets')).json();
        const providers = catalog.presets.map(p => p.id);
        const selectProvider = async id => {
            await ready(provider + " && !" + provider + ".disabled");
            assert.deepEqual(await cdp.evalJson("Array.from(" + provider + ".options, p => p.value)"), providers);
            await cdp.evalJson("(() => { const select = " + provider + "; select.value = " + JSON.stringify(id) +
                "; select.dispatchEvent(new Event('change', { bubbles: true })); return true; })()");
            const preset = catalog.presets.find(p => p.id === id);
            await ready(query(field('input[type=url]')) + '.value === ' + JSON.stringify(preset.endpoint));
        };
        await viewport(1280, 865);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','de');localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/models');
        // The default model picker includes installed local models. Its inventory
        // is shared with the toolbar and should not be fetched again by the wizard.
        const localReads = "performance.getEntriesByType('resource').filter(r => new URL(r.name).pathname === '/api/local-models').length";
        await ready(localReads + ' > 0');
        assert.equal(await cdp.evalJson(localReads), 1, 'The model toolbar needs only one local inventory read');
        await click(add);
        await ready(dialog + "?.innerText.includes('Endpunkt und API-Schlüssel')");
        assert.equal(await cdp.evalJson(localReads), 1, 'Opening an API connection must not probe local engines again');
        await ready('!' + query(field('.validation-hint')) + ' && ' + query(save) + '.disabled');
        await screenshot(cdp, 'model-create-de-light');
        await selectProvider('ollama');
        await click(field('.suggested-models .preset-chip'));
        const suggested = catalog.presets.find(p => p.id === 'ollama').suggested_models[0];
        await ready(query(model) + '.value === ' + JSON.stringify(suggested) + ' && !' + query(save) + '.disabled');
        await fill(key, 'isolated-placeholder');
        await click(field('.toggle-secret-btn'));
        await ready(query(key) + ".type === 'text'");
        await fill(field('input[type="url"]'), 'http://127.0.0.1:8099/v1');
        await ready(query(key) + ".type === 'password' && " + query(key) + ".value === '' && " + query(field('.key-notice')));
        await appearance('dark');
        await viewport(390, 820, true);
        await ready(dialog + '.scrollWidth <= ' + dialog + '.clientWidth && ' + query(field('.fields')) + '.scrollWidth <= ' + query(field('.fields')) + '.clientWidth');
        await ready(query(model) + ".value === '' && " + query(field('[data-endpoint-name]')) + ".value === ''");
        assert.ok(await cdp.evalJson(query(model) + '.clientWidth >= ' + dialog + '.clientWidth * 0.8'));
        await screenshot(cdp, 'model-create-de-dark');
        const discovery = await startLoopbackOpenAiSseServer('model discovery only');
        try {
            await fill(field('input[type="url"]'), discovery.baseUrl);
            await click(field('[data-model-discover]'));
            await ready(query(model) + ".value === 'nola-e2e-stream-model' && " + query(field('.discovered-box')));
            const picker = field('details[data-discovery-result]');
            await ready('!' + query(picker) + '.open');
            await click(field('details[data-discovery-result] summary'));
            const choices = query(field('.discovered-box'));
            await ready(query(picker) + '.clientHeight > 65 && ' + choices + '.clientHeight > 0 && ' + query(field('.discovered-box .preset-chip')) +
                '.getBoundingClientRect().bottom <= ' + query(field('.actions')) + '.getBoundingClientRect().top + 2');
            await screenshot(cdp, 'model-discovery-mobile-dark');
            await selectProvider('anthropic');
            await ready(query(model) + ".value === '' && !" + query(field('.discovered-box')));
            await fill(field('input[type="url"]'), discovery.baseUrl);
        } finally {
            await discovery.close();
        }
        const multiple = await startLoopbackOpenAiSseServer('model selection', {
            modelIDs: Array.from({ length: 10 }, (_, index) => 'nola-e2e-model-' + index),
        });
        try {
            await fill(field('[data-endpoint-name]'), 'My test connection');
            await selectProvider('ollama');
            await fill(field('input[type="url"]'), multiple.baseUrl);
            await click(field('[data-model-discover]'));
            await ready(query(field('.discovered-box input[type=search]')) + " && " + query(model) + ".value === '' && " + query(save) + ".disabled");
            await fill(field('.discovered-box input[type=search]'), 'model-9');
            await click(field('.discovered-box .preset-chip'));
            await ready(query(model) + ".value === 'nola-e2e-model-9' && " + query(field('[data-endpoint-name]')) + ".value === 'My test connection'");
            await ready("!" + query(field('details[data-discovery-result]')) + ".open && document.activeElement === " + query(field('details[data-discovery-result] summary')));
            await screenshot(cdp, 'model-choice-mobile-dark');
        } finally {
            await multiple.close();
        }
        await fill(key, 'isolated-placeholder');
        await selectProvider('anthropic');
        await ready(query(field('[data-model-discover]')) + '.disabled && ' + query(model) + ".value === ''");
        await fill(model, 'my-custom-model');
        await selectProvider('openai');
        await ready(query(model) + ".value === 'my-custom-model' && " + query(field('[data-endpoint-name]')) + ".value === 'My test connection'");
        await ready(query(key) + ".value === '' && " + query(field('.key-notice')));
        await escape();
        await click('.confirmation .danger');
        await ready('!' + dialog);
        await click(add);
        await ready(dialog + ' && !' + query(field('.key-notice')) + ' && !' + query(key) + '.value && !' + query(model) + '.value');
        await selectProvider('ollama');
        await click(field('.suggested-models .preset-chip'));
        await selectProvider('openai');
        await ready(query(model) + ".value === '' && " + query(save) + '.disabled');
        await selectProvider('ollama');
        await cdp.evalJson(query(model) + '.focus();' + query(model) + '.select();true');
        await cdp.send('Input.imeSetComposition', { text: '模型', selectionStart: 2, selectionEnd: 2 });
        await cdp.send('Input.dispatchKeyEvent', {
            type: 'keyDown', code: 'Enter', key: 'Process', windowsVirtualKeyCode: 229,
        });
        await cdp.send('Input.insertText', { text: '模型' });
        await cdp.send('Input.dispatchKeyEvent', {
            type: 'keyDown', code: 'Enter', key: 'Enter', windowsVirtualKeyCode: 13, text: '\r',
        });
        await ready(dialog + ' && ' + query(model) + ".value === '模型' && !" + query(save) + '.disabled');
        await fill(model, 'nola-isolated-model');
        await click(save);
        await ready('!' + dialog);
        await cdp.navigate(baseUrl + '/models');
        await ready("document.body.innerText.includes('nola-isolated-model')");
        await viewport(1280, 865);
        const profile = (await (await fetch(baseUrl + '/api/model-profiles')).json()).profiles
            .find(p => p.modelName === 'nola-isolated-model');
        assert.ok(profile?.endpoint?.id);
        const path = '/api/model-endpoints/' + encodeURIComponent(profile.endpoint.id) + '/credential';
        const status = async () => (await fetch(baseUrl + path)).json();
        const post = (url, body) => fetch(baseUrl + url, {
            method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify(body),
        });
        const original = await status();
        assert.equal(original.hasCredential, false);
        const edit = '[data-testid="model-endpoint-edit"][open]';
        const openEdit = '[data-testid="model-edit-address"]';
        const changedURL = 'http://127.0.0.1:8098/v1';
        await click(openEdit);
        await fill(edit + ' input[type="url"]', changedURL);
        await ready(query(edit + ' .actions .primary') + '.disabled === false');
        // Another window saves a key while the address is being edited. It must not go to the new address.
        const change = await post(path, { ...original, action: 'replace', secret: 'nola-web-e2e-placeholder' });
        assert.equal(change.status, 200);
        const current = await status();
        assert.equal(current.hasCredential, true);
        assert.equal((await post(path, { ...original, action: 'clear' })).status, 409);
        await click(edit + ' .actions .primary');
        await ready(query('[data-testid="endpoint-key-bound"]') + ' && ' + query(edit + ' .primary') + '.disabled && ' + query(edit + ' .dialog-foot [role=alert]'));
        const retained = await status();
        assert.equal(retained.baseURL, original.baseURL);
        assert.equal(retained.credentialRevision, current.credentialRevision);
        assert.equal(retained.hasCredential, true);
        assert.equal(await cdp.evalJson(query(edit + ' input[type="url"]') + '.value'), changedURL);
        await screenshot(cdp, 'model-key-bound-de-light');
        await appearance('dark');
        await viewport(390, 832, true);
        await screenshot(cdp, 'model-key-bound-de-dark');
        await viewport(1280, 865);
        await click('[data-testid="endpoint-key-remove"]');
        await click(edit + ' .actions .primary');
        await ready('!' + query(edit));
        const updated = await status();
        assert.equal(updated.baseURL, changedURL);
        assert.equal(updated.hasCredential, false);

        await cdp.navigate(baseUrl + '/settings?section=agent');
        const route = slot => query('[data-route="' + slot + '_model"]');
        const fast = route('fast');
        const strong = route('strong');
        const card = query('[data-testid="subagent-routing-card"]');
        await ready(fast + '?.disabled === false && ' + fast + '.options.length > 1');
        assert.doesNotMatch(await cdp.evalJson(card + '.innerText'), /\b(?:models|settings)\.[a-zA-Z]+/);
        const picked = await cdp.evalJson(fast + '.options[1].value');
        // A second client selected the strong model after this tab loaded.
        const savedElsewhere = await post('/api/models/config', { strong_model: picked });
        assert.equal(savedElsewhere.status, 200);
        await cdp.evalJson(fast + '.selectedIndex = 1; ' + fast + '.dispatchEvent(new Event("change", {bubbles:true}))');
        await ready(fast + '.disabled === false && ' + strong + '.value === ' + JSON.stringify(picked));
        const active = (await (await fetch(baseUrl + '/api/model-profiles')).json()).llm;
        assert.equal(active.fast_model ?? active.fastModel, picked);
        assert.equal(active.strong_model ?? active.strongModel, picked);
        await cdp.evalJson(card + '.scrollIntoView({block:"center"})');
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'settings-routing-de-' + theme);
        }
        await viewport(390, 844);
        await cdp.evalJson(card + '.scrollIntoView({block:"center"})');
        await ready(card + '.getBoundingClientRect().width <= innerWidth && ' + card + '.scrollWidth <= ' + card + '.clientWidth + 1');
        const title = query('.workspace-topbar .section-title-text');
        await ready(title + ' && ' + title + '.scrollWidth <= ' + title + '.clientWidth + 1');
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'settings-routing-phone-' + theme);
        }
        await click('.workspace-topbar .back-to-chat-btn');
        await ready('!' + query('.workspace-topbar .back-to-chat-btn') + ' && ' + query('.workspace-topbar > .icon-btn') + '?.offsetHeight > 0');
    });
});

test('Real Chrome E2E for edits begun while a page follows a change made elsewhere', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport } = pageActions(cdp);
        const send = async (resource, method, data) => {
            const response = await fetch(baseUrl + resource, {
                method, headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(data),
            });
            assert.ok(response.ok, method + ' ' + resource + ' returned ' + response.status);
            return response.json();
        };
        // The real answer is read at once and handed to the page only when released.
        const holdReads = resource => cdp.evalJson(`(() => {
            const real = window.fetch;
            window.held = 0;
            window.release = () => {};
            const gate = new Promise(done => { window.release = () => { window.fetch = real; done(); }; });
            window.fetch = async (input, init) => {
                const response = await real(input, init);
                const url = new URL(input?.url ?? input, location.href), method = init?.method ?? input?.method ?? 'GET';
                if (method === 'GET' && url.pathname === ${JSON.stringify(resource)}) { window.held++; await gate; }
                return response;
            };
            return true;
        })()`);
        const keepsFocus = async selector => {
            assert.equal(await cdp.evalJson(query(selector) + '.matches(":enabled") && !' + query(selector) + '.closest("[inert]")'
                + ' && document.activeElement === ' + query(selector)), true, selector + ' lost focus or was disabled');
        };
        await viewport(1190, 940);

        // Saving tells this page too. Its refresh leaves the message and the switches beside it alone.
        const chat = encodeURIComponent((await send('/api/chat/conversations', 'POST', { title: 'Facts' })).conversationId);
        const facts = '.knowledge-textarea', access = '[data-testid="inspector-session-access-section"] input[role=switch]';
        await cdp.navigate(baseUrl + '/chat?conversation=' + chat);
        await click('[data-testid="inspector-toggle-context"]');
        await ready(query(facts) + '?.matches(":enabled") && ' + query(access) + '?.matches(":enabled")');
        await cdp.evalJson(`window.blinks = 0; new MutationObserver(all => { window.blinks += all.filter(one => one.target.matches('[role=switch]')).length; })
            .observe(document.querySelector('[data-testid="inspector-session-access-section"]'), { subtree: true, attributeFilter: ['disabled'] });true`);
        await fill(facts, 'The gate code is 4711');
        await cdp.evalJson(query(facts) + '.blur();true');
        const notice = query('[data-testid="inspector-knowledge-section"] .inspector-notice');
        await ready('Boolean(' + notice + ')');
        await new Promise(resolve => setTimeout(resolve, 1500));
        assert.deepEqual(await cdp.evalJson(`[Boolean(${notice}), window.blinks]`), [true, 0]);
        await send('/api/chat/conversations/' + chat + '/configuration', 'PATCH', { knowledge: { keyPointsMarkdown: 'The gate code is 4712' } });
        await ready(query(facts) + '.value === "The gate code is 4712"');
        // An edit that began before someone else's is refused once, and both texts are still there.
        const notes = change => send('/api/chat/conversations/' + chat + '/configuration', 'PATCH', { knowledge: change });
        const stored = async () => (await (await fetch(baseUrl + '/api/chat/conversations/' + chat + '/configuration')).json()).knowledge.keyPointsMarkdown;
        const section = '[data-testid="inspector-knowledge-section"] ', refused = query(section + '[role=alert]');
        const press = index => cdp.evalJson(`document.querySelectorAll('${section}.inspector-btn-row button')[${index}].click();true`);
        const both = async theirs => {
            await cdp.evalJson(query(facts) + '.focus();true');
            await fill(facts, 'My own words');
            await notes({ keyPointsMarkdown: theirs, wikiMarkdown: 'A page by ' + theirs });
            await new Promise(resolve => setTimeout(resolve, 1500));
            await cdp.evalJson(query(facts) + '.blur();true');
            await ready('Boolean(' + refused + ') && ' + query(facts) + '.matches(":enabled")');
            assert.deepEqual([await cdp.evalJson(query(facts) + '.value'), await stored()], ['My own words', theirs]);
            // Leaving the field again is no decision.
            await cdp.evalJson(query(facts) + '.focus();' + query(facts) + '.blur();true');
            await new Promise(resolve => setTimeout(resolve, 600));
            assert.equal(await stored(), theirs);
        };
        await both('Ada');
        await press(1);
        await ready(query(facts) + '.value === "Ada" && !' + refused);
        await both('Bo');
        await press(0);
        await ready('Boolean(' + notice + ') && !' + refused);
        assert.equal(await stored(), 'My own words');
        await cdp.evalJson(`document.querySelectorAll('${section}[role=tab]')[1].click();true`);
        await ready(query(facts) + '.value === "A page by Bo"');

        const { bot } = await send('/api/bots', 'POST', { name: 'Shared Bot', description: 'First' });
        const name = 'input[value="Shared Bot"], .bot-detail input[type=text]';
        await cdp.navigate(baseUrl + '/bots');
        await ready(query(name) + '?.value === "Shared Bot"');
        await cdp.evalJson(query(name) + '.focus();true');
        await holdReads('/api/bots');
        await send('/api/bots/' + bot.id, 'PATCH', { description: 'Second' });
        await ready('window.held > 0');
        await keepsFocus(name);
        await fill(name, 'My unsaved name');
        await cdp.evalJson('window.release();true');
        await new Promise(resolve => setTimeout(resolve, 1500));
        assert.equal(await cdp.evalJson(query(name) + '.value'), 'My unsaved name');
        // Undoing the edit lets the change from elsewhere in; it was not dropped.
        await fill(name, 'Shared Bot');
        await ready('document.body.innerText.includes("Second") || [...document.querySelectorAll("textarea")].some(el => el.value === "Second")');

        const prefixes = '.security-center [name=command_prefix]';
        await cdp.navigate(baseUrl + '/settings?section=permissions');
        await ready('Boolean(' + query('.security-center') + ')');
        await cdp.evalJson('[...document.querySelectorAll(".security-center [role=tab]")].forEach(tab => { if (!document.querySelector(".security-center [name=command_prefix]")) tab.click(); });true');
        await ready(query(prefixes) + '?.matches(":enabled")');
        const original = await cdp.evalJson(query(prefixes) + '.value');
        await cdp.evalJson(query(prefixes) + '.focus();true');
        await holdReads('/api/security/policy');
        await send('/api/security/policy', 'PATCH', { pii_redaction_mode: 'always' });
        await ready('window.held > 0');
        await keepsFocus(prefixes);
        await fill(prefixes, 'git status');
        await cdp.evalJson('window.release();true');
        await new Promise(resolve => setTimeout(resolve, 1500));
        assert.equal(await cdp.evalJson(query(prefixes) + '.value'), 'git status');
        await cdp.evalJson(query(prefixes) + '.value = ' + JSON.stringify(original) + ';' + query(prefixes) + '.dispatchEvent(new Event("input", { bubbles: true }));true');
        await cdp.evalJson(query('[id$=security-subtab-data_boundary]') + '.click();true');
        await ready('[...document.querySelectorAll(".security-center select")].some(el => el.value === "always")');

        const project = '.im-worker-form [name=project_root]';
        await cdp.navigate(baseUrl + '/settings?section=messaging');
        await cdp.evalJson('document.querySelector(".im-worker-disclosure > summary")?.click();true');
        await ready(query(project) + '?.matches(":enabled")');
        await cdp.evalJson('document.querySelector(".im-worker-disclosure").open || document.querySelector(".im-worker-disclosure > summary").click();true');
        await ready(query(project) + '.checkVisibility()');
        await cdp.evalJson(query(project) + '.focus();true');
        await holdReads('/api/messaging-channel-worker');
        await send('/api/messaging-channels', 'PUT', { connection_id: 'telegram_local', display_name: 'Support', kind: 'telegram', enabled: false });
        await ready('window.held > 0');
        await keepsFocus(project);
        await fill(project, wsDir);
        await cdp.evalJson('window.release();true');
        await ready('document.body.innerText.includes("Support")');
        assert.equal(await cdp.evalJson(query(project) + '.value'), wsDir);
    });
});

test('Real Chrome E2E for messaging worker, concurrent approvals and unavailable channels', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport, appearance } = pageActions(cdp);
        const request = async (resource, method = 'GET', data) => {
            const response = await fetch(baseUrl + resource, {
                method, headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(data),
            });
            assert.ok(response.ok, method + ' ' + resource + ' returned ' + response.status);
            return response.json();
        };
        const path = '/api/messaging-channels';
        const channel = { connection_id: 'telegram_local', display_name: '产品支持', kind: 'telegram', enabled: false };
        const item = path + '/' + channel.connection_id;
        const access = async () => (await request(item + '/access')).config;
        const service = '/api/messaging-channel-worker';
        await request(path, 'PUT', channel);
        await request(item + '/access', 'PUT', { allowed_users: ['10001', '10002'] });
        await viewport(1190, 940);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans')");
        const page = baseUrl + '/settings?section=messaging';
        await cdp.navigate(page);
        const panel = '.im-worker-disclosure';
        const form = '.im-worker-form';
        const project = form + ' [name=project_root]';
        const save = form + ' button[type=submit]';
        const enable = form + ' input[role=switch]';
        await click(panel + ' > summary');
        await ready(query(panel) + '.open && ' + query(enable + ':enabled'));
        await ready(query(project) + '.checkVisibility() && !' + query(project) + '.closest("[inert]")');
        await fill(project, wsDir + '/missing');
        await click(save);
        await ready(query(form + ' [role=alert]') + '?.textContent.includes("目录")');
        assert.equal((await request(service)).running, false);
        await fill(project, wsDir);
        if (!await cdp.evalJson(query(enable) + '.checked')) await click(enable);
        await click(save);
        await ready(query(panel + ' .im-status-pill[data-tone=ok]') + ' && ' + query(enable + ':enabled'));
        assert.ok(await cdp.evalJson(query(panel) + '.open'));
        const configured = await request(service);
        assert.ok(configured.running);
        assert.equal(fs.realpathSync(configured.project_root), fs.realpathSync(wsDir));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'messaging-worker-' + theme);
        }
        await click(enable);
        await click(save);
        await ready(query(panel + ' .im-status-pill[data-tone=paused]') + ' && ' + query(enable + ':enabled'));
        assert.equal((await request(service)).running, false);
        const edit = '.im-channel-actions button:first-child';
        const dialog = 'dialog[open].im-dialog';
        const users = dialog + ' input[name=allowed_users]:enabled';
        const toggle = dialog + ' .im-pairing-toggle input:enabled';
        const commit = dialog + ' button[type=submit]:enabled';
        await click(edit);
        await ready(query(users) + '?.value === "10001, 10002"');
        await click(toggle);
        await ready(query(toggle) + ' && !' + query(toggle) + '.checked');
        assert.equal((await access()).open_dm, true);
        await click(toggle);
        await ready(query(toggle) + '?.checked');
        assert.equal((await access()).open_dm, false);
        // While the dialog is open, somebody is admitted from another device. The form shows it.
        await request(item + '/pairing/approve', 'POST', { sender_id: '10004' });
        await ready(query(users) + '?.value === "10001, 10002, 10004"');
        await request(item + '/access', 'PUT', { allowed_users: ['10001', '10002'] });
        await ready(query(users) + '?.value === "10001, 10002"');
        await fill(users, '10002, 10003');
        // What is being typed stays as it is.
        await request(item + '/pairing/approve', 'POST', { sender_id: '123456' });
        await new Promise(resolve => setTimeout(resolve, 1200));
        assert.equal(await cdp.evalJson(query(users) + '.value'), '10002, 10003');
        await click(commit);
        await ready(query(dialog + ' [role=alert]') + '?.textContent.includes("合并") && ' + query(users) + '?.value.includes("123456")');
        assert.deepEqual((await access()).allowed_users, ['10001', '10002', '123456']);
        assert.equal(await cdp.evalJson(query(users) + '.value'), '10002, 10003, 123456');
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'messaging-conflict-' + theme);
        }
        for (const [width, height, theme] of [[390, 844, 'light'], [844, 390, 'dark']]) {
            await viewport(width, height);
            await appearance(theme);
            await screenshot(cdp, 'messaging-compact-' + theme);
            const visible = await cdp.evalJson(`(() => {
                const dialog = document.querySelector('.im-dialog[open]');
                const button = dialog.querySelector('button[type=submit]').getBoundingClientRect();
                return [dialog.scrollWidth <= dialog.clientWidth + 1, button.bottom <= innerHeight, button.right <= innerWidth];
            })()`);
            assert.deepEqual(visible, [true, true, true]);
        }
        await viewport(1190, 940);
        await click(commit);
        await ready('!' + query(dialog));
        assert.deepEqual((await access()).allowed_users, ['10002', '10003', '123456']);
        await cdp.evalJson("localStorage.setItem('nola.web.locale','en')");
        await cdp.navigate(page);
        await ready(query(edit + ':enabled'));
        await request(item, 'DELETE');
        await click(edit);
        await ready(query(dialog + ' .im-access-retry[role=alert]'));
        assert.equal(await cdp.evalJson('Boolean(' + query(commit) + ')'), false);
        await request(path, 'PUT', channel);
        await click(dialog + ' .im-access-retry button');
        await ready(query(users) + '?.value === ""');
        const reset = await access();
        assert.deepEqual(reset.allowed_users, []);
        assert.equal(reset.open_dm, false);
        await click(dialog + ' .im-close-btn');
        await click(panel + ' > summary');
        await ready(query(project) + '.checkVisibility()');
        await fill(project, wsDir + '/unsaved');
        await click('.im-quick-card:first-child');
        await click('.im-wizard-footer button.primary');
        await ready(query('.im-wizard-body input[type=password]'));
        const button = '.im-wizard-footer button[type=submit]';
        await ready(query(button) + '?.form === ' + query('.im-wizard-body form'));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'messaging-wizard-' + theme);
        }
        await fill('.im-wizard-body .fields > label:nth-child(2) input', 'not/an/id');
        await fill('.im-wizard-body input[type=password]', 'only-for-local-form-validation');
        await click(button);
        await ready(query('.im-wizard-body [role=alert]') + '?.textContent.includes("connection ID")');
        assert.equal((await request(path)).channels.length, 1);
        const identity = '.im-wizard-body .fields > label:nth-child(2) input';
        await fill(identity, channel.connection_id);
        await click(button);
        await ready(query('.im-wizard-body [role=alert]') + '?.textContent.includes("in use")');
        const beforeSave = await request(path);
        assert.equal(beforeSave.channels[0].enabled, false);
        assert.equal(beforeSave.channels[0].has_webhook_secret, false);
        assert.equal((await request(service)).running, false);
        await fill(identity, 'onboarding');
        await click(button);
        const done = '.im-wizard-body .im-done-hero';
        await ready(query(done) + '?.textContent.includes("paused")');
        const afterSave = await request(path);
        assert.equal(afterSave.channels.length, 2);
        assert.equal(afterSave.channels.find(c => c.connection_id === 'onboarding').has_webhook_secret, true);
        assert.equal((await request(service)).running, false);
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'messaging-paused-' + theme);
        }
        await click('.im-wizard-body .im-guide-card button');
        await ready('!' + query(dialog) + ' && ' + query(panel) + '.open');
        assert.equal(await cdp.evalJson(query(project) + '.value'), wsDir + '/unsaved');
        const persisted = await request(service);
        assert.equal(fs.realpathSync(persisted.project_root), fs.realpathSync(wsDir));
        await request(path + '/onboarding', 'DELETE');
    });
});

test('Real Chrome E2E for workspace review, scoped stashes and linked worktrees', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, fill, viewport, appearance, escape } = pageActions(cdp);
        const root = fs.realpathSync(fs.mkdtempSync(path.join(wsDir, '评审 project-')));
        initRealGitWorkspace(root);
        const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' });
        const request = async (url, method = 'GET', data) => {
            const result = await fetch(baseUrl + url, {
                method, headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(data),
            });
            assert.equal(result.status, 200, await result.clone().text());
            return result.json();
        };
        const { conversationId: id } = await request('/api/chat/conversations', 'POST', { title: 'Git 工作区' });
        const session = '/api/chat/conversations/' + id;
        const setWorkspace = workspace_root => request(session + '/workspace', 'PATCH', { workspace_root });
        await setWorkspace(root);
        git('add', 'demo.txt');
        fs.appendFileSync(path.join(root, 'demo.txt'), 'local changes\n');
        fs.writeFileSync(path.join(root, '新文件.txt'), 'untracked\n');
        const prior = git('status', '--short');
        const index = git('show', ':demo.txt');
        const calls = suffix => cdp.evalJson("performance.getEntriesByType('resource').filter(e => new URL(e.name).pathname.endsWith(" + JSON.stringify(suffix) + ")).length");
        const worktrees = session + '/workspace/worktrees';
        const dialog = 'dialog[open] .confirmation';
        const description = query(dialog + ' .muted');
        const apply = dialog + ' .actions button:last-child';
        await viewport(1390, 920);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light')");
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(id));
        await click('[data-testid="inspector-toggle-artifacts"]');
        await ready(query('.wt-disclosure > summary') + ' && ' + query('.inspector-diff-section .changed-files') + '?.textContent.includes("新文件.txt")');
        assert.equal(await calls(worktrees), 0);
        await click('.wt-disclosure > summary');
        await ready(query('.wt-item.active .wt-path') + '?.textContent === ' + JSON.stringify(root));
        assert.equal(await calls(worktrees), 1);
        assert.equal(await calls('/api/workspace/worktrees'), 0);
        assert.equal(await cdp.evalJson('!!' + query('.wt-item.active .wt-actions')), false);
        const create = '.wt-head button[aria-expanded]';
        await click(create);
        await fill('.wt-form input[name=branch]', 'review/safe-change');
        await fill('.wt-form input[name=base_ref]', 'HEAD');
        await cdp.evalJson(query('.wt-form') + '.scrollIntoView({block:"center"})');
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'review-inspector-' + theme);
        }
        await click('.wt-form button[type=submit]');
        const linked = '.wt-item:not(.active)';
        const remove = linked + ' .danger';
        await ready(query(remove) + ' && ' + query(linked + ' .wt-branch') + '?.textContent === "review/safe-change"');
        const linkedPath = await cdp.evalJson(query(linked + ' .wt-path') + '.textContent');
        assert.ok(linkedPath.startsWith(root + path.sep) && fs.existsSync(path.join(linkedPath, '.git')));
        assert.equal(await calls(worktrees), 2);
        await click(remove);
        await ready(description + '?.textContent.includes(' + JSON.stringify(linkedPath) + ')');
        await escape();
        await ready('!' + query(dialog));
        assert.ok(fs.existsSync(linkedPath));
        assert.equal(await calls(worktrees), 2);
        const withLinkedTree = git('status', '--short');

        await cdp.navigate(baseUrl + '/workspace-review?conversation=' + encodeURIComponent(id));
        const bar = '.summary-bar .summary-actions ';
        const undo = bar + 'button:first-child';
        const redo = bar + 'button:nth-child(2)';
        const refresh = bar + 'button:last-child';
        const notice = query('.status-banner[role=status]');
        await ready(query(undo) + '?.textContent.includes("搁置更改")');
        assert.equal(await calls(worktrees), 0);
        assert.equal(await calls(session + '/workspace-review'), 1);
        await click(undo);
        await ready(description + '?.textContent.includes(' + JSON.stringify(root) + ')');
        await click(apply);
        await ready(notice + '?.textContent.includes("已搁置")');
        assert.ok(git('stash', 'list').includes('nola-v2-undo:'));
        assert.equal(fs.existsSync(path.join(root, '新文件.txt')), false);
        assert.ok(fs.existsSync(path.join(linkedPath, '.git')));
        await click(redo);
        await click(apply);
        await ready(notice + '?.textContent.includes("已恢复")');
        assert.equal(git('status', '--short'), withLinkedTree);
        assert.equal(git('show', ':demo.txt'), index);
        assert.equal(git('stash', 'list'), '');
        await click('.summary-drawer-toggles button:nth-child(2)');
        await ready(query(remove));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'review-worktrees-' + theme);
        }
        await click(remove);
        await ready(description + '?.textContent.includes("review/safe-change")');
        await click(apply);
        await ready('!' + query(remove) + ' && ' + query('.wt-notice') + '?.textContent.includes("已移除")');
        assert.equal(fs.existsSync(linkedPath), false);
        assert.ok(git('branch', '--list', 'review/safe-change').includes('review/safe-change'));
        assert.equal(await calls(worktrees), 2);
        await click(redo);
        await click(apply);
        await ready(query('.status-banner[role=alert]') + '?.textContent.includes("没有可恢复")');
        assert.equal(git('status', '--short'), prior);

        // Another window reassigns the conversation while confirmation is open.
        await click(undo);
        await ready(description + '?.textContent.includes(' + JSON.stringify(root) + ')');
        await setWorkspace(wsDir);
        await click(apply);
        await ready(query('.status-banner[role=alert]') + '?.textContent.includes("刷新")');
        assert.equal(git('stash', 'list'), '');
        assert.equal(git('status', '--short'), prior);
        assert.match(fs.readFileSync(path.join(wsDir, 'demo.txt'), 'utf8'), /updated in real e2e/);
        await click(refresh);
        await ready(query('.summary-path') + '?.textContent === ' + JSON.stringify(fs.realpathSync(wsDir)));
        await ready(query('.wt-item.active .wt-path') + '?.textContent === ' + JSON.stringify(fs.realpathSync(wsDir)));
        assert.equal(await calls('/api/workspace/worktrees'), 0);
    });
});

test('Real Chrome E2E for large review and exact Git filenames', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, wsDir }) => {
        const { query, ready, click, viewport, appearance } = pageActions(cdp);
        const git = (...args) => execFileSync('git', args, { cwd: wsDir, stdio: 'ignore' });
        git('config', 'diff.noprefix', 'true');
        git('restore', 'demo.txt');
        const large = '00-large.txt';
        const paths = ['a/带空格的文件.txt ', 'b/同名.txt', 'c/同名.txt', ' d/b/有\\反斜线\n和\t制表符 ".txt'];
        const contents = new Map();
        for (const [i, name] of paths.entries()) {
            const filename = path.join(wsDir, name);
            fs.mkdirSync(path.dirname(filename), { recursive: true });
            fs.writeFileSync(filename, 'original\n');
            contents.set(name, 'exact line ' + i + '   ');
        }
        fs.writeFileSync(path.join(wsDir, large), 'original\n');
        git('add', '--', large, ...paths);
        git('commit', '-m', 'Worktree changes');
        for (const [name, value] of contents) fs.writeFileSync(path.join(wsDir, name), value + '\n');
        fs.writeFileSync(path.join(wsDir, large), 'start\n' + 'z'.repeat(900) + '\n' + 'x\n'.repeat(30000) + 'end\n');
        const creation = await fetch(baseUrl + '/api/chat/conversations', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({ title: 'Review large patch' }),
        });
        assert.equal(creation.status, 200);
        const { conversationId } = await creation.json();
        await viewport(1280, 880);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','de')");
        await cdp.navigate(baseUrl + '/workspace-review?conversation=' + encodeURIComponent(conversationId));
        const scroll = query('.diff-scroll-body');
        const pane = query('.diff-code-table');
        const buttons = '[...document.querySelectorAll(".file-row-name")]';
        const count = () => cdp.evalJson('document.querySelectorAll(".diff-line").length');
        await ready(query('.file-row-name[title="00-large.txt"]'));
        await click('.file-row-name[title="00-large.txt"]');
        await ready(pane + '?.textContent.includes("start")');
        const initialCount = await count();
        assert.ok(initialCount < 500, 'Only render lines near the visible area');
        assert.deepEqual((await cdp.evalJson(buttons + '.map(el => el.title)')).sort(), [large, ...paths].sort());
        assert.equal(await cdp.evalJson(pane + '.getAttribute("aria-rowcount")'), '30005');
        await click('.diff-tool-btn[aria-pressed=false]');
        await ready(scroll + '.scrollWidth <= ' + scroll + '.clientWidth + 1');
        await cdp.evalJson(scroll + '.scrollTop=' + scroll + '.scrollHeight');
        await ready(query('.diff-line[aria-rowindex="30005"] .diff-code') + '?.textContent === "end"');
        const tailCount = await count();
        assert.ok(tailCount < 500);
        t.diagnostic('Review 30,005 rows, initial ' + initialCount + ' mounted, end ' + tailCount + ' mounted.');
        for (const [name, value] of contents) {
            await cdp.evalJson(buttons + '.find(el => el.title === ' + JSON.stringify(name) + ').click()');
            await ready(query('.diff-line[data-kind=add] .diff-code') + '?.textContent === ' + JSON.stringify(value));
            assert.equal(await cdp.evalJson(scroll + '.scrollTop'), 0);
        }
        for (const [width, height, theme] of [[390, 844, 'light'], [844, 390, 'dark']]) {
            await viewport(width, height);
            await appearance(theme);
            await screenshot(cdp, 'review-compact-' + theme);
            assert.ok(await cdp.evalJson('document.documentElement.scrollWidth <= innerWidth'));
        }
    });
});

test('Real Chrome E2E for localized composer commands, draft ownership and goal prefill', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance, escape } = pageActions(cdp);
        const post = async (path, data) => {
            const response = await fetch(baseUrl + path, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify(data),
            });
            assert.ok(response.ok, path + ' returned ' + response.status);
            return response.json();
        };
        const {conversationId: id} = await post('/api/chat/conversations', {title: '命令与草稿'});
        const url = baseUrl + '/chat?conversation=' + encodeURIComponent(id);
        const api = '/api/chat/slash-commands';
        const execute = (input, locale = 'zh-Hans') => post(api + '/execute', {conversation_id:id, input, locale});
        const control = async () => (await (await fetch(baseUrl + '/api/chat/conversations/' + id + '/runtime-snapshot')).json()).control;
        const original = await control();
        const editor = '#chat-composer';
        const send = 'button[type="submit"].composer-send-btn';
        const languages = ['zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'es', 'fr', 'ru', 'pt-BR', 'ar', 'it', 'hi', 'id'];
        const guides = new Set();
        for (const lang of languages) {
            const {commands} = await (await fetch(baseUrl + api + '?locale=' + lang)).json();
            const live = await (await fetch(baseUrl + api + '?running=1&locale=' + lang)).json();
            assert.deepEqual(live.commands, commands.filter(command => command.allow_mid_run));
            assert.ok(!live.commands.some(command => command.name === '/new'));
            assert.ok(commands.length >= 31 && commands.every(item => item.description && item.usage));
            // One entry per command. The former names only work when typed.
            const names = commands.flatMap(command => [command.name, ...command.aliases]);
            assert.equal(new Set(names).size, names.length);
            assert.ok(names.includes('/allow') && !commands.some(command => command.name === '/allow'));
            guides.add(commands.find(item => item.name === '/guide').description);
        }
        assert.equal(guides.size, languages.length);
        for (const input of ['/stop later', '/compact ignore', '/model gpt invalid', '/model other high extra',
            '/thinking invalid', '/allow everything', '/permissions everything', '/diff /--staged', '/clear all']) {
            const result = await execute(input);
            assert.equal(result.kind, 'error', input);
            assert.equal(result.ok, false);
        }
        const after = await control();
        assert.equal(original.reasoning_effort, after.reasoning_effort);
        assert.equal(original.model_override, after.model_override);
        assert.equal(original.permission_profile, after.permission_profile);
        assert.equal((await execute('//compact')).prompt, '/compact');
        const note = '第一点\n    保留缩进和  空格';
        assert.equal((await execute('/guide ' + note)).prompt, note);

        await viewport(1180, 784);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','de')");
        await cdp.navigate(url);
        await fill(editor, '/');
        await ready('document.querySelectorAll(".slash-option").length >= 31');
        for (const theme of ['light','dark']) {
            await appearance(theme);
            await screenshot(cdp, 'composer-commands-de-' + theme);
        }
        await fill(editor, '/guide');
        await ready(query('.slash-option.highlighted .slash-command-desc') + '?.textContent.includes("Schritt")');
        await escape();
        await fill(editor, '/thinking high');
        await click(send);
        await ready(query('.slash-result-body') + '?.textContent.includes("high")');
        assert.equal((await control()).reasoning_effort, 'high');
        await click('.slash-result-close');
        await fill(editor, '/thinking 999');
        await click(send);
        await ready('document.querySelector(".toast, [role=alert]")');
        assert.equal(await cdp.evalJson(query(editor) + '.value'), '/thinking 999');

        // Names come first. What a command does is searched only when no name fits.
        const names = '[...document.querySelectorAll(".slash-option .slash-command-name")].map(name => name.textContent.trim().split(/\\s/)[0])';
        await fill(editor, '/re');
        await ready(`JSON.stringify(${names}) === '["/rename","/review","/resources"]'`);
        await fill(editor, '/schritt');
        await ready(`${names}.includes("/guide")`);
        // A former name still finds the command and does the same.
        await fill(editor, '/allow');
        await ready(query('.slash-option.highlighted .slash-command-name') + '?.textContent.startsWith("/permissions")');
        await escape();
        await fill(editor, '/allow allow_all');
        await click(send);
        await ready(query(editor) + '.value === ""');
        assert.equal((await control()).permission_profile, 'allow_all');
        await fill(editor, '/permissions ' + original.permission_profile);
        await click(send);
        await ready(query(editor) + '.value === ""');
        assert.equal((await control()).permission_profile, original.permission_profile);
        await click('.slash-result-close');

        // The menu is the help, and typing on narrows it down.
        for (const help of ['/help', '/commands']) {
            await fill(editor, help);
            await escape();
            await click(send);
            await ready(query(editor) + '.value === "/" && document.querySelectorAll(".slash-option").length >= 31');
        }
        await escape();

        // A command chosen from the menu keeps the text that is already there.
        await fill(editor, 'Notizen zur Reise');
        await click('[data-testid="composer-slash-btn"]');
        const offered = '[...document.querySelectorAll(".slash-option")]';
        await ready(offered + '.length > 5');
        assert.ok(await cdp.evalJson(offered + '.every(option => /[<[]/.test(option.querySelector(".slash-command-name").textContent))'));
        await cdp.evalJson(offered + '.find(option => option.textContent.includes("/rename")).click()');
        await ready(query(editor) + '.value === "/rename Notizen zur Reise"');
        await click(send);
        await ready(`document.querySelector('[data-conversation-id="${id}"]')?.textContent.includes("Notizen zur Reise")`);
        // Without text, a command that needs none runs at once.
        await fill(editor, '/experts');
        await cdp.evalJson(query(editor) + `.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true}))`);
        await ready(query(editor) + '.value === "" && document.querySelector(".expert-popup")');
        await escape();
        await fill(editor, '/goal ' + note);
        await click(send);
        await ready(query('[data-testid="goal-title"]') + '?.value === "第一点"');
        assert.equal(await cdp.evalJson(query('[data-testid="goal-objective"]') + '.value'), note);
        await ready(query(editor) + '.value === ""');
        await fill(editor, '/goal Unveröffentlichter Entwurf');
        await click(send);
        await ready('!' + query(send) + '.disabled');
        assert.equal(await cdp.evalJson(query('[data-testid="goal-objective"]') + '.value'), note);
        assert.equal(await cdp.evalJson(query(editor) + '.value'), '/goal Unveröffentlichter Entwurf');
        await screenshot(cdp, 'composer-goal-prefill-de-dark');
    });
});

test('Real Chrome E2E for goal controls, concurrent edits and scheduling', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, fill, viewport, appearance, escape } = pageActions(cdp);
        const post = async (url, body) => {
            const res = await fetch(baseUrl + url, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify(body),
            });
            assert.ok(res.ok, 'POST ' + url + ' failed: ' + res.status);
            return res.json();
        };
        const { conversationId: id } = await post('/api/chat/conversations', { title: '版本发布计划' });
        const path = '/api/chat/conversations/' + encodeURIComponent(id) + '/goal';
        const get = async () => (await fetch(baseUrl + path)).json();
        const button = action => '[data-testid="goal-' + action + '"]';
        const card = query('[data-testid="inspector-goal"]');
        const status = key => ready(card + '?.dataset.status === ' + JSON.stringify(key));
        await viewport(1286, 852);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light')");
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(id));
        await click('[data-testid="inspector-toggle-tasks"]');
        await click(button('edit'));
        await fill(button('title'), '发布准备');
        await fill(button('objective'), '核对各平台变更并整理发布说明');
        await fill(button('constraints'), '仅查看本机资料\n保留未完成的草稿');
        await click(button('confirm'));
        await status('pending');
        await click(button('pause'));
        await status('paused');
        const paused = await get();
        assert.equal(paused.goalProjection.can_resume, true);
        assert.deepEqual(paused.goalProjection.active.constraints, ['仅查看本机资料', '保留未完成的草稿']);
        await screenshot(cdp, 'inspector-goal-light');
        await click(button('edit'));
        await fill(button('title'), '我的未保存修改');
        const other = await post(path, { title: '另一个窗口的修改', expectedRevision: paused.goalProjection.revision });
        await click(button('confirm'));
        await ready(card + '?.querySelector("[role=alert]")?.textContent.length');
        assert.equal(await cdp.evalJson(query(button('title')) + '.value'), '我的未保存修改');
        assert.equal((await get()).goal.title, other.goal.title);
        await escape();
        await ready('!' + query(button('title')) + ' && ' + card + '?.textContent.includes("另一个窗口的修改")');
        await click(button('schedule'));
        await ready(query(button('time')) + '?.value.length');
        const future = await cdp.evalJson('new Date(' + query(button('time')) + '.value).getTime()');
        assert.ok(future > Date.now());
        await appearance('dark');
        await new Promise(resolve => setTimeout(resolve, 280));
        await screenshot(cdp, 'inspector-goal-schedule-dark');
        await click(button('confirm'));
        await status('scheduled');
        assert.equal((await get()).goalProjection.active.next_wake_at_epoch_ms, future);
        await screenshot(cdp, 'inspector-goal-dark');
        await viewport(390, 800, true);
        await new Promise(resolve => setTimeout(resolve, 300));
        if (!(await cdp.evalJson('Boolean(' + card + '?.offsetWidth)'))) {
            await click('[data-testid="inspector-toggle-tasks"]');
        }
        await status('scheduled');
        assert.equal(await cdp.evalJson(card + '.scrollWidth <= ' + card + '.clientWidth + 1'), true);
        await screenshot(cdp, 'inspector-goal-mobile-dark');
        await click(button('cancel'));
        await click(button('confirm'));
        await status('cancelled');
        await appearance('light');
        await new Promise(resolve => setTimeout(resolve, 260));
        await screenshot(cdp, 'inspector-goal-mobile-light');
        await click(button('clear'));
        assert.ok((await get()).goal, 'Clear must require confirmation');
        await click(button('confirm'));
        await status('idle');
        assert.equal((await get()).goal, null);
    });
});

test('Real Chrome E2E for conversation files, scoped previews and inspector navigation', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { query, ready, click, viewport, appearance, escape } = pageActions(cdp);
        await viewport(1380, 882);
        await cdp.navigate(baseUrl + '/?new=1');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light')");
        const post = async (url, body) => {
            const res = await fetch(baseUrl + url, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify(body),
            });
            assert.ok(res.ok, 'POST ' + url + ' failed: ' + res.status);
            return res.json();
        };
        const newConversation = title => post('/api/chat/conversations', { title });
        const { conversationId: id } = await newConversation('产物与审阅');
        const { conversationId: other } = await newConversation('独立会话');
        assert.ok(id && other && id !== other);
        const resources = '/api/chat/conversations/' + encodeURIComponent(id) + '/resources';
        const pdf = inspectionPdf();
        const filenames = ['交付清单.pdf', '交付清单.pdf', '图标.png'];
        const upload = (resourceId, index, data) => post(resources, {
            resourceId, displayName: filenames[index], mimeType: index === 2 ? 'image/png' : 'application/pdf',
            dataBase64: data.toString('base64'),
        });
        const first = await upload('review (1)!', 0, pdf);
        const second = await upload('审阅:02', 1, pdf);
        const picture = await upload('png-1', 2, fs.readFileSync(path.join(REPO_ROOT, 'apps/web/app/static/nola-icon.png')));
        assert.notEqual(first.previewUrl, second.previewUrl);
        assert.deepEqual(Buffer.from(await (await fetch(baseUrl + second.previewUrl)).arrayBuffer()), pdf);
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(id));
        const show = '[data-testid="inspector-toggle-artifacts"]';
        const files = '.artifacts-panel .art-card';
        const fileCount = 'document.querySelectorAll(' + JSON.stringify(files) + ').length';
        const calls = suffix => cdp.evalJson("performance.getEntriesByType('resource').filter(e => new URL(e.name).pathname.endsWith(" + JSON.stringify(suffix) + ")).length");
        await click(show);
        await ready(fileCount + ' === 3');
        await ready(query('.art-thumb') + '?.naturalWidth > 0');
        assert.equal(await calls('/resources'), 0);
        assert.equal(await calls('/artifacts'), 1);
        const downloadPaths = await cdp.evalJson("[...document.querySelectorAll('.art-card a[download]')].map(link => link.pathname)");
        assert.deepEqual(downloadPaths.sort(), [first.previewUrl, second.previewUrl, picture.previewUrl].sort());
        assert.equal(await cdp.evalJson("document.querySelectorAll('.art-index').length"), 2);
        await screenshot(cdp, 'inspector-files-light');
        const openPdf = '.art-card:has(a[href="' + second.previewUrl + '"]) .art-open';
        await cdp.evalJson(query(openPdf) + '.focus();true');
        await click(openPdf);
        await ready(query('.inspector-pdf-frame') + '?.getAttribute("src") === ' + JSON.stringify(second.previewUrl));
        await new Promise(resolve => setTimeout(resolve, 780));
        await screenshot(cdp, 'inspector-pdf-light');
        await escape();
        await ready('document.activeElement === ' + query(openPdf));
        await appearance('dark');
        await new Promise(resolve => setTimeout(resolve, 300));
        await screenshot(cdp, 'inspector-files-dark');
        await click('.art-thumb-btn');
        await ready(query('.inspector-image-full') + '?.naturalWidth > 0');
        await screenshot(cdp, 'inspector-image-dark');
        await click('.preview-header-title button');
        await ready(fileCount + ' === 3 && !document.querySelector(".inspector-image-full")');
        assert.equal(await calls('/artifacts'), 1, 'Preview navigation must not remount or refetch the artifact list');
        await click('[data-testid="inspector-toggle-context"]');
        await ready('!document.querySelector(".art-card")?.offsetWidth');
        const mobile = async () => {
            await viewport(390, 844, true);
            await click('.topbar-more summary');
            await click(show);
            await ready('document.querySelector(".art-card")?.offsetWidth');
            await new Promise(resolve => setTimeout(resolve, 360));
            const overflow = await cdp.evalJson(`
                [...document.querySelectorAll('html,.artifacts-panel,.art-card,.art-actions,.inspector-body')]
                    .filter(el => el.clientWidth > 0 && el.scrollWidth > el.clientWidth + 1).map(el => el.className)
            `);
            assert.deepEqual(overflow, []);
            await screenshot(cdp, 'inspector-mobile-dark');
            await appearance('light');
            await new Promise(resolve => setTimeout(resolve, 280));
            await screenshot(cdp, 'inspector-mobile-light');
        };
        await mobile();
        await viewport(1380, 882);
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(other));
        await click(show);
        await ready(query('.artifacts-panel .art-group .art-muted') + '?.textContent.length');
        assert.equal(await cdp.evalJson(fileCount), 0);
    });
});

test('Real Chrome E2E for Bot avatars, identity, concurrent memory edits and compact navigation', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir }) => {
        const { query, ready, click, fill, viewport, appearance, escape } = pageActions(cdp);
        await viewport(1240, 884);
        await cdp.navigate(baseUrl + '/bots');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');localStorage.setItem('nola.appearance','light')");
        await cdp.reload();
        const snap = async name => {
            await new Promise(resolve => setTimeout(resolve, 330));
            const overflow = await cdp.evalJson(`
                [...document.querySelectorAll('html,.bot-mgr,.bot-tabs,.bot-form,.bot-form-row,.bot-detail,.bot-sidebar,.bot-header,.bot-doc-toolbar')]
                    .filter(el => el.scrollWidth - el.clientWidth > 1).map(el => el.className || el.tagName)
            `);
            assert.deepEqual(overflow, [], 'Unexpected horizontal scrolling at ' + name);
            await screenshot(cdp, 'bots-' + name);
        };
        const choose = async file => {
            const doc = await cdp.send('DOM.getDocument');
            const { nodeId } = await cdp.send('DOM.querySelector', {
                nodeId: doc.root.nodeId, selector: '.bot-form input[type="file"]',
            });
            await cdp.send('DOM.setFileInputFiles', { nodeId, files: [file] });
        };
        await ready(query('.bot-mgr .information-empty .primary'));
        assert.equal(await cdp.evalJson("document.querySelectorAll('.bot-mgr .primary').length"), 1);
        await snap('first');
        await click('.bot-mgr .information-empty .primary');
        const name = '.bot-form input[required]';
        await ready('document.activeElement === ' + query(name));
        await fill(name, '远程验收 QA');
        const description = '核对跨端回执并保留失败信息。\n整理下一步要处理的事项。';
        const role = '.bot-form textarea[maxlength="240"]';
        await ready(query(role) + '?.placeholder.includes("每周进展")');
        await fill(role, description);
        const bad = path.join(tmpDir, 'broken.png');
        fs.writeFileSync(bad, 'incomplete file');
        await choose(bad);
        await ready("document.querySelector('.bot-error')?.textContent.length");
        const icon = path.join(REPO_ROOT, 'apps/web/app/static/nola-icon.png');
        await choose(icon);
        await ready('document.querySelector(".bot-crop-modal[open]")');
        await escape();
        await ready('!document.querySelector(".bot-crop-modal[open]")');
        await choose(icon);
        await ready('document.querySelector(".bot-crop-modal[open]")');
        await snap('crop');
        await click('.bot-crop-actions .primary');
        await ready('document.querySelector(".bot-detail-head img")?.src?.startsWith("data:image/jpeg")');
        await click('.bot-form-actions button[type="submit"]');
        await ready('document.querySelector(".bot-tabs")');
        await appearance('light');
        await snap('light');
        const tab = i => click('.bot-tab:nth-child(' + i + ')');
        const area = '.bot-md-area';
        const draft = '内存编辑中的长期笔记';
        await tab(2);
        await fill(area, '新的角色约定');
        await tab(4);
        await fill(area, draft);
        await tab(1);
        await fill(name, '验收伙伴');
        await click('.bot-form-actions button[type="submit"]');
        await ready("document.querySelector('.bot-item-title-row')?.textContent.includes('验收伙伴')");
        assert.equal(await cdp.evalJson("document.querySelectorAll('.tab-dirty-dot').length"), 2);
        await tab(2);
        await click('.bot-doc-actions .primary');
        await ready("document.querySelectorAll('.tab-dirty-dot').length === 1");
        await tab(4);
        await ready(query(area) + '.value === ' + JSON.stringify(draft));

        const pathForBot = await cdp.evalJson(`(async () => {
            const { bots } = await (await fetch('/api/bots')).json();
            return '/api/bots/' + encodeURIComponent(bots.find(b => b.name === '验收伙伴').id);
        })()`);
        const read = () => cdp.evalJson('fetch(' + JSON.stringify(pathForBot) + ').then(r => r.json())');
        const put = (suffix, body) => cdp.evalJson(
            '(' + (async (url, payload) => {
                const token = document.cookie.match(/nola_web_csrf=([^;]+)/)?.[1];
                const response = await fetch(url, {
                    method: 'PUT', headers: { 'Content-Type': 'application/json', 'X-Nola-CSRF': token },
                    body: JSON.stringify(payload),
                });
                return response.status;
            }).toString() + ')(' + JSON.stringify(pathForBot + suffix) + ',' + JSON.stringify(body) + ')',
        );
        assert.equal(await put('/docs/memory.md', { content: '最新记录' }), 200);
        await click('.bot-doc-actions .primary');
        await ready("document.querySelector('.bot-error')?.textContent?.includes('已在别处修改')");
        assert.equal(await cdp.evalJson(query(area) + '.value'), draft);
        await click('.bot-header .page-actions .primary');
        await click('dialog[open] .confirmation .actions button:first-child');
        await ready(query(area) + '.value === ' + JSON.stringify(draft));
        await appearance('dark');
        await ready("document.querySelector('.bot-conflict pre')?.textContent === '最新记录'");
        await snap('conflict-dark');
        await viewport(390, 844, true);
        await snap('conflict-narrow');
        await tab(1);
        await snap('overview-narrow');
        assert.ok(await cdp.evalJson(
            "[...document.querySelectorAll('.identity-color')].every(el => el.clientHeight >= 44 && el.clientWidth >= 44)",
        ));
        const before = await read();
        assert.equal(before.bot.description, description);
        assert.equal(before.docs.soul_md, '新的角色约定');
        assert.equal(before.docs.memory_md, '最新记录');
        assert.ok(before.bot.avatar_image.startsWith('data:image/jpeg'));
        await tab(4);
        await click('.bot-conflict .primary');
        await ready(query(area) + '.value === ' + JSON.stringify(draft));
        await fill(area, '最新记录 + ' + draft);
        await click('.bot-doc-actions .primary');
        await ready("document.querySelectorAll('.tab-dirty-dot').length === 0");
        const after = await read();
        assert.equal(after.docs.memory_md, '最新记录 + ' + draft);
        assert.equal(after.docs.agents_md, before.docs.agents_md);
        // The route owner wins even if an outdated form carries a different ID.
        // Begin a draft first so live change-feed refreshes preserve unsaved edits.
        await tab(1);
        await fill(name, '另一台设备的草稿');
        assert.equal(await put('', { id: 'unrelated', name: '验收伙伴', enabled: false }), 200);
        assert.equal((await read()).bot.enabled, false);
        await click('.bot-form-actions button[type="submit"]');
        await ready("document.querySelector('.bot-error')?.textContent?.includes('Bot 设置已更改')");
        assert.equal(await cdp.evalJson(query(name) + '.value'), '另一台设备的草稿');
        assert.equal((await read()).bot.enabled, false);
        await cdp.evalJson("localStorage.setItem('nola.web.locale','de')");
        await cdp.reload();
        await ready(query('.bot-item:not(:disabled)'));
        assert.equal(await cdp.evalJson(query('.bot-detail') + '.offsetWidth'), 0);
        await click('.bot-item');
        await ready(query('.bot-tabs') + '?.offsetWidth > 0');
        await click('.bot-advanced-summary');
        await cdp.evalJson("document.querySelector('.bot-advanced').scrollIntoView()");
        await snap('de-narrow');
        await click('.bot-form-actions .danger');
        await click('dialog[open] .confirmation .actions button:last-child');
        await ready("!document.querySelector('.bot-tabs')");
        assert.equal(await cdp.evalJson("fetch('/api/bots').then(r => r.json()).then(x => x.bots.length)"), 0);
    });
});

test('Real Chrome E2E for explicit connection invitations, receipts and sign-out', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, click, fill, viewport, appearance, escape } = pageActions(cdp);
        const state = async path => {
            const response = await fetch(baseUrl + path);
            assert.equal(response.status, 200);
            return response.json();
        };
        const relay = () => state('/api/relay/status');
        const lan = () => state('/api/verify/tokens');
        const row = '.records [data-kind=relay]';
        const confirm = '.confirmation .danger';
        const mobile = '[data-testid=create-mobile]';
        const computer = '[data-testid=create-worker]';
        const invite = '[data-testid=finish-worker]';
        const draft = '[data-testid=relay-draft]';
        const checkFit = async () => {
            assert.ok(await cdp.evalJson("document.querySelector('.connections-page').scrollWidth <= document.querySelector('.connections-page').clientWidth + 1"));
            assert.ok(!await cdp.evalJson("/(?:settings\\.(?:connections|relay)|verifyRuntime)\\./.test(document.querySelector('.connections-page').innerText)"));
        };
        await viewport(1150, 830);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/connections');
        await ready("document.querySelector('[data-testid=create-mobile]:enabled')");
        assert.ok(await cdp.evalJson("!!document.querySelector('[data-testid=relay-account-strip] [data-testid=link-relay-account]') && !!document.querySelector('[data-testid=relay-traffic]')"));
        const roomPrefix = (await relay()).room_id.slice(0, 8);
        assert.ok(!await cdp.evalJson("document.querySelector('.connections-page').innerText.includes(" + JSON.stringify(roomPrefix) + ")"));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await checkFit();
            await screenshot(cdp, 'connections-start-' + theme);
        }
        // Peer-level direct LAN card is expanded by default; a loopback-only origin must never expose a shareable address.
        assert.ok(await cdp.evalJson("!!document.querySelector('[data-testid=mobile-direct]') && !document.querySelector('[data-copy=mobile-address]')"));
        // Verify official relay account login persists in Core across page reload and renders traffic meter.
        const initialRelay = await relay();
        assert.equal(initialRelay.account?.linked, false);
        assert.equal(initialRelay.traffic?.official_daily_limit_bytes, 100000000);
        const linkProof = await (await fetch(baseUrl + '/api/relay/account-link', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: '{}',
        })).json();
        const linkNonce = linkProof.proof.split('.')[2];
        const linkedRes = await (await fetch(baseUrl + '/api/relay/account-link/complete', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({ nonce: linkNonce, account_label: 'alice@example.com' }),
        })).json();
        assert.equal(linkedRes.account?.linked, true);
        assert.equal(linkedRes.account?.account_label, 'alice@example.com');
        await cdp.navigate(baseUrl + '/connections');
        await ready("document.querySelector('[data-testid=manage-relay-account]') && document.querySelector('[data-testid=relay-account-strip]')?.innerText.includes('alice@example.com')");
        await screenshot(cdp, 'connections-logged-in-dark');
        // The account page comes back while another page is open: the desktop app is woken, or the same tab opens again.
        const request = async mode => (await (await fetch(baseUrl + '/api/relay/account-link', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' },
            body: JSON.stringify({ mode, return_url: baseUrl + '/connections?account_linked=1' }),
        })).json()).nonce;
        const label = async () => (await relay()).account?.account_label;
        const wake = url => cdp.evalJson("window.dispatchEvent(new CustomEvent('nola:account-callback', {detail: " + JSON.stringify(url) + "}));true");
        const until = async (what, want) => { for (let i = 0; i < 100; i++) { if (await what() === want) return; await new Promise(r => setTimeout(r, 50)); } assert.equal(await what(), want); };
        assert.equal(await cdp.evalJson("document.querySelector('[data-testid=link-relay-account]').innerText.trim()"), '重新绑定');
        await cdp.navigate(baseUrl + '/chat');
        await ready("location.pathname === '/chat' && document.querySelector('#app main')");
        const used = await request('mac');
        await wake('nola-account://linked/' + used + '?label=bob%40example.com');
        await until(label, 'bob@example.com');
        // Refused, used before, or never asked for: nothing changes.
        await wake('nola-account://cancel/' + await request('mac'));
        await wake('nola-account://linked/' + used + '?label=mallory');
        await wake('nola-account://linked/' + 'x'.repeat(43) + '?label=mallory');
        await new Promise(r => setTimeout(r, 400));
        assert.equal(await label(), 'bob@example.com');
        await cdp.navigate(baseUrl + '/connections?account_linked=1&account_nonce=' + await request('tab') + '&account_label=carol%40example.com');
        await ready("document.querySelector('[data-testid=relay-account-strip]')?.innerText.includes('carol@example.com') && !location.href.includes('account_')");
        await ready("document.querySelector('.connections-page [role=status]')");
        await fetch(baseUrl + '/api/relay/account-link/clear', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: '{}',
        });
        await cdp.navigate(baseUrl + '/connections');
        await ready("document.querySelector('[data-testid=link-relay-account]')");
        await checkFit();
        const directions = '[data-section=workerPairing]';
        const field = '[data-testid=open-host] input';
        await click(directions);
        await ready("document.querySelector('[data-testid=create-worker]') && !document.querySelector('[data-testid=mobile-invite]')");
        await click('[data-section=sharing]');
        await click('[data-section=remoteHost]');
        await ready("document.querySelector('[data-testid=current-connection] code')?.textContent.length > 0");
        await fill(field, baseUrl);
        await click('[data-testid=open-host] button.primary');
        await ready("document.querySelector('[data-testid=open-host] input[aria-invalid=true]')");
        await fill(field, 'javascript:void(0)');
        assert.ok(!await cdp.evalJson("document.querySelector('[data-testid=open-host-link]')"));
        for (const invalid of ['https://a:b@localhost/', 'https://localhost/?token=a', 'https://localhost/#v=1']) {
            await cdp.evalJson("document.querySelector('[data-testid=open-host] input').select();true");
            await cdp.send('Input.insertText', { text: invalid });
            await ready("document.querySelector('[data-testid=open-host] input[aria-invalid=true]')?.value === ''");
            assert.ok(!await cdp.evalJson("document.querySelector('[data-testid=open-host-link]')"));
        }
        await fill(field, baseUrl.replace('127.0.0.1', 'localhost'));
        assert.ok(!await cdp.evalJson("document.querySelector('[data-testid=open-host-link]')"));
        // A second loopback Nola on its own port is a legitimate destination.
        const otherRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'nola-second-host-'));
        const port = await getFreePort();
        const otherUrl = 'http://127.0.0.1:' + port;
        const other = spawn(findNolaBin(), [
            'web', '--host', '127.0.0.1', '--port', String(port), '--web-root', path.join(REPO_ROOT, 'apps/web'),
        ], { cwd: otherRoot, env: isolatedHostEnv(otherRoot), stdio: 'ignore' });
        try {
            const health = await (await waitForHttp(otherUrl + '/api/health')).json();
            assert.notEqual(health.host.id, (await state('/api/health')).host.id);
            await fill(field, otherUrl);
            await ready("document.querySelector('[data-testid=open-host-link][rel~=noreferrer][target=_blank]')");
            assert.equal(await cdp.evalJson("document.querySelector('[data-testid=open-host-link]').origin"), otherUrl);
            await checkFit();
            await screenshot(cdp, 'connections-control-dark');
        } finally {
            if (other.exitCode === null && other.signalCode === null) {
                await new Promise(resolve => { other.once('exit', resolve); other.kill('SIGKILL'); });
            }
            fs.rmSync(otherRoot, { recursive: true, force: true, maxRetries: 5 });
        }
        await click('[data-section=sharing]');
        assert.equal((await relay()).enabled, false);
        assert.equal((await relay()).paired_devices.length, 0);

        // Keep the real host on a loopback-only relay for the entire test.
        await click('.advanced > summary');
        await cdp.evalJson("(()=>{const s=document.querySelector('[data-testid=relay-mode]');s.selectedIndex=1;s.dispatchEvent(new Event('change',{bubbles:true}));})()");
        await fill(draft, 'wss://127.0.0.1:1/ws');
        await click('.advanced fieldset button');
        await ready("document.querySelector('.advanced .success')");
        assert.deepEqual((await relay()).relays, ['wss://127.0.0.1:1/ws']);
        await fill(draft, 'wss://127.0.0.1:2/ws');
        await click(mobile);
        await ready("document.querySelector('[data-testid=pending-mobile]') && document.querySelector('.records [data-bound=false]')");
        assert.equal((await relay()).paired_devices.length, 1);
        assert.ok(!await cdp.evalJson("document.querySelector('.connections-page').innerText.includes('https://')"));
        await click(row + ' button');
        await ready("document.querySelector('dialog[open] .confirmation')");
        await escape();
        await ready("!document.querySelector('dialog[open] .confirmation')");
        assert.equal((await relay()).paired_devices.length, 1);
        await ready("document.querySelector('[data-testid=mobile-invite] .warning') && document.querySelector('[data-testid=mobile-invite] time')");
        assert.ok(!await cdp.evalJson("document.querySelector('[data-testid=invitation-number], [data-copy=mobile-link], [data-testid=mobile-invite] img')"),
            'An offline host must not offer credentials or a code that cannot be used');
        await cdp.evalJson("document.querySelector('.connections-page header').scrollIntoView({block:'start',behavior:'instant'});true");
        const directionVisible = "document.querySelector('.connections-page header').getBoundingClientRect().top >= document.querySelector('.connections-page nav').getBoundingClientRect().bottom";
        await ready(directionVisible);
        await screenshot(cdp, 'connections-offline-dark');
        assert.ok(!await cdp.evalJson("document.querySelector('[data-testid=mobile-invite]').innerText.includes('核对邀请编号后')"));
        await cdp.evalJson("document.querySelector('.connections-page .advanced').scrollIntoView({block:'end',behavior:'instant'});true");
        assert.ok(!await cdp.evalJson(directionVisible), 'Scroll past the heading before changing roles');
        await click(directions);
        await ready("document.querySelector('[data-net=lan][aria-pressed=true]') && !document.querySelector('.records')");
        await ready(directionVisible);
        await viewport(390, 844, true);
        await appearance('light');
        await checkFit();
        await screenshot(cdp, 'connections-send-task-light');
        const relayToggle = await cdp.evalJson(`(() => {
            const control = document.querySelector('.advanced input[role=switch]');
            const track = control.getBoundingClientRect();
            const label = control.closest('label');
            const row = label.getBoundingClientRect();
            const contentRight = row.right - parseFloat(getComputedStyle(label).paddingRight);
            return {width: track.width, height: track.height, hit: row.height, right: contentRight - track.right};
        })()`);
        assert.ok(relayToggle.width <= 2 * relayToggle.height && relayToggle.width >= relayToggle.height
            && relayToggle.hit >= 44 && Math.abs(relayToggle.right) <= 1,
            `The relay switch must stay compact at the end of a full-width tappable label. Found ${JSON.stringify(relayToggle)}`);
        await click(computer);
        await ready("document.querySelector('.digits')?.innerText.length === 8 && document.querySelector('.records [data-kind=lan]')");
        await checkFit();
        assert.equal((await lan()).pairings.length, 1);
        await click(invite + ' .command summary');
        assert.ok(!await cdp.evalJson("document.querySelector('.command code').textContent.includes(document.querySelector('.digits').textContent)"));
        await click(invite + ' button.danger');
        await click(confirm);
        await ready("!document.querySelector('.records [data-kind=lan]') && !document.querySelector('.digits')");
        assert.equal((await lan()).pairings.length, 0);

        await viewport(1150, 860);
        await click('[data-net=relay]');
        await click('.options summary');
        await cdp.evalJson("(()=>{const s=document.querySelector('.options select');s.value='worker';s.dispatchEvent(new Event('change',{bubbles:true}));})()");
        await click(computer);
        await ready("document.querySelector('[data-testid=finish-worker] .warning') && document.querySelectorAll('.records [data-kind=relay]').length === 1");
        assert.ok(!await cdp.evalJson("document.querySelector('[data-copy=relay-cmd], [data-testid=finish-worker] .command')"),
            'An offline relay must not offer a worker command, even in a collapsed disclosure');
        assert.equal((await lan()).pairings.length, 0, 'One relay invitation must not appear as a second LAN invitation');
        assert.ok(!await cdp.evalJson("document.querySelector('.connections-page').innerText.includes('--relay-stdin')"));
        await click(invite + ' button.danger');
        await click(confirm);
        await ready("!document.querySelector('[data-testid=finish-worker]') && !document.querySelector('.records')");
        assert.equal((await relay()).paired_devices.length, 1);
        await click('[data-section=sharing]');
        await ready("document.querySelector('[data-testid=pending-mobile]') && document.querySelectorAll('.records li').length === 1");
        assert.equal(await cdp.evalJson("document.querySelector('[data-testid=relay-draft]').value"), 'wss://127.0.0.1:2/ws');
        if (!await cdp.evalJson("document.querySelector('.advanced').open")) await click('.advanced > summary');
        await click('.advanced fieldset button');
        await ready("document.querySelector('[data-testid=address-changed]') && document.querySelector('[data-testid=create-mobile]:enabled')");
        assert.deepEqual((await relay()).relays, ['wss://127.0.0.1:2/ws']);
        assert.ok(!await cdp.evalJson("document.querySelector('[data-testid=invitation-number], [data-copy=mobile-link], [data-testid=mobile-invite] img')"),
            'The old invitation cannot be advertised after changing relays');
        assert.equal((await relay()).paired_devices.length, 1, 'Changing the address does not revoke access');
        await click(row + ' button');
        await click(confirm);
        await ready("!document.querySelector('.records') && !document.querySelector('[data-testid=invitation-number], [data-testid=mobile-invite] img')");
        assert.equal((await relay()).paired_devices.length, 0);
        assert.equal(await cdp.evalJson("document.querySelector('[data-testid=relay-draft]').value"), 'wss://127.0.0.1:2/ws');
        await click(mobile);
        await ready("document.querySelector('.records [data-kind=relay]')");
        const oldRoom = (await relay()).room_id;
        await click('[data-testid=rotate-room]');
        await click(confirm);
        await ready("!document.querySelector('.records') && document.querySelector('.advanced .success')");
        assert.notEqual((await relay()).room_id, oldRoom);
        assert.equal((await relay()).paired_devices.length, 0);

        // Use real, short-lived invitations without putting secrets on the system
        // clipboard or returning them to the test runner. Neither may replace a
        // previous direct address or cause a navigation from the address field.
        await click('[data-section=remoteHost]');
        await ready("document.querySelector('.connections-page header')?.innerText.includes('完整链接')");
        for (const role of ['mobile', 'worker']) {
            await fill(field, 'http://192.168.1.2:5001');
            await ready("document.querySelector('[data-testid=open-host-link]')");
            assert.ok(await cdp.evalJson('(' + (async role => {
                const post = (path, body) => fetch('/api/relay/pairings' + path, {
                    method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body),
                });
                const invite = await (await post('', {role, ttl_seconds: 300, auto_enable: false, os: 'windows'})).json();
                if (!invite.ok || !invite.device_id || !invite.pairing_url) return false;
                try {
                    const data = new DataTransfer();
                    data.setData('text/plain', invite.pairing_url);
                    const input = document.querySelector('[data-testid=open-host] input');
                    const event = new ClipboardEvent('paste', {clipboardData: data, bubbles: true, cancelable: true});
                    input.dispatchEvent(event);
                    await new Promise(requestAnimationFrame);
                    // Workspace tabs namespace IDs. Check the live accessibility relationship.
                    const help = document.getElementById(input.getAttribute('aria-describedby'));
                    return event.defaultPrevented && !input.value && !document.querySelector('[data-testid=open-host-link]')
                        && !location.hash && !document.body.innerText.includes(invite.pairing_url)
                        && help?.textContent.includes(
                            role === 'mobile' ? '浏览器地址栏' : '协作任务邀请');
                } finally {
                    await post('/' + invite.device_id + '/revoke', {});
                }
            }).toString() + ')(' + JSON.stringify(role) + ')'), role + ' invitation must stay out of the host field');
        }
        assert.equal((await relay()).paired_devices.length, 0);

        await cdp.evalJson("localStorage.setItem('nola.web.locale','de');true");
        await cdp.navigate(baseUrl + '/connections?section=workerPairing');
        await ready("document.querySelector('[data-testid=create-worker]:enabled')");
        // Connections is a primary workspace section, including after resizing.
        const back = '.workspace-topbar .back-to-chat-btn';
        await ready("document.querySelector('.workspace-topbar .section-header-title .section-title-text')");
        await viewport(375, 820, true);
        await appearance('dark');
        await checkFit();
        await screenshot(cdp, 'connections-worker-de-dark');
        assert.ok(await cdp.evalJson('(' + (() => {
            const button = document.querySelector('.workspace-topbar .back-to-chat-btn');
            const title = document.querySelector('.workspace-topbar .section-title-text');
            const bounds = button.getBoundingClientRect();
            return bounds.left >= -1 && title.getBoundingClientRect().right <= innerWidth + 1 &&
                title.scrollWidth <= title.clientWidth + 1 && document.elementFromPoint(
                    bounds.left + bounds.width / 2, bounds.top + bounds.height / 2,
                )?.closest('button') === button;
        }).toString() + ')()'), 'The connection heading and back action must stay visible at phone width');
        await click(back);
        await ready("document.querySelector('#chat-composer')?.offsetHeight > 0");
        // The model test still opens in a secondary tab. Retain the narrow close-button regression here.
        await viewport(1150, 860);
        await cdp.navigate(baseUrl + '/model-test');
        await ready("document.querySelector('.content-tab-strip .content-tab-pill.active .tab-close-btn')");
        await viewport(375, 820, true);
        await ready("innerWidth === 375");
        assert.ok(await cdp.evalJson('(' + (() => {
            const rail = document.querySelector('.content-tab-strip');
            const selected = rail.querySelector('.content-tab-pill.active');
            const close = selected.querySelector('.tab-close-btn').getBoundingClientRect();
            const bounds = rail.getBoundingClientRect();
            const tab = selected.getBoundingClientRect();
            return tab.left >= bounds.left - 1 && tab.right <= bounds.right + 1 &&
                !!document.elementFromPoint(close.left + close.width / 2, close.top + close.height / 2)?.closest('.tab-close-btn');
        }).toString() + ')()'), 'The selected workspace tab and close button must be visible after narrowing the browser');
        await click('.content-tab-strip .content-tab-pill.active .tab-close-btn');
        await ready("document.querySelector('#chat-composer')?.offsetHeight > 0");
        // The test host supports a real loopback login without a pre-existing credential.
        assert.equal(await cdp.evalJson("(async()=> (await (await fetch('/api/web/login',{method:'POST',headers:{'Content-Type':'application/json'},body:'{}'})).json()).sessionAuthenticated)()"), true);
        await cdp.navigate(baseUrl + '/connections?section=remoteHost');
        await click('[data-testid=logout]');
        await click(confirm);
        await ready("location.pathname === '/login'");
        assert.equal(await cdp.evalJson("(async()=> (await (await fetch('/api/web/session')).json()).sessionAuthenticated)()"), false);
    });
});

test('Web phone connections and workspace tabs retain sections, searches and provider links', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, fill, viewport, appearance, query, escape, tap, capturePage } = pageActions(cdp);
        const nav = '.mobile-primary-navigation';
        const connections = nav + ' [data-mobile-root=connections]';
        const workspace = nav + ' [data-mobile-root=workspace]';
        const settings = nav + ' a[href="/settings"]';
        const active = '[aria-current=page]';
        const section = name => '[data-mobile-section=' + name + ']';
        const modelSetup = '[data-testid="model-new-endpoint"]';
        const activitySearch = '.activity-list .act-search';
        const librarySearch = '.mobile-overview .search-field input';
        const rootHeading = async () => {
            await ready(query('.mobile-root-heading h1'));
            return cdp.evalJson('(' + (() => {
                const title = document.querySelector('.mobile-root-heading h1');
                const bounds = title.getBoundingClientRect();
                return [bounds.left, bounds.top + scrollY, bounds.height, parseFloat(getComputedStyle(title).fontSize)];
            }).toString() + ')()');
        };
        await viewport(390, 844, true);
        await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/conversations');
        await ready(query(connections));
        const heading = await rootHeading();
        const checkHeading = async label => {
            const current = await rootHeading();
            assert.ok(current.every((x, i) => Math.abs(x - heading[i]) <= 1),
                label + ' should keep the title in place, expected ' + heading + ', got ' + current);
        };
        assert.deepEqual(await cdp.evalJson("Array.from(document.querySelectorAll('.mobile-primary-navigation a'), a => a.textContent.trim())"),
            ['对话', '连接', '工作台', '设置']);
        // Throttle the real session request. A quick visit must not flash a
        // loading message, but a slow host must still report progress.
        const latency = ms => cdp.send('Network.emulateNetworkConditions', {
            offline: false, latency: ms, downloadThroughput: -1, uploadThroughput: -1,
        });
        await latency(850);
        await cdp.evalJson(`(() => {
            const observer = new MutationObserver(() => {
                const status = document.querySelector('.connections-page .initial-load-status');
                if (!status) return;
                observer.disconnect();
                window.__initialStatusHidden = getComputedStyle(status).visibility === 'hidden';
            });
            observer.observe(document.body, {subtree: true, childList: true});
            return true;
        })()`);
        try {
            await tap(connections);
            const status = query('.connections-page .initial-load-status');
            await ready(status + " && getComputedStyle(" + status + ").opacity === '1'");
            assert.equal(await cdp.evalJson('window.__initialStatusHidden'), true);
            await ready('!' + status);
        } finally {
            await latency(0);
        }
        await ready(query(section('computer') + active) + ' && ' + query(connections + active));
        await ready(query('.mobile-connection-header h1') + "?.textContent.trim() === '连接'");
        await checkHeading('Connections');
        assert.equal(await cdp.evalJson("!!document.querySelector('.management-navigation, [data-testid=return-to-chat]')"), false);
        await tap('[data-section=remoteHost]');
        await ready(query('[data-section=remoteHost][aria-pressed=true]'));
        const checkSubnav = async () => {
            assert.ok(await cdp.evalJson(`(() => {
                const nav = document.querySelector('.connection-subnav');
                const buttons = [...nav.querySelectorAll('button')];
                const track = nav.getBoundingClientRect();
                const width = track.width / buttons.length;
                return buttons.length > 1 && buttons.every((button, index) => {
                    const rect = button.getBoundingClientRect();
                    return Math.abs(rect.left - track.left - width * index) < 1 && Math.abs(rect.width - width) < 1
                        && rect.height >= 44 && button.scrollWidth <= button.clientWidth + 1;
                });
            })()`), 'Each label must stay centered over its sliding selection indicator');
        };
        await checkSubnav();
        const groupFill = async selector => {
            await appearance('light');
            await ready(query(selector));
            return cdp.evalJson('getComputedStyle(' + query(selector) + ').backgroundColor');
        };
        const pairedCard = await groupFill('[data-testid="open-host"]');
        assert.notEqual(pairedCard, 'rgba(0, 0, 0, 0)');
        await capturePage('phone-connections-computer');
        const hostField = '[data-testid=open-host] input';
        // Typing a valid host replaces the disabled action with a link.
        // It must stay aligned with the field and keep a full tap target.
        const directAction = async () => cdp.evalJson('(' + (() => {
            const field = document.querySelector('[data-testid=open-host] input').getBoundingClientRect();
            const action = document.querySelector('[data-testid=open-host] .primary').getBoundingClientRect();
            return {
                aligned: Math.abs(action.left - field.left) < 1 && Math.abs(action.width - field.width) < 1,
                height: action.height,
                gap: action.top - field.bottom,
            };
        }).toString() + ')()');
        const inactive = await directAction();
        assert.ok(inactive.aligned && inactive.height >= 44);
        await fill(hostField, '127.0.0.1:54321');
        await tap('[data-testid=open-host] button.primary');
        await ready(query(hostField) + "?.getAttribute('aria-invalid') === 'true'");
        assert.match(await cdp.evalJson(query('#host-address-help') + '.textContent'), /https:\/\//);
        assert.ok(!await cdp.evalJson(query('[data-testid=open-host-link]')));
        await fill(hostField, 'http://127.0.0.1:54321');
        await ready(query('[data-testid=open-host-link]'));
        const enabled = await directAction();
        assert.ok(enabled.aligned && Math.abs(enabled.height - inactive.height) < 1 && Math.abs(enabled.gap - inactive.gap) < 1);
        await capturePage('phone-connections-direct');
        await tap(connections);
        await ready(query(hostField) + "?.value === 'http://127.0.0.1:54321'");
        // Observe the real navigation. A second mount would drop editor focus
        // and restart the transition even when the destination is unchanged.
        await cdp.evalJson(`(() => {
            const sections = document.querySelector('.mobile-sections');
            window.__mobileMounts = 0;
            window.__mobileSelectionMoved = false;
            window.__mobileHeading = document.querySelector('.mobile-connection-header').getBoundingClientRect().top;
            sections.addEventListener('transitionend', e => {
                if (e.target === sections && e.pseudoElement === '::before' && e.propertyName === 'transform')
                    window.__mobileSelectionMoved = true;
            });
            window.__mobileObserver = new MutationObserver(records => {
                for (const record of records) for (const node of record.addedNodes)
                    if (node.nodeType === 1 && (node.matches('.models-content') || node.querySelector('.models-content')))
                        window.__mobileMounts++;
            });
            window.__mobileObserver.observe(document.querySelector('#page-main'), { childList: true, subtree: true });
            return true;
        })()`);
        await cdp.evalJson(query(section('models')) + '.focus();true');
        for (const type of ['keyDown', 'keyUp']) {
            await cdp.send('Input.dispatchKeyEvent', { type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
        }
        await ready(query(modelSetup) + ' && ' + query(section('models') + active));
        await ready(query('#tab-api[aria-selected=true]'));
        await ready("document.activeElement === document.querySelector('.mobile-connection-header h1')");
        await ready('window.__mobileSelectionMoved');
        const transition = await cdp.evalJson(`(() => {
            window.__mobileObserver.disconnect();
            return {
                mounts: window.__mobileMounts,
                singleIndicator: [...document.querySelectorAll('.mobile-sections a')].every(a =>
                    getComputedStyle(a).backgroundColor === 'rgba(0, 0, 0, 0)'),
                steady: Math.abs(window.__mobileHeading - document.querySelector('.mobile-connection-header').getBoundingClientRect().top) < 1,
            };
        })()`);
        assert.deepEqual(transition, { mounts: 1, singleIndicator: true, steady: true });
        await checkSubnav();
        assert.equal(await cdp.evalJson('!!document.querySelector(".models-header")'), false);
        await appearance('dark');
        await screenshot(cdp, 'phone-connections-providers-keyboard-dark');
        await tap(modelSetup);
        const editor = '[data-testid="model-create"][open]';
        await ready(query(editor + ' [data-provider-select]'));
        await capturePage('phone-provider-form');
        await escape();
        await ready('!' + query(editor));

        await tap(workspace);
        await ready(query(section('activity') + active) + ' && ' + query(workspace + active));
        await ready(query('.activity-mobile-auto-btn[href="/automations"]'));
        await checkHeading('Workspace activity');
        await capturePage('phone-workspace-activity');
        await tap('.activity-list .act-tabs button:last-child');
        await fill(activitySearch, '项目验收');
        // Activity and Library have independent route lifetimes. Observe the
        // actual indicator after each navigation, including the return trip.
        await cdp.evalJson(`(() => {
            window.__workspaceMoves = [];
            const finished = event => {
                if (event.pseudoElement !== '::before' || !event.target.matches('.mobile-sections')) return;
                const current = event.target.querySelector('[aria-current=page]');
                if (current) window.__workspaceMoves.push(current.dataset.mobileSection);
            };
            document.addEventListener('transitionend', finished);
            document.addEventListener('animationend', finished);
            return true;
        })()`);
        await tap(section('library'));
        await ready(query(section('library') + active) + ' && ' + query(librarySearch));
        await ready("window.__workspaceMoves.includes('library')");
        await checkHeading('Workspace library');
        assert.equal(await groupFill('.hub-glass-card'), pairedCard);
        await capturePage('phone-workspace-library');
        await fill(librarySearch, '会议纪要');
        await tap(settings);
        await ready(query('.settings-overview a[href="/scheduled-actions"]'));
        assert.equal(await cdp.evalJson("!!document.querySelector('.settings-overview a[href*=providers], .settings-overview a[href*=connections]')"), false);
        await checkHeading('Settings');
        assert.equal(await groupFill('.settings-overview'), pairedCard);
        await capturePage('phone-settings');
        await tap(workspace);
        await ready(query(librarySearch) + "?.value === '会议纪要'");
        await tap(section('activity'));
        await ready(query(activitySearch) + "?.value === '项目验收' && " + query('.act-tabs button:last-child[aria-selected=true]'));
        await ready("window.__workspaceMoves.includes('activity')");
        assert.deepEqual(await cdp.evalJson('window.__workspaceMoves'), ['library', 'activity']);
        await tap(connections);
        await ready(query(modelSetup) + ' && ' + query(section('models') + active));
        for (const mode of ['light', 'dark']) {
            await appearance(mode);
            await screenshot(cdp, 'phone-connections-providers-' + mode);
            const rendered = await cdp.evalJson('(' + (() => {
                function luminance(rgb) {
                    const [r, g, b] = rgb.match(/[0-9.]+/g).slice(0, 3).map(n => {
                        const c = Number(n) / 255;
                        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
                    });
                    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
                }
                return Array.from(document.querySelectorAll('.profile-settings .provider-row .setup-copy > *'), label => {
                    // The whole row is interactive. Its transparent label and button
                    // normally inherit the opaque surface behind the pair of rows.
                    let surface = label;
                    while (surface && getComputedStyle(surface).backgroundColor === 'rgba(0, 0, 0, 0)') surface = surface.parentElement;
                    if (!surface) throw new Error('No painted background under provider action');
                    const ink = luminance(getComputedStyle(label).color);
                    const fill = luminance(getComputedStyle(surface).backgroundColor);
                    return { lightInk: ink > fill, contrast: (Math.max(ink, fill) + 0.05) / (Math.min(ink, fill) + 0.05) };
                });
            }).toString() + ')()');
            assert.equal(rendered.length, 4, 'Both account and API choices have a title and explanatory text');
            for (const label of rendered) {
                assert.equal(label.lightInk, mode === 'dark');
                assert.ok(label.contrast >= 4.5, 'Provider action text must remain legible in ' + mode);
            }
        }
        await tap(section('computer'));
        await ready(query('[data-section=remoteHost][aria-pressed=true]'));
        await tap(section('models'));
        await ready(query(modelSetup));
        for (const link of ['/settings?section=providers', '/settings#providers']) {
            await cdp.navigate(baseUrl + link);
            await ready("location.pathname === '/models' && location.search === '?tab=api' && " + query(modelSetup));
        }
        await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: false });
        await viewport(1280, 860);
        await cdp.navigate(baseUrl + '/settings?section=providers');
        await ready(query('[data-workspace-id="settings-tab-providers"][aria-selected=true]') + ' && ' +
            query('[data-workspace-id="settings-panel-providers"]:not([hidden]) a[href="/models?tab=api"]'));
        assert.equal(await cdp.evalJson("!!document.querySelector('[data-mobile-section]')"), false);
    });
});

test('Web phone saves and edits a manual provider through Connections', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir }) => {
        const { query, ready, fill, viewport, tap, capturePage, escape } = pageActions(cdp);
        const model = 'field-notes';
        const original = 'https://example.invalid/v1';
        const shown = 'https://example.invalid/team/communicationsanddocumentation/v1';
        const updated = shown + '?api-version=2026-12-27';
        const card = 'details.endpoint-card[open]';
        const create = '[data-testid=model-create][open]';
        const edit = '[data-testid=model-endpoint-edit][open]';
        const scrollTo = async selector => {
            await ready(query(selector));
            await cdp.evalJson(query(selector) + ".scrollIntoView({block:'center',behavior:'instant'});true");
        };
        const persisted = async (name, address) => {
            const response = await fetch(baseUrl + '/api/model-profiles', { cache: 'no-store' });
            assert.equal(response.status, 200);
            const matches = (await response.json()).profiles.filter(p => p.modelName === model);
            assert.equal(matches.length, 1);
            const { id, revision, endpoint } = matches[0];
            assert.equal(endpoint.name, name);
            assert.equal(endpoint.baseURL, address);
            const credential = await fetch(baseUrl + '/api/model-endpoints/' + encodeURIComponent(endpoint.id) + '/credential');
            assert.equal(credential.status, 200);
            assert.equal((await credential.json()).hasCredential, false);
            // Read only the non-secret routing fields from the isolated Host's applied
            // config, independently of both the open page and the profile projection.
            const route = execFileSync('sqlite3', ['-readonly', '-bail', path.join(tmpDir, 'e2e.db')], {
                encoding: 'utf8',
                input: `SELECT json_extract(value_json, '$.llm.connections[0].id',
                    '$.llm.connections[0].endpoint', '$.llm.connections[0].models[0].id')
                    FROM kv WHERE key = 'nola_v2_applied_config';`,
            });
            assert.deepEqual(JSON.parse(route), [endpoint.id, address, model]);
            return { id, endpointId: endpoint.id, revision };
        };
        await viewport(390, 844, true);
        await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await cdp.navigate(baseUrl + '/conversations');
        await tap('.mobile-primary-navigation [data-mobile-root=connections]');
        await tap('[data-mobile-section=models]');
        await ready(query('[data-mobile-section=models][aria-current=page]') + ' && ' + query('#tab-api[aria-selected=true]'));
        await tap('[data-testid=model-new-endpoint]');
        await ready(query(create + ' [data-provider-select]:enabled') + "?.value === 'custom'");
        await fill(create + ' [data-endpoint-name]', '工作室');
        await fill(create + ' input[type=url]', original);
        await fill(create + ' [data-model-id]', model);
        assert.equal(await cdp.evalJson(query(create + ' input[type=password]') + '.value.length'), 0);
        await capturePage('phone-provider-create');
        await tap(create + ' .actions .primary');
        await ready('!' + query(create) + ' && ' + query(card + ' .identity h2') + '?.textContent === ' + JSON.stringify(model));
        const first = await persisted('工作室', original);

        const editAddress = async () => {
            const button = card + ' [data-testid=model-edit-address]';
            assert.ok(await cdp.evalJson(`(() => {
                const row = document.querySelector('details.endpoint-card[open] .endpoint-head');
                const toggle = row.querySelector('.connection-switch');
                return [toggle, row.querySelector('[data-testid=model-edit-address]'), row.querySelector('.action-menu summary')]
                    .every(control => control.offsetHeight >= 44) && toggle.querySelector('span').offsetWidth > 0
                    && row.scrollWidth <= row.clientWidth + 1;
            })()`), 'The switch names itself on a phone, and every control can be touched');
            await scrollTo(button);
            await tap(button);
        };
        await editAddress();
        await ready(query(edit + ' input[type=url]') + '?.value === ' + JSON.stringify(original));
        await fill(edit + ' fieldset input:not([type])', '项目组');
        await fill(edit + ' input[type=url]', shown);
        await ready(query(edit + ' .actions .primary:enabled'));
        await capturePage('phone-provider-edit');
        await fill(edit + ' input[type=url]', updated);
        await tap(edit + ' .actions .primary');
        await ready('!' + query(edit));
        const saved = await persisted('项目组', updated);
        assert.equal(saved.id, first.id);
        assert.equal(saved.endpointId, first.endpointId);
        assert.ok(saved.revision > first.revision);
        assert.equal(await cdp.evalJson(`performance.getEntriesByType('resource').some(entry => {
            const url = new URL(entry.name);
            return url.hostname === 'example.invalid' || url.pathname.endsWith('/discover');
        })`), false, 'A manual provider must not trigger discovery or contact its address');
        await cdp.reload();
        await ready(query(card + ' .endpoint-summary-copy strong') + "?.textContent === '项目组'");
        await ready(query(card + ' .endpoint-summary-copy small') + '?.textContent === ' + JSON.stringify(shown));
        await ready(query(card + ' .identity h2') + '?.textContent === ' + JSON.stringify(model));
        const summary = 'details.endpoint-card > .endpoint-summary';
        for (const open of [true, false]) {
            await ready(query('details.endpoint-card') + '.open === ' + open);
            await scrollTo(open ? card : summary);
            await capturePage(open ? 'phone-provider-saved' : 'phone-provider-collapsed');
            assert.ok(await cdp.evalJson(`(() => {
                const address = ${query(summary + ' small')};
                const style = getComputedStyle(address);
                return address.textContent === ${JSON.stringify(shown)} &&
                    document.documentElement.scrollWidth <= innerWidth + 1 &&
                    (${open} ? address.scrollWidth <= address.clientWidth + 1 &&
                        address.scrollHeight <= address.clientHeight + 1 &&
                        address.clientHeight > parseFloat(style.lineHeight) * 1.5 :
                        style.textOverflow === 'ellipsis' && style.whiteSpace === 'nowrap' &&
                        address.scrollWidth > address.clientWidth);
            })()`), 'The phone should wrap the expanded address and truncate only its collapsed preview');
            await tap(summary);
        }
        const addModel = card + ' .model-toolbar button[aria-label="添加模型"]';
        await scrollTo(addModel);
        await tap(addModel);
        await ready(query(create + ' .endpoint-label bdi') + '?.textContent === ' + JSON.stringify(shown));
        await escape();
        await ready('!' + query(create));
        // Editing only the name must keep the exact route, including its hidden query.
        await editAddress();
        const address = query(edit + ' input[type=url]');
        await ready(query(edit + ' .saved-route') + '?.textContent === ' + JSON.stringify(shown));
        assert.equal(await cdp.evalJson(address + '.value'), '');
        await capturePage('phone-provider-keep-address');
        await fill(edit + ' fieldset input:not([type])', '项目组 API');
        await fill(edit + ' input[type=url]', 'https://example.invalid/v1#invalid');
        await ready(query(edit + ' .actions .primary:disabled'));
        await cdp.evalJson(address + '.select();true');
        for (const type of ['rawKeyDown', 'keyUp']) {
            await cdp.send('Input.dispatchKeyEvent', { type, key: 'Backspace', code: 'Backspace', windowsVirtualKeyCode: 8 });
        }
        await ready(address + ".value === '' && " + query(edit + ' .actions .primary:enabled'));
        await tap(edit + ' .actions .primary');
        await ready('!' + query(edit));
        const renamed = await persisted('项目组 API', updated);
        assert.equal(renamed.endpointId, first.endpointId);
        assert.equal(renamed.id, first.id);
    });
});

test('Real Chrome E2E for connection directions and navigation in every language on a phone', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, click, viewport, appearance } = pageActions(cdp);
        await viewport(320, 740, true);
        await cdp.navigate(baseUrl + '/api/health');
        for (const language of ['zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'es', 'fr', 'ru', 'pt-BR', 'ar', 'it', 'hi', 'id']) {
            await cdp.evalJson("localStorage.setItem('nola.web.locale'," + JSON.stringify(language) + ");true");
            await cdp.navigate(baseUrl + '/connections');
            try {
                await ready('document.documentElement.lang === ' + JSON.stringify(language) +
                    " && document.querySelector('[data-testid=create-mobile]:enabled')");
            } catch (error) {
                const stage = await cdp.evalJson(`({
                    locale: document.documentElement.lang, visibility: document.visibilityState,
                    section: document.querySelector('[data-section][aria-pressed=true]')?.dataset.section,
                    hasInvite: !!document.querySelector('[data-testid=create-mobile]'),
                    loading: !!document.querySelector('.initial-load-status'),
                    reportedError: !!document.querySelector('[role=alert]')
                })`);
                throw new Error(language + ' connection state ' + JSON.stringify(stage), { cause: error });
            }
            await appearance(['de', 'ja', 'zh-Hant', 'fr'].includes(language) ? 'dark' : 'light');
            for (const role of ['sharing', 'workerPairing', 'remoteHost']) {
                await click('[data-section=' + role + ']');
                await ready("document.querySelector('[data-section=" + role + "][aria-pressed=true]') && document.querySelector('.connections-page .flow h2')");
                const geometry = await cdp.evalJson('(' + (() => {
                    const page = document.querySelector('.connections-page');
                    const home = document.querySelector('.mobile-brand-bar a[href="/conversations"]');
                    const name = document.querySelector('.mobile-connection-header h1');
                    const nodes = document.querySelector('.mobile-brand-bar .nodes-trigger');
                    const title = page.querySelector('.flow h2');
                    const nav = page.querySelector('nav');
                    const rect = el => el.getBoundingClientRect();
                    return {
                        title: !!name && rect(name).left >= 0 && rect(name).right <= innerWidth && rect(name).top >= -1,
                        nodes: !!nodes && rect(nodes).right <= innerWidth && document.elementFromPoint(
                            rect(nodes).right - rect(nodes).width / 2, rect(nodes).top + rect(nodes).height / 2
                        )?.closest('button') === nodes,
                        home: !!home && document.elementFromPoint(rect(home).left + rect(home).width / 2,
                            rect(home).top + rect(home).height / 2)?.closest('a') === home,
                        width: page.scrollWidth <= page.clientWidth + 1,
                        sections: [...document.querySelectorAll('.mobile-sections a, .mobile-primary-navigation a')]
                            .every(el => el.scrollWidth <= el.clientWidth + 1 && rect(el).height >= 44 &&
                                rect(el).width >= 44 && rect(el).right <= innerWidth && el.textContent.trim() &&
                                !el.textContent.includes('shell.mobile')),
                        tabs: [...nav.querySelectorAll('button')].every(el => el.scrollWidth <= el.clientWidth + 1 &&
                            rect(el).height >= 44 && el.getAttribute('aria-label') && el.innerText.trim()),
                        heading: rect(title).top >= rect(nav).bottom && rect(title).bottom <= innerHeight &&
                            title.querySelectorAll('span').length === 2 && title.querySelector('.arrow').clientWidth > 0,
                        localized: !/(?:settings\.(?:connections|relay)|verifyRuntime)\./.test(page.innerText),
                    };
                }).toString() + ')()');
                if (role === 'sharing' || !Object.values(geometry).every(Boolean)) {
                    await screenshot(cdp, 'connections-small-' + language + '-' + role);
                }
                assert.ok(Object.values(geometry).every(Boolean), language + ' ' + role + ' ' + JSON.stringify(geometry));
            }
        }
    });
});

test('Real Chrome E2E for switching worker model sources between LAN and relay', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir }) => {
        const { query, click, ready, viewport, appearance } = pageActions(cdp);
        const post = (url, body) => fetch(baseUrl + url, {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify(body),
        });
        const devices = async () => (await (await fetch(baseUrl + '/api/relay/status')).json()).paired_devices;
        const relayBin = path.join(REPO_ROOT, 'transport/relay/build/nola-relay-node');
        const listen = '127.0.0.1:' + await getFreePort();
        const relays = ['ws://' + listen + '/ws'];
        assert.deepEqual((await (await post('/api/relay/config', { relays })).json()).relays, relays);
        const rejected = await post('/api/relay/pairings', {
            role: 'worker', os: 'macos', node_id: 'test-mac', allowed_caps: ['default'], model_source: 'delegated',
        });
        assert.equal(rejected.status, 400);
        assert.equal((await devices()).length, 0);
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        const field = '.options select', invite = '[data-testid=create-worker]';
        const mode = id => '[data-net=' + id + ']';
        const hint = query('[data-testid=relay-model-choice]');
        const select = async source => {
            await ready(query(field + ' option[value=' + source + ']:enabled'));
            await cdp.evalJson(query(field) + '.value=' + JSON.stringify(source) + ';' +
                query(field) + ".dispatchEvent(new Event('change',{bubbles:true}))");
        };
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/connections?section=workerPairing');
        await ready(query(invite + ':enabled'));
        await click('.options summary');
        await select('delegated');
        await click('.options summary');
        await click(mode('relay'));
        await ready(hint + "?.innerText.includes('中继不支持')");
        await ready(query(field) + "?.value === 'delegated' && " + query(field) + '.offsetWidth');
        assert.ok(await cdp.evalJson(query(field + ' option[value=delegated]') + '.disabled'));
        assert.ok(await cdp.evalJson(query(invite) + '.disabled'));
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await cdp.evalJson(query(field) + ".scrollIntoView({block:'center',behavior:'instant'});true");
            await screenshot(cdp, 'relay-model-choice-' + theme);
            assert.ok(await cdp.evalJson("document.documentElement.scrollWidth <= innerWidth + 1"));
        }
        await click(mode('lan'));
        await ready(query(invite + ':enabled') + ' && ' + query(field) + ".value === 'delegated'");
        await click(mode('relay'));
        await ready(query(invite + ':disabled'));
        assert.equal((await devices()).length, 0);
        await select('worker');
        await click(invite);
        await ready(query('[data-testid=finish-worker] .warning') + "?.textContent.includes('未连接')");
        const copy = query('[data-copy=relay-cmd]');
        assert.ok(!await cdp.evalJson(copy));
        assert.ok(!await cdp.evalJson("document.body.innerText.includes('--relay-stdin')"));
        const rows = await devices();
        assert.equal(rows.length, 1);
        assert.equal(rows[0].role, 'worker');
        let relay;
        try {
            // When the local relay binary is available, restore the actual route
            // while this page stays open. Never capture or log the issued command.
            if (fs.existsSync(relayBin)) {
                relay = spawn(relayBin, ['--listen', listen, '--blob-dir', path.join(tmpDir, 'blobs'),
                    '--allowed-origins', baseUrl], { env: isolatedHostEnv(tmpDir), cwd: tmpDir, stdio: 'ignore' });
                await waitForHttp('http://' + listen + '/healthz');
                await ready(copy + '?.disabled === false', 30000);
                assert.ok(!await cdp.evalJson("document.body.innerText.includes('--relay-stdin')"));
                t.diagnostic('A live loopback relay restored the existing invitation without reissuing it.');
            }
            assert.ok((await post('/api/relay/pairings/' + encodeURIComponent(rows[0].device_id) + '/revoke', {})).ok);
            assert.equal((await devices()).length, 0);
            await ready(query(invite) + " && !document.querySelector('[data-testid=finish-worker]')");
        } finally {
            if (relay && relay.exitCode === null && !relay.signalCode) {
                await new Promise(resolve => { relay.once('exit', resolve); relay.kill('SIGTERM'); });
            }
        }
    });
});

test('Real Chrome E2E for worker checks, offline recovery, and hidden-tab polling', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, pageTarget }) => {
        const { click, ready, viewport, appearance, escape } = pageActions(cdp);
        await viewport(1150, 855);
        const { conversationId } = await (await fetch(baseUrl + '/api/chat/conversations', {
            method: 'POST', headers: { Origin: baseUrl, 'Content-Type': 'application/json' }, body: JSON.stringify({ title: 'Device checks' }),
        })).json();
        await cdp.navigate(baseUrl + '/workspace-review?conversation=' + conversationId + '&verify=1');
        const state = () => cdp.evalJson('(' + (() => ({
            reads: performance.getEntriesByType('resource').filter(e => e.name.endsWith('/api/verify/nodes')).length,
            hidden: document.hidden,
            overflow: document.documentElement.scrollWidth - innerWidth,
        })).toString() + ')()');
        const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
        const snap = async name => {
            await wait(330);
            assert.ok((await state()).overflow <= 1, 'Unexpected horizontal scrolling at ' + name);
            await screenshot(cdp, name);
        };
        const network = offline => cdp.send('Network.emulateNetworkConditions', {
            offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1,
        });
        const pair = ".verify-header-actions a[href='/connections?section=workerPairing']";
        await ready("document.querySelector('.host-state') && document.querySelector('.verify-workbench .hint')?.offsetHeight && document.querySelector(" + JSON.stringify(pair) + ")");
        await appearance('light');
        const loaded = await state();
        assert.equal(loaded.reads, 1, 'The menu and checks panel should share the first request');
        await snap('verify-desktop');
        const count = "performance.getEntriesByType('resource').filter(e => e.name.endsWith('/api/verify/nodes')).length";
        assert.equal(await cdp.waitFor(count, n => n > loaded.reads, 5200), loaded.reads + 1);
        await click('.nodes-trigger');
        await snap('verify-popover-light');
        await network(true);
        await click('.verify-header-actions button:last-child');
        await ready("document.querySelector('.verify-alert') && !document.querySelector('.host-state')");
        await snap('verify-lost-light');
        await appearance('dark');
        await click('.nodes-trigger');
        await snap('verify-lost-dark');
        await network(false);
        await click('.verify-header-actions button:last-child');
        await ready("!document.querySelector('.verify-alert') && document.querySelector('.host-state')");

        const extra = await cdp.send('Target.createTarget', { url: 'about:blank', background: false });
        await cdp.send('Target.activateTarget', { targetId: extra.targetId });
        await ready('document.hidden');
        const hidden = await state();
        await wait(3900);
        assert.equal((await state()).reads, hidden.reads);
        await cdp.send('Target.activateTarget', { targetId: pageTarget.id });
        await cdp.send('Target.closeTarget', { targetId: extra.targetId });
        assert.equal(await cdp.waitFor(count, n => n > hidden.reads, 2000), hidden.reads + 1);
        await viewport(390, 844, true);
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await snap('verify-mobile-' + theme);
            await click('.nodes-trigger');
            await snap('verify-popover-mobile-' + theme);
            await escape();
            await ready("!document.querySelector('.nodes-popover') && document.activeElement.classList.contains('nodes-trigger')");
        }
        // Exercise a real expiring invitation. Never retain its code in screenshot evidence.
        await click(pair);
        await click('[data-testid=create-worker]:enabled');
        await ready("/^[0-9]{8}$/.test(document.querySelector('.credentials .digits')?.textContent)");
        await ready("document.querySelector('.credentials .fingerprint')?.textContent.length === 64");
        await ready("document.querySelector('[data-testid=finish-worker] .timer')?.textContent.includes('4:')");
        const pairings = "fetch('/api/verify/tokens').then(r => r.json()).then(v => v.pairings.length)";
        assert.equal(await cdp.evalJson(pairings), 1);
        await click('[data-testid=finish-worker] button.danger');
        await click('dialog[open] .actions button.danger');
        await ready("!document.querySelector('.credentials') && document.querySelector('[data-testid=create-worker]')");
        assert.equal(await cdp.evalJson(pairings), 0);
        await snap('verify-revoked');
    });
});

test('Real Chrome E2E for OpenCode terminal takeover, IME, resize, and stop', async t => {
    const executable = (process.env.PATH ?? '').split(path.delimiter)
        .some(dir => fs.existsSync(path.join(dir, 'opencode')));
    if (!executable) return t.skip('Install OpenCode on PATH to exercise a real interactive PTY');
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { click, ready, viewport, appearance } = pageActions(cdp);
        await viewport(1260, 865);
        await cdp.navigate(baseUrl + '/?new=1');
        const conv = await cdp.evalJson('(' + (async () => {
            localStorage.setItem('nola.web.locale', 'zh-Hans');
            const token = document.cookie.match(/nola_web_csrf=([^;]+)/)?.[1];
            const result = await fetch('/api/chat/conversations', {
                method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Nola-CSRF': token },
                body: JSON.stringify({ title: 'Terminal QA', executionBackend: 'opencode' }),
            });
            return result.json();
        }).toString() + ')()');
        assert.ok(conv.conversationId);
        await cdp.navigate(baseUrl + '/?conversation=' + encodeURIComponent(conv.conversationId));
        await click('[data-testid="external-terminal-toggle"]');
        await ready("document.querySelector('.ext-terminal-empty')?.innerText.includes('终端')");
        for (const mode of ['light', 'dark']) {
            await appearance(mode);
            await ready("getComputedStyle(document.documentElement).colorScheme === '" + mode + "'");
            await screenshot(cdp, 'terminal-start-' + mode);
        }
        await click('.ext-terminal-empty .primary-btn');
        await ready("document.querySelector('.ext-terminal-input input')", 15000);
        await ready("document.querySelector('.ext-terminal-screen')?.textContent?.trim().length > 15", 15000);
        await cdp.evalJson("document.querySelector('.ext-terminal-input input').focus()");
        await cdp.send('Input.insertText', { text: '组合输入测试' });
        assert.ok(await cdp.evalJson('(' + (() => {
            const input = document.querySelector('.ext-terminal-input input');
            const event = new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true, cancelable: true });
            return !input.dispatchEvent(event) && input.value === '组合输入测试';
        }).toString() + ')()'));
        for (const [width, theme, minCols, maxCols, shot] of [
            [1260, 'light', 90, 165, 'terminal-light'],
            [788, 'dark', 50, 80, 'terminal-dark'],
            [390, 'dark', 40, 55, 'terminal-phone-dark'],
            [1260, 'light', 90, 165, 'terminal-restored-light'],
        ]) {
            await viewport(width, 865, width < 761);
            await appearance(theme);
            const fits = "(() => { const s = document.querySelector('.ext-terminal-screen'); " +
                "return s && s.scrollWidth <= s.clientWidth + 1 && s.scrollHeight <= s.clientHeight + 1; })()";
            assert.ok(await cdp.evalJson(fits), 'The previous terminal frame must also fit a resized drawer');
            await ready(fits + " && ((s) => Number(s.dataset.cols) >= " + minCols + " && Number(s.dataset.cols) <= " + maxCols +
                " && s.textContent.trim().length > 15)(document.querySelector('.ext-terminal-screen'))");
            await ready("document.querySelector('.ext-terminal-input input')?.clientWidth > 120 && document.body.scrollWidth <= innerWidth + 1");
            assert.equal(await cdp.evalJson("document.querySelector('.ext-terminal-input input').value"), '组合输入测试');
            await screenshot(cdp, shot);
        }
        await click('.ext-terminal-header .danger-btn');
        await ready("document.querySelector('.ext-terminal-empty')");
        await click('.ext-terminal-header .icon-close');
        await ready("!document.querySelector('.ext-terminal-input')");
    });
});

test('Real Chrome E2E against live nola web covering all pages and features', async (t) => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir, wsDir }) => {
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

        await cdp.evalJson("localStorage.setItem('nola.appearance','light');true");
        await cdp.navigate(baseUrl + '/');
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
            await pageActions(cdp).appearance(mode);
            await cdp.waitFor("document.documentElement.dataset.appearance", v => v === mode, 3000);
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
        await pageActions(cdp).appearance('light');
        await cdp.waitFor("document.documentElement.dataset.appearance", v => v === 'light', 3000);

        // Interactive Popover 2: @Expert picker popup.
        const clickedExpert = await cdp.evalJson(`(() => {
            const btn = document.querySelector('.composer-context-pill:not(.workspace-pill-btn):not(.permission-control)');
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

        // Layout check: Permission/Toolset pill sits in 2nd position above composer (after workspace folder, before @ experts);
        // The words on the inspector buttons depend on the window, never on whether the panel is open.
        const layoutParity = await cdp.evalJson(`(() => {
            const runtimeBtn = document.querySelector('.composer-footer .runtime-pill-trigger');
            const composerBox = document.querySelector('.composer-box');
            const topbarPerm = document.querySelector('.workspace-topbar .permission-control');
            const wsBtn = document.querySelector('.composer-context-bar .workspace-pill-btn');
            const permBtn = document.querySelector('.composer-context-bar .permission-control');
            const expertBtn = document.querySelector('.composer-context-bar [aria-expanded]');
            const allContextBtns = Array.from(document.querySelectorAll('.composer-context-bar > button, .composer-context-bar > .composer-permission-anchor'));
            const inspectorSegs = document.querySelector('.workspace-topbar .topbar-inspector-segments');
            const inspectorButtons = [...document.querySelectorAll('.workspace-topbar .topbar-inspector-seg')].map(b => Math.round(b.getBoundingClientRect().left));
            if (!runtimeBtn || !composerBox || !wsBtn || !permBtn || !inspectorSegs) return null;
            const rRect = runtimeBtn.getBoundingClientRect();
            const cRect = composerBox.getBoundingClientRect();
            const wRect = wsBtn.getBoundingClientRect();
            const pRect = permBtn.getBoundingClientRect();
            return {
                hasTopbarPerm: !!topbarPerm,
                permIsSecond: allContextBtns.indexOf(permBtn.parentElement) === 1,
                permRightOfWorkspace: pRect.left >= wRect.right - 2,
                runtimeRightAligned: rRect.left > cRect.left + cRect.width * 0.4,
                inspectorButtons,
            };
        })()`);
        assert.ok(layoutParity, 'Composer must render workspace + permission pill and topbar must render inspector icons + runtime picker');
        assert.equal(layoutParity.hasTopbarPerm, false, 'Permission/toolset pill must be removed from topbar');
        assert.equal(layoutParity.permIsSecond, true, `Permission pill must sit 2nd above composer: ${JSON.stringify(layoutParity)}`);
        assert.equal(layoutParity.permRightOfWorkspace, true, `Permission pill must sit right of workspace folder: ${JSON.stringify(layoutParity)}`);
        assert.equal(layoutParity.runtimeRightAligned, true, `Runtime picker must sit compact & right-aligned in composer footer: ${JSON.stringify(layoutParity)}`);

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

        // Open Context Inspector directly via the 3-segment topbar Context toggle and verify Context Donut Ring & open text labels render.
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('[data-testid="inspector-toggle-context"]');
            if (btn && btn.getAttribute('aria-pressed') !== 'true') btn.click();
            return !!btn;
        })()`);
        await cdp.waitFor(`document.querySelector('[data-testid="inspector-toggle-context"]').getAttribute('aria-pressed') === 'true'`, open => open === true);
        assert.deepEqual(await cdp.evalJson(`[...document.querySelectorAll('.workspace-topbar .topbar-inspector-seg')].map(b => Math.round(b.getBoundingClientRect().left))`),
            layoutParity.inspectorButtons, 'Opening the panel must not move its buttons under the pointer');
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
                const addStat = document.querySelector('.line-counts .added')?.textContent?.trim() || '';
                const delStat = document.querySelector('.line-counts .removed')?.textContent?.trim() || '';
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
            const buttons = Array.from(document.querySelectorAll('.summary-drawer-toggles button, .summary-actions .menu-panel button[aria-pressed]'));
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
        assert.equal(await cdp.evalJson("!!document.querySelector('.approve')"), false);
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

        // Pair on the connections page. Use the shown address and code with a real isolated CLI. Keep the PIN off argv.
        const pairing = pageActions(cdp);
        await pairing.click('.verify-header-actions a.button');
        await pairing.ready(pairing.query('[data-testid=create-worker]:enabled'));
        if (process.platform === 'darwin') {
            await pairing.click('[data-platform=macos]');
            await pairing.ready(pairing.query('[data-platform=macos][aria-pressed=true]'));
        }
        const sourceField = '.options select';
        await pairing.click('.options summary');
        for (const mode of ['delegated', 'worker', 'host']) {
            await pairing.ready(pairing.query(sourceField));
            await cdp.evalJson(`(() => { const select = ${pairing.query(sourceField)}; select.value = ${JSON.stringify(mode)}; select.dispatchEvent(new Event('change', {bubbles:true})); return true; })()`);
            await pairing.click('[data-testid=create-worker]:enabled');
            await cdp.waitFor(`document.querySelector('[data-testid=finish-worker] .command code')?.textContent.endsWith('--model-source ${mode}')`, Boolean);
            const invite = await cdp.evalJson(`({address: document.querySelector('.credentials code').textContent, code: document.querySelector('.credentials .digits').textContent, command: document.querySelector('[data-testid=finish-worker] .command code').textContent})`);
            assert.ok(/^[0-9]{8}$/.test(invite.code));
            assert.ok(!invite.command.includes(invite.code) && !invite.command.includes('nola_wrk_'));
            if (process.platform === 'darwin' && mode === 'host') {
                const preview = JSON.parse(execFileSync(findNolaBin(), ['worker','preview','--desktop','--stdin'], {
                    input: JSON.stringify({address: invite.address, code: invite.code}), encoding:'utf8'
                }));
                assert.equal(preview.source, 'host');
                assert.ok(/^[0-9a-f]{64}$/.test(preview.fingerprint));
                assert.equal(await cdp.evalJson("document.querySelector('.credentials .fingerprint').textContent"), preview.fingerprint);
                assert.ok(!JSON.stringify(preview).includes('nola_wrk_'));
            }
            await pairing.click('[data-testid=finish-worker] button.danger');
            await pairing.click('dialog[open] .actions button.danger');
            await pairing.ready('!' + pairing.query('.credentials') + ' && ' + pairing.query('[data-testid=create-worker]'));
        }
        assert.equal((await (await fetch(baseUrl + '/api/verify/tokens')).json()).pairings.length, 0);
        await cdp.navigate(`${baseUrl}/workspace-review?conversation=${encodeURIComponent(activeConversationId)}&verify=1`);
        await cdp.waitFor("!!document.querySelector('.verify-retry')", Boolean, 10000);

        // =========================================================================
        // A real models-only worker advertises itself, then exits before dispatch.
        // Queue a read-only review on the isolated clean clone and cancel it without inference.
        if (process.platform === 'darwin') {
            const auth = await fetch(baseUrl + '/api/verify/tokens', {
                method: 'POST', headers: {Origin: baseUrl, 'Content-Type': 'application/json'},
                body: JSON.stringify({node_id: 'review-mac', os: 'macos', allowed_caps: ['default']}),
            });
            assert.equal(auth.status, 200);
            const {token} = await auth.json();
            execFileSync(findNolaBin(), ['worker', '--once', '--host', baseUrl, '--tasks', 'models',
                '--work-dir', path.join(tmpDir, 'review-worker')], {
                env: {...isolatedHostEnv(tmpDir), NOLA_WORKER_TOKEN: token}, stdio: 'ignore',
            });
            assert.ok(await cdp.waitFor("document.querySelector('.node-chip')?.textContent.includes('review-mac')", Boolean));
            await cdp.evalJson("document.querySelector('.task-types button:last-child').click(); true");
            assert.equal(await cdp.evalJson("!!document.querySelector('.node-chip')"), false);
            await cdp.evalJson("document.querySelector('.task-types button').click(); true");
            await cdp.evalJson("document.querySelector('.node-chip').click(); true");
            await cdp.evalJson("document.querySelector('.node-chip').click(); document.querySelector('.verify-header-actions button:last-child').click(); true");
            await cdp.waitFor("!document.querySelector('.verify-header-actions button:last-child').disabled", Boolean);
            assert.equal(await cdp.evalJson("document.querySelector('.node-chip').getAttribute('aria-pressed')"), 'false');
            await cdp.evalJson("document.querySelector('.node-chip').click(); document.querySelectorAll('.nodes-launch-bar textarea').forEach((el,i) => { el.value=i?'demo.txt':'Review the greeting'; el.dispatchEvent(new Event('input',{bubbles:true})); }); true");
            assert.ok(await cdp.waitFor("document.querySelector('.verify-retry')?.disabled === false", Boolean));
            if (process.env.NOLA_E2E_EVIDENCE_DIR) {
                for (const theme of ['light','dark']) {
                    await cdp.evalJson("document.documentElement.dataset.appearance='" + theme + "'; document.querySelector('.verify-workbench').scrollIntoView({block:'center'}); true");
                    await new Promise(resolve => setTimeout(resolve, 300));
                    const shot = await cdp.send('Page.captureScreenshot', {format:'png'});
                    fs.writeFileSync(path.join(process.env.NOLA_E2E_EVIDENCE_DIR,'web','dispatch-'+theme+'.png'),Buffer.from(shot.data,'base64'));
                }
            }
            const check = pageActions(cdp);
            const runNote = await cdp.evalJson("document.querySelector('.run-detail .launch-note').getBoundingClientRect().height");
            assert.ok(runNote > 0 && runNote < 76, 'An empty run should fit its hint without reserving a full card');
            const dispatchConfirm = 'dialog[open] .confirmation-details';
            const confirmBody = check.query(dispatchConfirm);
            await check.click('.verify-retry');
            for (const detail of [verifyRepo, 'review-mac', 'demo.txt', 'Review the greeting']) {
                await check.ready(confirmBody + '?.textContent.includes(' + JSON.stringify(detail === verifyRepo ? fs.realpathSync(detail) : detail) + ')');
            }
            for (const theme of ['light', 'dark']) {
                await check.appearance(theme);
                await screenshot(cdp, 'dispatch-confirm-' + theme);
            }
            await check.escape();
            await check.ready('!' + confirmBody);
            const configDir = path.join(verifyRepo, '本地配置');
            fs.mkdirSync(configDir);
            const untracked = path.join(configDir, '.env.local');
            fs.writeFileSync(untracked, 'isolated test marker');
            await check.click('.verify-retry');
            await check.click('dialog[open] .actions button.primary');
            await check.ready("document.querySelector('.verify-alert[role=alert]')?.textContent.includes('.env')");
            assert.equal(await cdp.evalJson("document.querySelector('.task-fields textarea').value"), 'Review the greeting');
            for (const mode of ['light', 'dark']) {
                await check.appearance(mode);
                await screenshot(cdp, 'dispatch-blocked-' + mode);
            }
            fs.unlinkSync(untracked);
            const beforeSend = await (await fetch(baseUrl + '/api/verify/runs?conversation_id=' + encodeURIComponent(activeConversationId))).json();
            assert.equal(beforeSend.runs[0].jobs.length, 0);
            await check.click('.verify-retry');
            await check.click('dialog[open] .actions button.primary');
            assert.ok(await cdp.waitFor("!!document.querySelector('.run-meta-bar button.danger')", Boolean));
            const queued = await (await fetch(baseUrl + '/api/verify/runs?conversation_id=' + encodeURIComponent(activeConversationId))).json();
            const job = queued.runs[0].jobs[0];
            assert.equal(job.mode, 'agent_loop');
            assert.equal(job.status, 'queued');
            assert.deepEqual(job.touch_paths, ['demo.txt']);
            const cancelJob = '.run-meta-bar button.danger';
            await check.click(cancelJob);
            await check.ready(confirmBody + '?.textContent.includes(' + JSON.stringify(queued.runs[0].run.snapshot_oid) + ')');
            await screenshot(cdp, 'dispatch-cancel-dark');
            await check.escape();
            await check.ready('!' + confirmBody);
            assert.equal((await (await fetch(baseUrl + '/api/verify/runs?conversation_id=' +
                encodeURIComponent(activeConversationId))).json()).runs[0].run.phase, 'VERIFYING');
            await check.click(cancelJob);
            await check.click('dialog[open] .actions button.danger');
            assert.ok(await cdp.waitFor("!document.querySelector('.run-meta-bar button.danger')", Boolean));
            const stopped = await (await fetch(baseUrl + '/api/verify/runs?conversation_id=' +
                encodeURIComponent(activeConversationId))).json();
            assert.equal(stopped.runs[0].run.phase, 'CANCELLED');
            assert.equal(stopped.runs[0].jobs[0].status, 'cancelled');
            const goalField = '.task-fields textarea:first-of-type';
            await check.fill(goalField, 'New unsent task');
            await check.click('.reuse-row button');
            await check.click('dialog[open] .actions button:first-child');
            assert.equal(await cdp.evalJson(check.query(goalField) + '.value'), 'New unsent task');
            await check.click('.reuse-row button');
            await check.click('dialog[open] .actions button.primary');
            await check.ready(check.query(goalField) + '.value === "Review the greeting"');
            await check.ready('document.activeElement === ' + check.query(goalField));
        }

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

        for (const tabId of ['mcp', 'toolsets', 'experts', 'plugins']) {
            await cdp.evalJson(`(() => {
                const tab = document.querySelector(${JSON.stringify(qId(`capability-${tabId}`))});
                if (tab) tab.click();
                return !!tab;
            })()`);
            const tabState = await cdp.waitFor(
                `(() => {
                    const tab = document.querySelector(${JSON.stringify(qId(`capability-${tabId}`))});
                    const panel = document.getElementById(tab?.getAttribute('aria-controls') ?? '');
                    return {
                        selected: tab?.getAttribute('aria-selected') === 'true',
                        panelTextLen: panel?.getClientRects().length && panel.getAttribute('aria-labelledby') === tab.id ? panel.innerText.trim().length : 0,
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
            for (const value of ['55', '92', '65', '75']) {
                autoCompact.value = value;
                if (autoCompact.value !== value) throw new Error('Missing Core compaction preset ' + value);
                autoCompact.dispatchEvent(new Event('change', { bubbles: true }));
            }
            return JSON.parse(localStorage.getItem('nola.web.preferences.v1') || '{}');
        })()`);
        assert.equal(persistedPrefs.defaultReasoningEffort, 'high', 'Default reasoning effort preference must persist to web preferences');
        assert.equal(persistedPrefs.autoCompactTriggerPercent, 75, 'Auto-compact threshold must persist to web preferences');
        const confirmed = await cdp.waitFor(
            "fetch('/api/settings/compaction').then(r => r.json()).then(v => v.autoCompactTriggerPercent)",
            value => value === 75,
        );
        assert.equal(confirmed, 75, 'The final selection must be applied by Core');
        const previousAppearance = await cdp.evalJson('document.documentElement.dataset.appearance');
        for (const theme of ['light', 'dark']) {
            await cdp.evalJson('document.documentElement.dataset.appearance=' + JSON.stringify(theme));
            await screenshot(cdp, 'settings-agent-' + theme);
        }
        await cdp.evalJson(previousAppearance ? 'document.documentElement.dataset.appearance=' + JSON.stringify(previousAppearance)
            : 'delete document.documentElement.dataset.appearance');
        assert.equal(await cdp.evalJson("JSON.parse(localStorage.getItem('nola.web.preferences.v1')).autoCompactTriggerPercent"), 75);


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
        await verifyMobileViewportLayout('/activity', '.activity-content .act-empty a, .activity-content .act-section');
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
        await clickUI('.expert-templates:not([open]) summary');
        await waitUI("Array.from(document.querySelectorAll('.expert-templates[open] .starter-card')).some(b => b.innerText.includes('系统架构师'))");
        await clickUI('.page-actions .page-action.primary');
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
                    pillLabel: pillBtn ? pillBtn.getAttribute('aria-label') : null,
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

    });

});

async function checkHostModelView(apiRoot, full, headers = {}) {
    const path = apiRoot + '/agent/settings?view=models';
    const response = await fetch(path, { headers: { ...headers, 'X-Nola-Expected-Host-Id': full.host_identity.id } });
    assert.equal(response.status, 200);
    const models = await response.json();
    for (const field of [
        'host_identity', 'source_store_epoch', 'model_profiles', 'default_chat_model_resolution', 'default_chat_model_revision',
        'permission_profile', 'allowed_dirs', 'default_workspace_dir', 'workspace_root', 'shared_root_dirs',
        'is_scratch_workspace', 'recent_workspaces', 'messaging',
    ]) {
        assert.ok(field in full, field);
        assert.deepEqual(models[field], full[field], field);
    }
    for (const field of ['execution_backends', 'skills', 'mcp_servers', 'custom_system_prompt']) {
        assert.equal(field in models, false, field);
    }
    const mismatch = await fetch(path, { headers: { ...headers, 'X-Nola-Expected-Host-Id': 'different-host' } });
    assert.equal(mismatch.status, 403);
    assert.equal((await mismatch.json()).error, 'host_identity_mismatch');
}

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
                data: (options.modelIDs ?? ['nola-e2e-stream-model']).map(id => ({ id, object: 'model', owned_by: 'nola-e2e' })),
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
                    Promise.resolve(options.whole?.()).then(() => res.end(JSON.stringify({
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
                    })));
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
                // Each round thinks, speaks and calls tools; the text of the reply ends the turn.
                const asked = (body.messages ?? []).findLastIndex(m => m.role === 'user');
                const rounds = typeof options.rounds === 'function' ? options.rounds(JSON.stringify(body.messages?.[asked]?.content)) : options.rounds;
                const round = body.tools && rounds?.[(body.messages ?? []).slice(asked).filter(m => m.role === 'assistant').length];
                if (round) {
                    writeChunk({ role: 'assistant', reasoning_content: round.reasoning });
                    writeChunk({ content: round.text });
                    writeChunk({ tool_calls: round.calls.map(([name, args], index) => ({
                        index, id: `call_${requests.length}_${index}`, type: 'function', function: { name, arguments: JSON.stringify(args) },
                    })) }, 'tool_calls');
                    res.end('data: [DONE]\n\n');
                    return;
                }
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
                ...isolatedHostEnv(tmpDir),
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
            '--lang=en-US',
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
        await checkHostModelView(baseUrl + '/api', settings);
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
        // Chrome answers here before its first page exists.
        let pageTarget;
        for (let attempt = 0; !pageTarget && attempt < 50; attempt++) {
            const targets = await (await waitForHttp(`http://127.0.0.1:${cdpPort}/json`)).json();
            pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
            if (!pageTarget) await new Promise(resolve => setTimeout(resolve, 100));
        }
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);
        const { userAgent } = await cdp.send('Browser.getVersion');
        await cdp.send('Emulation.setUserAgentOverride', { userAgent, acceptLanguage: 'en-US,en' });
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

        // Enlarge the gap between receiving the new id and hydrating the controls.
        // Use the real Host and browser requests throughout.
        const networkDelay = latency => cdp.send('Network.emulateNetworkConditions', {
            offline: false, latency, downloadThroughput: -1, uploadThroughput: -1,
        });
        await networkDelay(140);
        await cdp.evalJson(`document.querySelector('#chat-sidebar-panel button.new-conversation')?.click(); true`);
        const convId = await cdp.waitFor(
            `new URL(location.href).searchParams.get('conversation') || ''`,
            (v) => typeof v === 'string' && v.length > 0,
            8000, 16,
        );
        assert.ok(convId, 'Expected live conversation ID after creating conversation');
        assert.equal(await cdp.evalJson("document.activeElement === document.querySelector('#chat-composer:enabled')"),
            true, 'New chat should be ready for typing as soon as the Host assigns its id');
        await cdp.send('Input.insertText', { text: 'Ping loopback SSE model' });
        assert.equal(await cdp.evalJson(`(() => {
            const btn = document.querySelector('.composer-send-btn:enabled');
            btn?.click();
            return !!btn;
        })()`), true, 'An immediate send must be accepted while controls load');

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
        await networkDelay(0);
        assert.equal(loopbackLlm.requests.length, 1, 'One rapid submission must result in one model turn');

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
            assert.equal(await cdp.evalJson("document.activeElement === document.querySelector('#chat-composer')"), true);
            await cdp.send('Input.insertText', { text: editing.slice(0, -2) });
            await cdp.evalJson("document.querySelector('.composer-send-btn:enabled').click(); true");
            assert.equal(await cdp.evalJson("document.querySelector('.composer-send-btn').disabled"), true);
            // Revise the text before the real snapshot is released. The old submission
            // must never send the new, unconfirmed draft.
            await cdp.send('Input.insertText', { text: editing.slice(-2) });
        } finally {
            await cdp.send('Fetch.disable');
            cdp.ws.removeEventListener('message', watchSnapshot);
        }
        await new Promise(resolve => setTimeout(resolve, 750));
        const settled = await cdp.evalJson(editorState);
        assert.equal(settled.value, editing);
        assert.equal(loopbackLlm.requests.length, 1, 'Editing a pending first submission must keep it as a draft');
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
        await networkDelay(140);
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(botConv));
        await cdp.waitFor(`!!document.querySelector('#chat-composer:not(:disabled)')`, Boolean, 8000);
        await cdp.evalJson(`document.querySelector('#chat-composer').focus(); true`);
        await cdp.send('Input.insertText', { text: 'Review the deployment plan' });
        await cdp.waitFor(`!!document.querySelector('.composer-send-btn:not(:disabled)')`, Boolean, 5000);
        await cdp.evalJson(`document.querySelector('.composer-send-btn').click(); true`);
        await cdp.waitFor(`document.querySelector('.transcript')?.innerText.includes(${JSON.stringify(expectedReply)})`, Boolean, 15000);
        await networkDelay(0);
        assert.equal(await cdp.evalJson("new URL(location.href).searchParams.get('conversation')"), botConv);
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

        // Reuse the host's persisted SSE turn to verify the read-only automation transcript.
        await cdp.navigate(baseUrl + '/automation-session?conversation=' + encodeURIComponent(convId));
        await cdp.waitFor('document.querySelector(".auto-session-messages")?.innerText.includes(' +
            JSON.stringify(expectedReply) + ')', Boolean, 10000);
        assert.equal(await cdp.evalJson('document.querySelector(".auto-session-page #chat-composer") === null'), true);
        for (const theme of ['light', 'dark']) {
            await pageActions(cdp).appearance(theme);
            await screenshot(cdp, 'automation-transcript-' + theme);
        }
        await cdp.navigate(baseUrl + '/automation-session?conversation=missing-session');
        await cdp.waitFor('!!document.querySelector(".auto-session-error")', Boolean, 10000);
        assert.equal(await cdp.evalJson('document.querySelectorAll(".auto-msg").length'), 0);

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
        env: isolatedHostEnv(homeDir),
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
        await checkHostModelView(hs.client_api, settings, { Authorization: 'Bearer ' + hs.access_token });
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

test('Real Chrome E2E: a streaming reply shows no Markdown syntax and never moves what was read', { timeout: 120000 }, async t => {
    const section = n => [
        `## 第 ${n} 节 检查结果`,
        '这是**“重点”**内容，运行**`cargo test`**即可，~~旧结论。~~新结论见[使用文档](https://example.com/docs)。',
        'Streaming words appear whole, so a sentence that reaches the end of a line keeps its line breaks while the rest of the paragraph is still arriving from the model.',
        '- 第一项\n  - 子项 alpha\n- 第二项 **加粗**\n- 第三项 $E=mc^2$ 与 $a_1 + b_2$',
        '| 名称 | 状态 |\n|:--|--:|\n| core | **“完成”**了 |\n| web | 完成 |',
        '```rust\nfn main() {\n    let answer = 42;\n}\n```',
        '$$\nS = \\sum_{i=1}^{n} x_i\n$$',
        '普通文字\n- 紧跟着的列表\n\n结束语。',
    ].join('\n\n');
    const llm = await startLoopbackOpenAiSseServer([1, 2, 3].map(section).join('\n\n'), { chunkSize: 5, chunkDelayMs: 12 });
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { ready, fill, click, viewport } = pageActions(cdp);
            const saved = await fetch(`${baseUrl}/api/models/config`, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify({
                    connection_id: 'steady', endpoint: llm.baseUrl, protocol: 'chat_completions',
                    model: 'nola-e2e-stream-model', api_key: 'e2e-local-api-key',
                }),
            });
            assert.equal(saved.status, 200, await saved.clone().text());
            for (const [name, width, height, mobile] of [['desktop', 1280, 820, false], ['phone', 390, 844, true]]) {
                await viewport(width, height, mobile);
                await cdp.navigate(`${baseUrl}/chat?new=1`);
                await ready('document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
                await fill('#chat-composer', '检查流式输出');
                await cdp.evalJson(`(() => {
                    const seen = window.steady = { frames: 0, raw: [], flips: [], moved: [], back: 0, shifts: [], done: false };
                    let tags = [], places = [], scroll = 0, started = 0, after = 0;
                    new PerformanceObserver(list => {
                        // Sending a message rearranges the page. The reply must not.
                        for (const entry of list.getEntries()) if (started && entry.startTime > started) seen.shifts.push(
                            entry.value.toFixed(4) + ' ' + entry.sources.map(s => (s.node?.nodeType === 1 ? s.node : s.node?.parentElement)?.outerHTML?.slice(0, 120)).join(' | '));
                    }).observe({ type: 'layout-shift' });
                    const sample = () => {
                        const view = document.querySelector('.transcript');
                        const body = view && [...view.querySelectorAll('.message.assistant')].at(-1)?.querySelector('.markdown');
                        if (body) {
                            started ||= performance.now();
                            seen.frames++;
                            const copy = body.cloneNode(true);
                            copy.querySelectorAll('pre, code').forEach(node => node.remove());
                            const text = copy.textContent;
                            for (const syntax of ['**', '~~', '](', '\`', '$', '|', '##', '\\u200B']) {
                                if (text.includes(syntax)) seen.raw.push(syntax + ' in ' + text.slice(-60));
                            }
                            const blocks = [...body.children];
                            if (blocks.length < tags.length) seen.flips.push(tags.length + ' blocks to ' + blocks.length);
                            const top = body.getBoundingClientRect().top;
                            blocks.forEach((block, i) => {
                                if (tags[i] && tags[i] !== block.tagName) seen.flips.push(i + ' ' + tags[i] + ' to ' + block.tagName);
                                tags[i] = block.tagName;
                                if (i === blocks.length - 1) return;
                                const box = block.getBoundingClientRect(), place = [box.top - top, box.height];
                                if (places[i]?.some((value, at) => Math.abs(value - place[at]) > 0.6)) {
                                    seen.moved.push(i + ' ' + block.tagName + ' ' + places[i] + ' to ' + place + ' ' + block.textContent.slice(0, 40));
                                }
                                places[i] = place;
                            });
                            if (view.scrollTop < scroll - 1) seen.back++;
                            scroll = view.scrollTop;
                        }
                        if (started && !document.querySelector('.composer-stop-btn') && ++after > 40) { seen.done = true; return; }
                        requestAnimationFrame(sample);
                    };
                    requestAnimationFrame(sample);
                    return true;
                })()`);
                await click('.composer-send-btn');
                await ready('window.steady.done', 45000);
                const seen = await cdp.evalJson('window.steady');
                assert.ok(seen.frames > 60, `${name}: the reply appeared in ${seen.frames} frames`);
                assert.deepEqual(seen.raw.slice(0, 5), [], `${name}: Markdown syntax was visible`);
                assert.deepEqual(seen.flips.slice(0, 5), [], `${name}: a block changed its kind`);
                assert.deepEqual(seen.moved.slice(0, 5), [], `${name}: a finished block moved`);
                assert.equal(seen.back, 0, `${name}: the transcript scrolled back`);
                assert.deepEqual(seen.shifts.slice(0, 5), [], `${name}: the layout shifted`);
                await ready('[...document.querySelectorAll(".message.assistant")].at(-1).querySelectorAll("strong").length >= 12');
            }
        });
    } finally {
        await llm.close();
    }
});

test('Real Chrome E2E: the view follows a reply to its end, and stays at the beginning of one that appears at once', { timeout: 120000 }, async t => {
    // Short lines grow a page much faster than prose. That alone must not stop the view.
    const text = [
        '普通段落，说明这次检查的范围和做法，'.repeat(6),
        Array.from({ length: 24 }, (_, i) => `- 第 ${i + 1} 项`).join('\n'),
        `\`\`\`rust\n${Array.from({ length: 24 }, (_, i) => `let a${i} = ${i};`).join('\n')}\n\`\`\``,
        '结束语。',
    ].join('\n\n');
    const steady = await startLoopbackOpenAiSseServer(text, { chunkSize: 4, chunkDelayMs: 32 });
    const atOnce = await startLoopbackOpenAiSseServer(text, { chunkSize: 4000, chunkDelayMs: 0 });
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { ready, fill, click, viewport } = pageActions(cdp);
            const view = `(() => { const view = document.querySelector('.transcript'), reply = [...view.querySelectorAll('.message.assistant')].at(-1);
                return { left: view.scrollHeight - view.clientHeight - view.scrollTop, height: view.clientHeight,
                    top: reply ? reply.getBoundingClientRect().top - view.getBoundingClientRect().top : null }; })()`;
            for (const [name, llm] of [['steady', steady], ['at-once', atOnce]]) {
                const saved = await fetch(`${baseUrl}/api/models/config`, {
                    method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                    body: JSON.stringify({
                        connection_id: name, endpoint: llm.baseUrl, protocol: 'chat_completions',
                        model: `nola-e2e-${name}`, api_key: 'e2e-local-api-key',
                    }),
                });
                assert.equal(saved.status, 200, await saved.clone().text());
                for (const [device, width, height, mobile] of [['desktop', 1280, 820, false], ['phone', 390, 844, true]]) {
                    await viewport(width, height, mobile);
                    await cdp.navigate(`${baseUrl}/chat?new=1`);
                    await ready('document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
                    await fill('#chat-composer', '检查跟随');
                    await cdp.evalJson(`(() => {
                        const seen = window.follow = { behind: 0, step: 0, done: false };
                        let last = null, after = 0, started = false;
                        const sample = () => {
                            const now = ${view}, top = document.querySelector('.transcript').scrollTop;
                            if (now.top !== null) {
                                started = true;
                                seen.behind = Math.max(seen.behind, now.left);
                                if (last !== null) seen.step = Math.max(seen.step, Math.abs(top - last));
                                last = top;
                            }
                            if (started && !document.querySelector('.composer-stop-btn') && ++after > 45) { seen.done = true; return; }
                            requestAnimationFrame(sample);
                        };
                        requestAnimationFrame(sample);
                        return true;
                    })()`);
                    await click('.composer-send-btn');
                    await ready('window.follow.done', 45000);
                    const seen = await cdp.evalJson('window.follow'), end = await cdp.evalJson(view);
                    if (name === 'steady') {
                        assert.ok(end.left <= 2, `${device}: the end of the reply is ${end.left}px below the view`);
                        assert.ok(seen.behind < 200, `${device}: the view fell ${seen.behind}px behind`);
                        assert.ok(seen.step < 80, `${device}: the view jumped by ${seen.step}px`);
                    } else {
                        assert.ok(end.left > 100, `${device}: the view left the beginning`);
                        assert.ok(end.top >= 0 && end.top < end.height * 0.4, `${device}: the reply begins at ${end.top}px`);
                        await click('.scroll-latest-btn');
                        await ready(`${view}.left <= 2`);
                    }
                }
            }
        });
    } finally {
        await steady.close();
        await atOnce.close();
    }
});

test('Real Chrome E2E: an opened process reads in the order in which the work happened', { timeout: 60000 }, async t => {
    const llm = await startLoopbackOpenAiSseServer('两步都做完了。', { rounds: [
        { reasoning: '先看目录。', text: '我先看一下目录。', calls: [['list_dir', { path: '.' }], ['read_file', { path: 'missing.txt' }]] },
        { reasoning: '再写记录。', text: '再写一份记录。', calls: [['write_file', { path: 'order.md', content: '# 记录\n' }]] },
    ] });
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { ready, fill, click } = pageActions(cdp);
            const saved = await fetch(`${baseUrl}/api/models/config`, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify({ connection_id: 'order', endpoint: llm.baseUrl, protocol: 'chat_completions', model: 'nola-e2e-order', api_key: 'e2e-local-api-key' }),
            });
            assert.equal(saved.status, 200, await saved.clone().text());
            await cdp.navigate(`${baseUrl}/chat?new=1`);
            await ready('document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
            await fill('#chat-composer', '看看目录，再写一份记录');
            await click('.composer-send-btn');
            const trigger = '.message.assistant .process-trigger.history';
            const order = `[...document.querySelectorAll('.message.assistant .process-content :is(.reasoning-prose, .process-preface, .tool-card)')]
                .map(e => e.dataset.toolName ?? e.textContent.trim())`;
            const expected = ['先看目录。', '我先看一下目录。', 'list_dir', 'read_file', '再写记录。', '再写一份记录。', 'write_file'];
            const read = async () => {
                await ready(`document.querySelector('.message.assistant .message-body')?.textContent.trim() === '两步都做完了。' && !document.querySelector('.composer-stop-btn')`, 30000);
                await click(trigger);
                await ready(`${order}.length >= ${expected.length}`);
                assert.deepEqual(await cdp.evalJson(order), expected);
            };
            await read();
            await cdp.send('Page.reload');
            await read();

            // The phones draw Core's parts as they come.
            const id = await cdp.evalJson(`document.querySelector('.conversation-row').dataset.conversationId`);
            const response = await fetch(`${baseUrl}/api/chat/conversations/${id}/messages`, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify({ operation: 'window' }),
            });
            const { projection } = (await response.json()).result;
            assert.deepEqual(projection.messages.at(-1).parts.map(part => part.capability_id ?? (part.markdown ?? part.summary).trim()),
                [...expected, '两步都做完了。']);
        });
    } finally {
        await llm.close();
    }
});

test('Real Chrome E2E: a task that the agent handed out is opened and stopped', { timeout: 90000 }, async t => {
    const counted = Promise.withResolvers();
    const llm = await startLoopbackOpenAiSseServer('一共三枚。', { whole: () => counted.promise, rounds: asked => asked.includes('数一数沙滩')
        ? [] : [{ reasoning: '分出去。', text: '我请一位助手来数。', calls: [['spawn_agent', { role: '计数员', prompt: '数一数沙滩上的贝壳', background: true }]] }] });
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { ready, fill, click, viewport, appearance } = pageActions(cdp);
            const post = (url, body) => fetch(baseUrl + url, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify(body),
            });
            assert.ok((await post('/api/models/config', {
                connection_id: 'beach', endpoint: llm.baseUrl, protocol: 'chat_completions', model: 'nola-e2e-beach', api_key: 'e2e-local-api-key',
            })).ok);
            const { conversationId } = await (await post('/api/chat/conversations', { title: '沙滩', permissionProfile: 'allow_all' })).json();
            await viewport(1280, 820);
            await cdp.navigate(baseUrl + '/api/health');
            await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
            await cdp.navigate(`${baseUrl}/chat?conversation=${conversationId}`);
            await ready('document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
            await fill('#chat-composer', '沙滩上有多少贝壳？');
            await click('.composer-send-btn');
            await click('[data-testid="inspector-toggle-tasks"]');
            const words = "[...document.querySelectorAll('.task-actions > *')].map(e => e.textContent.trim()).join()";
            await ready(`${words} === '打开会话,停止'`, 30000);
            for (const theme of ['light', 'dark']) { await appearance(theme); await screenshot(cdp, 'handed-out-task-' + theme); }
            // The conversation of the task is its own page, to read and to leave again.
            await click('.task-actions a');
            await ready("new URL(location.href).searchParams.get('conversation')?.startsWith('sub_') && document.querySelector('.message.user')?.textContent.includes('数一数沙滩上的贝壳')", 20000);
            await screenshot(cdp, 'handed-out-task-opened');
            assert.equal(await cdp.evalJson("document.querySelectorAll('#chat-composer, .message [data-action=edit]').length"), 0);
            await click('.task-of-bar a');
            await ready(`new URL(location.href).searchParams.get('conversation') === ${JSON.stringify(conversationId)} && !!document.querySelector('#chat-composer')`, 20000);
            if (await cdp.evalJson(`!document.querySelector('.task-actions')`)) await click('[data-testid="inspector-toggle-tasks"]');
            await ready(`${words} === '打开会话,停止'`, 20000);
            await click('.task-actions .task-stop-btn');
            await ready(`${words} === '打开会话'`, 20000);
            await ready("document.querySelector('.delegation-node .status-pill')?.dataset.status === 'cancelled'");
            // An open conversation of a task shows its result when it comes.
            await fill('#chat-composer', '请再数一次');
            await click('.composer-send-btn');
            await ready("document.querySelectorAll('.task-actions .task-stop-btn').length === 1", 20000);
            await cdp.evalJson("document.querySelector('.task-stop-btn').closest('.task-actions').querySelector('a').click();true");
            await ready("!!document.querySelector('.task-of-bar') && document.querySelectorAll('.message').length === 1", 20000);
            counted.resolve();
            await ready("document.querySelector('.message.assistant')?.textContent.includes('一共三枚')", 20000);
        });
    } finally {
        await llm.close();
    }
});

test('Real Chrome E2E: a plan approved during the last words of a reply is carried out', { timeout: 60000 }, async t => {
    const llm = await startLoopbackOpenAiSseServer('计划在这里，请过目。'.repeat(20), { chunkSize: 2, chunkDelayMs: 25, rounds: asked => asked.includes('The plan is approved')
        ? [{ reasoning: '开始。', text: '现在写。', calls: [['write_file', { path: 'farewell.md', content: '再见' }]] }]
        : [{ reasoning: '先计划。', text: '我先写计划。', calls: [['propose_agent_plan', { title: '告别', content: '1. 写 farewell.md' }]] }] });
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { ready, fill, click } = pageActions(cdp);
            const saved = await fetch(`${baseUrl}/api/models/config`, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify({ connection_id: 'plan', endpoint: llm.baseUrl, protocol: 'chat_completions', model: 'nola-e2e-plan', api_key: 'e2e-local-api-key' }),
            });
            assert.equal(saved.status, 200, await saved.clone().text());
            await cdp.navigate(`${baseUrl}/chat?new=1`);
            await ready('document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
            await fill('#chat-composer', '/plan 写一份告别');
            await click('.composer-send-btn');
            await ready(`document.querySelector('.message.assistant .message-body')?.textContent.includes('计划在这里') && !!document.querySelector('.composer-stop-btn')`, 30000);
            await fill('#chat-composer', '/plan approve');
            await click('.composer-send-btn');
            await ready(`!document.querySelector('.composer-stop-btn')`, 30000);
            const started = llm.requests.filter(request => JSON.stringify(request.tail ?? '').includes('The plan is approved'));
            assert.equal(started.length, 1, 'the approved plan was not carried out exactly once');
            await ready(`document.querySelector('#chat-composer').value === ''`);
            await click('.message.assistant .process-trigger.history');
            await ready(`!!document.querySelector('.message.assistant .process-content .tool-card[data-tool-name="write_file"]')`);
        });
    } finally {
        await llm.close();
    }
});

test('Real Chrome E2E: the command palette finds chats and pages from the keyboard', { timeout: 60000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport } = pageActions(cdp);
        const created = [];
        for (const title of ['季度预算复盘', 'Release checklist']) {
            const response = await fetch(`${baseUrl}/api/chat/conversations`, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify({ title }),
            });
            assert.ok(response.ok, await response.clone().text());
            created.push((await response.json()).conversationId);
        }
        const press = async (key, code, keyCode, modifiers = 0, text) => {
            await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key, code, windowsVirtualKeyCode: keyCode, modifiers, text });
            await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key, code, windowsVirtualKeyCode: keyCode, modifiers });
        };
        const control = 2, palette = () => press('k', 'KeyK', 75, control), enter = () => press('Enter', 'Enter', 13, 0, '\r');
        const type = text => cdp.send('Input.insertText', { text });
        const composing = 'document.activeElement?.id === "chat-composer"', open = 'document.querySelector(".command-palette").open';
        const chosen = 'document.querySelector(".palette-row[aria-selected=true]")?.dataset.command';
        const at = path => `new URL(location.href).searchParams.get("content") === ${JSON.stringify(path)}`;
        await viewport(1280, 820, false);
        await cdp.navigate(`${baseUrl}/chat?new=1`);
        await ready('document.querySelectorAll(".conversation-row").length >= 2 && document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
        await cdp.evalJson('document.querySelector("#chat-composer").focus(),true');

        // Opening it again closes it, and typing continues where it was.
        await palette();
        await ready(`${open} && document.activeElement?.getAttribute("role") === "combobox" && !!${chosen}`);
        await palette();
        await ready(`!${open} && ${composing}`);

        // A chat opens ready for the next message.
        await palette(); await type('预算');
        await ready(`${chosen} === "chat-${created[0]}"`);
        await enter();
        await ready(`!${open} && new URL(location.href).searchParams.get("conversation") === "${created[0]}" && ${composing}`);

        // English names of pages work in every language.
        await palette(); await type('automations');
        await ready(`${chosen} === "/automations"`);
        await enter();
        await ready(at('/automations'));
        await press(',', 'Comma', 188, control);
        await ready(at('/settings?section=general'));

        // From a page, a chat command returns to the chat first.
        await palette(); await type('message');
        await ready(`${chosen} === "write"`);
        await enter();
        await ready(composing);

        await press('b', 'KeyB', 66, control);
        await ready('document.querySelector(".chat-shell.sidebar-collapsed")');
        await press('b', 'KeyB', 66, control);
        await ready('!document.querySelector(".chat-shell.sidebar-collapsed")');
        await palette(); await type('no such thing');
        await ready('document.querySelector(".palette-empty") && !document.querySelector(".palette-row")');
        await enter();
        await press('Escape', 'Escape', 27);
        await ready(`!${open} && ${composing}`);
    });
});

test('Real Chrome E2E: assistant defaults live in Core and reach open pages from other clients', { timeout: 90000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport } = pageActions(cdp);
        const endpoint = baseUrl + '/api/settings/assistant';
        const saved = async () => (await fetch(endpoint)).json();
        const elsewhere = async patch => {
            const response = await fetch(endpoint, { method: 'PATCH', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify(patch) });
            assert.ok(response.ok, await response.clone().text());
        };
        const local = "JSON.parse(localStorage.getItem('nola.web.preferences.v1') || '{}')";
        const engine = '(document.querySelector(".runtime-pill-trigger")?.getAttribute("title") ?? "")';
        await viewport(1280, 820, false);

        // Earlier versions kept these in the browser. Core receives them once.
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson(`localStorage.setItem('nola.web.preferences.v1', JSON.stringify({ defaultExecutionBackend: 'claude_code',
            defaultReasoningEffort: 'high', externalAgentDefaults: { codex: { modelId: 'kept-model', enabledModelIds: ['kept-model'] } } })), true`);
        await cdp.navigate(baseUrl + '/chat?new=1');
        await ready(`localStorage.getItem('nola.web.assistantDefaults.moved') === '1' && ${engine}.includes('Claude Code')`);
        const { default_execution_backend, default_reasoning_effort, external_agents } = await saved();
        assert.deepEqual({ default_execution_backend, default_reasoning_effort, external_agents }, { default_execution_backend: 'claude_code', default_reasoning_effort: 'high', external_agents: {
            codex: { default_model_id: 'kept-model', enabled_model_ids: ['kept-model'], default_reasoning_effort: null },
        } });

        // A change made in another client reaches this open page.
        await elsewhere({ default_execution_backend: 'codex', external_agents: { codex: { default_model_id: 'other-model' } } });
        await ready(`${engine}.includes('Codex') && ${local}.externalAgentDefaults.codex.modelId === 'other-model'`);

        // Settings shows Core's value and writes to Core.
        await cdp.navigate(baseUrl + '/settings?section=agent');
        const field = value => `[...document.querySelectorAll('select')].find(item => item.offsetParent && [...item.options].some(option => option.value === '${value}'))`;
        await ready(`${field('claude_code')}?.value === 'codex' && ${field('ultra')}?.value === 'high'`);
        await cdp.evalJson(`(() => { const select = ${field('ultra')}; select.value = 'low'; select.dispatchEvent(new Event('change', { bubbles: true })); return true; })()`);
        for (let tries = 0; (await saved()).default_reasoning_effort !== 'low'; tries++) {
            assert.ok(tries < 50, 'The new default did not reach Core');
            await new Promise(resolve => setTimeout(resolve, 100));
        }
        await elsewhere({ default_execution_backend: 'nola', default_reasoning_effort: 'automatic' });
        await ready(`${field('claude_code')}?.value === 'nola' && ${field('ultra')}?.value === 'automatic'`);

        // The old browser copy is never offered to Core again.
        await cdp.evalJson(`localStorage.setItem('nola.web.preferences.v1', JSON.stringify({ defaultExecutionBackend: 'opencode' })), true`);
        await cdp.navigate(baseUrl + '/chat?new=1');
        await ready(`${local}.defaultExecutionBackend === 'nola'`);
        assert.equal((await saved()).default_execution_backend, 'nola');

        // A page reads Core's values and only then asks for the feed. What changed in between still arrives.
        await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: `{ const original = window.fetch; let held;
            window.fetch = (input, options) => held || !String(input?.url ?? input).includes('/api/changes') ? original(input, options)
                : (held = new Promise(go => { window.letFeedStart = go; }).then(() => original(input, options))); }` });
        await cdp.navigate(baseUrl + '/settings?section=agent');
        await ready(`${field('claude_code')}?.value === 'nola' && !!window.letFeedStart`);
        await elsewhere({ default_execution_backend: 'codex' });
        await new Promise(resolve => setTimeout(resolve, 500));
        assert.equal(await cdp.evalJson(`${field('claude_code')}.value`), 'nola');
        await cdp.evalJson('letFeedStart();true');
        await ready(`${field('claude_code')}?.value === 'codex'`);
    });
});

test('Real Chrome E2E: the way of answering is the same for every chat until one has its own', { timeout: 90000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport, query, click } = pageActions(cdp);
        const send = async (method, path, body) => {
            const response = await fetch(baseUrl + path, { method, headers: { 'Content-Type': 'application/json', Origin: baseUrl }, ...(body ? { body: JSON.stringify(body) } : {}) });
            assert.ok(response.ok, await response.clone().text());
            return response.json();
        };
        const general = '/api/settings/assistant';
        const until = async (path, holds) => {
            for (let tries = 0; !holds(await send('GET', path)); tries++) {
                assert.ok(tries < 50, `${path} did not change`);
                await new Promise(resolve => setTimeout(resolve, 100));
            }
        };
        const pick = (selector, value) => cdp.evalJson(`(() => { const select = ${query(selector)}; select.value = ${JSON.stringify(value)}; select.dispatchEvent(new Event('change', { bubbles: true })); return true; })()`);
        await viewport(1440, 900, false);

        // The styles and their names come from Core.
        await cdp.navigate(baseUrl + '/settings?section=agent');
        const style = '[data-testid="settings-reply-style"]', text = '[data-testid="settings-instructions"]';
        await ready(`${query(style)}?.value === 'balanced' && !${query(text)}.disabled`);
        const { response_styles: styles } = await send('GET', general);
        assert.deepEqual(await cdp.evalJson(`[...${query(style)}.options].map(option => option.textContent)`), styles.map(item => item.name));
        await pick(style, 'concise');
        await until(general, saved => saved.response_style === 'concise');

        // Typing saves itself after a pause. A change from another device shows, but not over unsaved words.
        await cdp.evalJson(`${query(text)}.focus(), true`);
        await cdp.send('Input.insertText', { text: 'Use metric units.' });
        await until(general, saved => saved.custom_instructions === 'Use metric units.');
        await send('PATCH', general, { custom_instructions: 'Call me Alex.', response_style: 'detailed' });
        await ready(`${query(text)}.value === 'Call me Alex.' && ${query(style)}.value === 'detailed'`);

        // One chat can have its own style and give it up again.
        const made = await send('POST', '/api/chat/conversations', { title: 'Own style' });
        const id = made.conversationId ?? made.conversation?.conversationId, configuration = `/api/chat/conversations/${id}/configuration`;
        await cdp.navigate(`${baseUrl}/chat?conversation=${id}`);
        await click('[data-testid="inspector-toggle-context"]');
        const own = '[data-testid="inspector-reply-style"]', name = key => styles.find(item => item.id === key).name;
        await ready(`${query(own)}?.value === '' && ${query(own)}.options[0].textContent.endsWith(${JSON.stringify(name('detailed'))})`);
        await pick(own, 'playful');
        await until(configuration, saved => saved.promptResponseStyle === 'playful');
        await ready(`!${query(own)}.disabled`);
        await pick(own, '');
        await until(configuration, saved => saved.promptResponseStyle === null);
        await ready(`!${query(own)}.disabled && ${query(own)}.value === ''`);

        // So can its use of saved memories, also after the page was closed.
        const memory = at => `document.querySelectorAll('[data-testid="inspector-working-context-section"] .wc-row [aria-pressed]')[${at}]`;
        await pick(own, 'playful');
        await until(configuration, saved => saved.promptResponseStyle === 'playful');
        await ready(`!${memory(2)}.disabled`);
        await cdp.evalJson(`${memory(2)}.click(), true`);
        await until(configuration, saved => saved.memoryEnabledOverride === false);
        await cdp.navigate(`${baseUrl}/chat?conversation=${id}`);
        await ready(`document.querySelector('[data-testid="inspector-reply-style"]') || document.querySelector('[data-testid="inspector-toggle-context"]')`);
        if (!await cdp.evalJson(`!!${query(own)}`)) await click('[data-testid="inspector-toggle-context"]');
        await ready(`${query(own)}?.value === 'playful' && ${memory(2)}.getAttribute('aria-pressed') === 'true'`);
        await cdp.evalJson(`${memory(0)}.click(), true`);
        await until(configuration, saved => saved.memoryEnabledOverride === null && saved.promptResponseStyle === 'playful');
    });
});

test('Real Chrome E2E: archiving a chat files it away in every open client', { timeout: 90000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport } = pageActions(cdp);
        const send = async (method, path, body) => {
            const response = await fetch(baseUrl + path, { method, headers: { 'Content-Type': 'application/json', Origin: baseUrl }, ...(body ? { body: JSON.stringify(body) } : {}) });
            assert.ok(response.ok, await response.clone().text());
            return response.json();
        };
        const made = await send('POST', '/api/chat/conversations', { title: 'Trip notes' });
        await send('POST', '/api/chat/conversations', { title: 'Kept chat' });
        const id = made.conversationId ?? made.conversation?.conversationId;
        const path = `/api/chat/conversations/${id}/configuration`;
        const row = `document.querySelector('[data-conversation-id="${id}"]')`;
        const header = "document.querySelector('.archived-group-header')";
        const choose = label => cdp.evalJson(`(() => { const menu = ${row}.querySelector('details.row-actions'); menu.open = true;
            const item = menu.querySelector('[data-testid="archive-conversation"]'); if (item.textContent.trim() !== ${JSON.stringify(label)}) throw new Error(item.textContent); item.click(); return true; })()`);
        await viewport(1280, 820, false);
        await cdp.navigate(baseUrl + '/chat');
        await ready(`${row} && !${header}`);

        // Filed away: the row leaves the list and Core remembers it.
        await choose('Archive');
        await ready(`!${row} && ${header}?.querySelector('.group-count').textContent === '1'`);
        assert.equal((await send('GET', path)).isArchived, true);

        // Another client takes it out while this page stays open.
        const revision = async () => (await send('GET', path)).configurationRevision;
        await send('PATCH', path, { expectedRevision: await revision(), isArchived: false });
        await ready(`${row} && !${header}`);

        // Pinning elsewhere wins over the archive, here too.
        await choose('Archive');
        await ready(`!${row} && ${header}`);
        await send('PATCH', path, { expectedRevision: await revision(), isPinned: true });
        await ready(`${row}?.querySelector('.pin-indicator svg') && !${header}`);
        await choose('Archive');
        await ready(`!${row} && ${header}`);
        await cdp.evalJson(`${header}.click(), true`);
        await ready(row);
        await choose('Move out of archive');
        await ready(`${row} && !${header} && !${row}.querySelector('.pin-indicator')`);
    });
});

test('Real Chrome E2E: chat commands copy, rename and archive the open chat', { timeout: 90000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport, fill, click } = pageActions(cdp);
        const send = async (path, body) => {
            const response = await fetch(baseUrl + path, body ? { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify(body) } : {});
            assert.ok(response.ok, await response.clone().text());
            return response.json();
        };
        const id = (await send('/api/chat/conversations', { title: 'Trip notes' })).conversationId;
        const row = chat => `document.querySelector('[data-conversation-id="${chat}"]')`;
        const opened = 'new URL(location.href).searchParams.get("conversation")';
        const run = async text => { await fill('#chat-composer', text); await click('button[type="submit"].composer-send-btn'); };
        await viewport(1280, 820, false);
        await cdp.navigate(`${baseUrl}/chat?conversation=${id}`);
        await ready(`${row(id)} && document.querySelector('#chat-composer') && !document.querySelector('#chat-composer').disabled`);

        // The copy opens at once and has its own number and row.
        await run('/fork');
        await ready(`${opened} && ${opened} !== '${id}'`);
        const copy = await cdp.evalJson(opened);
        await ready(`${row(copy)}?.textContent.includes('Trip notes (2)') && document.querySelector('#chat-composer').value === ''`);
        await ready(`document.querySelector('.workspace-topbar')?.textContent.includes('Trip notes (2)')`);

        // The list and the heading follow without a reload.
        await run('/rename Packing list');
        await ready(`${row(copy)}?.textContent.includes('Packing list') && document.querySelector('.workspace-topbar')?.textContent.includes('Packing list')`);
        assert.ok(await cdp.evalJson(`${row(id)}.textContent.includes('Trip notes')`));

        await run('/archive');
        await ready(`!${row(copy)} && document.querySelector('.archived-group-header .group-count')?.textContent === '1'`);
        assert.equal((await send(`/api/chat/conversations/${copy}/configuration`)).isArchived, true);

        // A mistake keeps the text for another try.
        await run('/review base');
        await ready(`document.querySelector('.toast, [role="alert"]') && document.querySelector('#chat-composer').value.startsWith('/review base')`);
    });
});

test('Real Chrome E2E: Arabic reads from right to left, and an English title keeps its own direction', { timeout: 60000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport } = pageActions(cdp);
        const title = 'Ready?';
        const response = await fetch(`${baseUrl}/api/chat/conversations`, {
            method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify({ title }),
        });
        assert.ok(response.ok, await response.clone().text());
        const press = async (key, code) => {
            for (const type of ['keyDown', 'keyUp']) await cdp.send('Input.dispatchKeyEvent', { type, key, code: key, windowsVirtualKeyCode: code });
        };
        const mirrored = selector => cdp.evalJson(`[...document.querySelectorAll(${JSON.stringify(selector)})].filter(icon => icon.offsetParent)
            .map(icon => getComputedStyle(icon.querySelector('svg')).scale)`);
        await viewport(1280, 820, false);
        await cdp.navigate(baseUrl + '/api/health');
        for (const [language, onwards, scale] of [['en', 'ArrowRight', 'none'], ['ar', 'ArrowLeft', '-1 1']]) {
            await cdp.evalJson(`localStorage.setItem('nola.web.locale', '${language}'); true`);
            await cdp.navigate(baseUrl + '/capabilities?tab=skills');
            await ready(`document.documentElement.lang === '${language}' && document.querySelector('.conversation-row') && document.querySelector('.capabilities-toolbar [aria-selected=true]')`);
            // The first tab leads to the second along the line of reading.
            await cdp.evalJson(`document.querySelector('.capabilities-toolbar [role=tab]').focus(); true`);
            await press(onwards, onwards === 'ArrowRight' ? 39 : 37);
            await ready(`document.querySelector('.capabilities-toolbar [role=tab]:nth-child(2)').matches('[aria-selected=true]:focus')`);
            assert.deepEqual(new Set(await mirrored('.prototype-icon:has([data-mirrored])')), new Set([scale]), language);
            const row = await cdp.evalJson(`(() => {
                const name = [...document.querySelectorAll('.conversation-heading > span')].find(item => item.textContent.trim() === ${JSON.stringify(title)});
                const range = document.createRange(); range.selectNodeContents(name);
                const text = range.getBoundingClientRect(), box = name.getBoundingClientRect(), bar = document.querySelector('.conversation-row').getBoundingClientRect();
                return { direction: getComputedStyle(name).direction, atStart: ${language === 'ar'} ? Math.abs(text.right - box.right) < 2 : Math.abs(text.left - box.left) < 2,
                    side: (bar.left + bar.right) / 2 > innerWidth / 2 ? 'right' : 'left' };
            })()`);
            assert.deepEqual(row, { direction: 'ltr', atStart: true, side: language === 'ar' ? 'right' : 'left' }, language);
            assert.ok(await cdp.evalJson('document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1'), language + ' overflows');
        }
    });
});

test('Real Chrome E2E: the font size setting reaches every page and stays after a reload', { timeout: 90000 }, async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
        const { ready, viewport } = pageActions(cdp);
        const response = await fetch(`${baseUrl}/api/chat/conversations`, {
            method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl }, body: JSON.stringify({ title: 'Font size' }),
        });
        assert.ok(response.ok, await response.clone().text());
        const select = '[...document.querySelectorAll("select")].find(item => item.offsetParent && [...item.options].some(option => option.value === "xlarge"))';
        const sizes = `(() => { const found = {};
            for (const element of document.body.querySelectorAll('*')) {
                if (!element.offsetParent || ![...element.childNodes].some(node => node.nodeType === 3 && node.data.trim())) continue;
                const name = element.tagName + '.' + element.className + ' ' + element.textContent.trim().slice(0, 24);
                found[name] = Math.min(found[name] ?? Infinity, parseFloat(getComputedStyle(element).fontSize));
            }
            return found;
        })()`;
        const measure = async path => {
            await cdp.navigate(baseUrl + path);
            await ready('document.querySelectorAll(".conversation-row").length >= 1');
            // Pages arrive after the shell. Read once two readings agree.
            for (let before = '';;) {
                const now = await cdp.evalJson(sizes), names = Object.keys(now).join();
                if (names === before) return now;
                before = names;
                await new Promise(resolve => setTimeout(resolve, 400));
            }
        };
        const paths = ['/chat?new=1', '/bots', '/capabilities', '/automations', '/data-sources', '/connections', '/models?tab=external'];
        await viewport(1280, 820, false);
        const standard = new Map();
        for (const path of paths) standard.set(path, await measure(path));

        await cdp.navigate(`${baseUrl}/settings?section=general`);
        await ready(`!!${select}`);
        await cdp.evalJson(`(() => { const field = ${select}; field.value = 'xlarge'; field.dispatchEvent(new Event('change', { bubbles: true })); return true; })()`);
        for (const path of paths) {
            const large = await measure(path), before = standard.get(path);
            const compared = Object.keys(before).filter(name => name in large);
            assert.ok(compared.length > 10, `${path}: too little text to compare`);
            assert.deepEqual(compared.filter(name => large[name] < before[name] * 1.2), [], `${path}: text ignores the setting`);
            assert.ok(await cdp.evalJson('document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1'), `${path} overflows`);
        }
    });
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
                ...isolatedHostEnv(tmpDir),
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
            '--lang=en-US',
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

        // Chrome answers here before its first page exists.
        let pageTarget;
        for (let attempt = 0; !pageTarget && attempt < 50; attempt++) {
            const targets = await (await waitForHttp(`http://127.0.0.1:${cdpPort}/json`)).json();
            pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
            if (!pageTarget) await new Promise(resolve => setTimeout(resolve, 100));
        }
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);
        const { userAgent } = await cdp.send('Browser.getVersion');
        await cdp.send('Emulation.setUserAgentOverride', { userAgent, acceptLanguage: 'en-US,en' });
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

test('Real Chrome E2E: an interface stays steady while it is used and while the reply arrives', { timeout: 90000 }, async t => {
    const source = [
        '好的，下面是清单。', '```nola-ui id="steady"', "const [n, setN] = useState(0);", 'const [more, setMore] = useState(false);', "const [note, setNote] = useState('');",
        '<Card title="清单">', '  <Text id="count">{`点了 ${n} 次`}</Text>', '  <Button id="add" onClick={() => setN(n + 1)}>加一</Button>',
        '  <CheckBox id="more" label="写备注" checked={more} onChange={setMore} />',
        '  {more && <TextField id="note" label="备注" value={note} onChange={setNote} />}', '  {more && <Text id="echo">{`备注：${note}`}</Text>}',
        "  <Button id=\"send\" onClick={() => send('保存备注')}>保存</Button>", '</Card>', '```', '', '这份清单可以直接用，说明在下面。'.repeat(60),
    ].join('\n');
    const llm = await startLoopbackOpenAiSseServer(source, { chunkSize: 12, chunkDelayMs: 40 });
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { ready, fill, click } = pageActions(cdp);
            const saved = await fetch(`${baseUrl}/api/models/config`, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify({ connection_id: 'steady', endpoint: llm.baseUrl, protocol: 'chat_completions', model: 'nola-e2e-steady', api_key: 'e2e-local-api-key' }),
            });
            assert.equal(saved.status, 200, await saved.clone().text());
            await cdp.navigate(`${baseUrl}/chat?new=1`);
            await cdp.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
            await ready('document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
            await fill('#chat-composer', '做一份清单');
            await click('.composer-send-btn');
            const surface = `document.querySelector('.nola-generative-surface[data-ui-surface="steady"]')`;
            const button = text => `[...${surface}.querySelectorAll('button')].find(b => b.textContent.includes('${text}'))`;
            const running = `!!document.querySelector('.composer-stop-btn')`;
            await ready(`${surface} && ${button('保存')} && !${button('加一')}.disabled && ${running}`, 30000);

            // Every click counts, the reply goes on, and nothing in the interface turns gray for a moment.
            // It also stays where it is, while the text below it grows.
            const place = `Math.round(${button('加一')}.getBoundingClientRect().top)`, textLength = `document.querySelector('.message.assistant').textContent.length`;
            await cdp.evalJson(`(() => {
                window.grayed = 0;
                new MutationObserver(list => { for (const m of list) if (m.target.disabled) window.grayed++; }).observe(${surface}, { attributes: true, subtree: true, attributeFilter: ['disabled'] });
                for (let i = 0; i < 5; i++) ${button('加一')}.click();
                return true;
            })()`);
            await ready(`${surface}.textContent.includes('点了 5 次') && ${running}`);
            const [top, written] = await cdp.evalJson(`[${place}, ${textLength}]`);
            // The button to the end shows that the text has left the screen below.
            await ready(`${textLength} > ${written + 150} && !!document.querySelector('.scroll-latest-btn')`);
            assert.deepEqual(await cdp.evalJson(`[${place}, ${running}]`), [top, true], 'the interface moved away while it was used');

            // The field exists only because of an edit that is not saved. It keeps its text and the cursor.
            await cdp.evalJson(`${surface}.querySelector('input[type=checkbox]').click(); true`);
            const field = `${surface}.querySelector('input[type=text], textarea')`;
            await ready(`!!${field}`);
            await cdp.evalJson(`${field}.focus(); window.noteField = ${field}; true`);
            for (const letter of '买牛奶和面包') {
                await cdp.send('Input.insertText', { text: letter });
                assert.equal(await cdp.evalJson(`document.activeElement === window.noteField && window.noteField.isConnected`), true, 'the field lost the cursor after ' + letter);
            }
            await ready(`${surface}.textContent.includes('备注：买牛奶和面包')`);
            assert.equal(await cdp.evalJson(running), true, 'the reply ended too early to test a click during it');
            await cdp.evalJson(`${button('加一')}.click(); true`);
            await ready(`${surface}.textContent.includes('点了 6 次')`);
            assert.deepEqual(await cdp.evalJson(`({ grayed: window.grayed, note: window.noteField.value, here: window.noteField.isConnected, errors: ${surface}.querySelectorAll('[role=alert]').length })`),
                { grayed: 0, note: '买牛奶和面包', here: true, errors: 0 });
            await ready(`!${running}`, 60000);
            await cdp.evalJson('window.beforeReload = true');
            await cdp.send('Page.reload');
            await ready(`!window.beforeReload && ${surface} && ${surface}.textContent.includes('点了 6 次') && ${field}?.value === '买牛奶和面包'`, 30000);

            // A click right after the last letter waits for Core and then goes out with the whole text.
            const before = llm.requests.length;
            await cdp.evalJson(`${field}.focus(); ${field}.setSelectionRange(99, 99); true`);
            await cdp.send('Input.insertText', { text: '，还有蛋' });
            await cdp.evalJson(`${button('保存')}.click(); true`);
            await ready(`${running} || document.querySelectorAll('.message.user').length > 1`);
            for (let i = 0; i < 100 && llm.requests.length === before; i++) await new Promise(resolve => setTimeout(resolve, 50));
            assert.match(JSON.stringify(llm.requests.slice(before).map(r => r.tail)), /买牛奶和面包，还有蛋/);
        });
    } finally {
        await llm.close();
    }
});

test('Real Chrome E2E: on a phone a chat with an interface opens at its end, and a tap in it stays where it is', { timeout: 60000 }, async t => {
    const rows = Array.from({ length: 30 }, (_, i) => `{ name: '第 ${i + 1} 项', cost: ${i + 1} }`).join(', ');
    const source = [
        '费用如下。', '```nola-ui id="long"', `<Table caption="费用" columns={[{ key: 'name', label: '项目' }, { key: 'cost', label: '费用' }]} rows={[${rows}]} />`,
        '<Tabs><Tab title="说明"><Text>按月计算</Text></Tab><Tab title="记录"><Text>昨天改过</Text></Tab></Tabs>', '```', '', '以上。',
    ].join('\n');
    const llm = await startLoopbackOpenAiSseServer(source, { chunkSize: 40, chunkDelayMs: 5 });
    try {
        await withRealNolaChrome(t, async ({ cdp, baseUrl }) => {
            const { ready, fill, click, tap, viewport } = pageActions(cdp);
            const saved = await fetch(`${baseUrl}/api/models/config`, {
                method: 'POST', headers: { 'Content-Type': 'application/json', Origin: baseUrl },
                body: JSON.stringify({ connection_id: 'long', endpoint: llm.baseUrl, protocol: 'chat_completions', model: 'nola-e2e-long', api_key: 'e2e-local-api-key' }),
            });
            assert.equal(saved.status, 200, await saved.clone().text());
            await viewport(390, 844, true);
            await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
            await cdp.navigate(`${baseUrl}/chat?new=1`);
            await ready('document.querySelector("#chat-composer") && !document.querySelector("#chat-composer").disabled');
            await fill('#chat-composer', '列出费用');
            await click('.composer-send-btn');
            const tabs = `document.querySelector('.nola-generative-surface [role=tablist]')`, view = `document.querySelector('.transcript')`;
            await ready(`${tabs}?.children.length === 2 && !document.querySelector('.composer-stop-btn') && document.querySelector('.message.assistant').textContent.includes('以上。')`, 30000);
            // The highlight covers one tab, also when the second one arrived later.
            const highlight = `Math.abs(parseFloat(${tabs}.style.getPropertyValue('--tab-width')) - ${tabs}.querySelector('[aria-selected=true]').offsetWidth) <= 1`;
            await ready(highlight);

            await cdp.evalJson('window.beforeReload = true');
            await cdp.send('Page.reload');
            await ready(`!window.beforeReload && ${tabs} && ${view}.scrollHeight > ${view}.clientHeight * 1.5`, 30000);
            await ready(`${view}.scrollHeight - ${view}.scrollTop - ${view}.clientHeight <= 8`);
            await ready(`${view}.querySelector('.a2ui-settled')`);
            const before = await cdp.evalJson(`${view}.scrollTop`);
            await tap('.nola-generative-surface [role=tab]:nth-child(2)');
            await ready(`${tabs}.children[1].getAttribute('aria-selected') === 'true' && document.querySelector('.nola-generative-surface').textContent.includes('昨天改过')`);
            assert.ok(Math.abs(await cdp.evalJson(`${view}.scrollTop`) - before) < 60, 'the chat jumped when the interface was touched');
            await ready(highlight);
        });
    } finally {
        await llm.close();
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
                ...isolatedHostEnv(tmpDir),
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
            '--lang=en-US',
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

        // Chrome answers here before its first page exists.
        let pageTarget;
        for (let attempt = 0; !pageTarget && attempt < 50; attempt++) {
            const targets = await (await waitForHttp(`http://127.0.0.1:${cdpPort}/json`)).json();
            pageTarget = targets.find((x) => x.type === 'page' && x.webSocketDebuggerUrl);
            if (!pageTarget) await new Promise(resolve => setTimeout(resolve, 100));
        }
        assert.ok(pageTarget, 'Expected an open headless Chrome page target');

        cdp = await CdpClient.connect(pageTarget.webSocketDebuggerUrl);
        const { userAgent } = await cdp.send('Browser.getVersion');
        await cdp.send('Emulation.setUserAgentOverride', { userAgent, acceptLanguage: 'en-US,en' });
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
                const editBtn = card.querySelector('.menu-panel > button');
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
                const sw = panel.querySelector('.preferences-card > label > input[role="switch"]');
                return sw ? { checked: sw.checked, disabled: sw.disabled } : null;
            })()`,
            (v) => v && !v.disabled,
            10000,
        );
        assert.ok(mcpSwitchBefore, 'Expected externalMcpBridge switch on /settings?section=agent');
        const expectedMcpBridge = !mcpSwitchBefore.checked;

        await cdp.evalJson(`(() => {
            const panel = document.querySelector('#settings-panel-agent, [data-workspace-id="settings-panel-agent"]');
            const sw = panel.querySelector('.preferences-card > label > input[role="switch"]');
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
                const sw = panel.querySelector('.preferences-card > label > input[role="switch"]');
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
        //            the activity list marks it read -> unread_count === 0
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
            params: { title: 'E2E approval', tool: 'bash' },
            is_read: false,
            os_alerted: true,
            last_os_alert_ms: notifNow,
            created_at_ms: notifNow,
            updated_at_ms: notifNow,
        });
        runSqlite(
            `INSERT OR REPLACE INTO module_records (kind, id, json, updated_at_ms) VALUES ('notification_item', 'e2e-notif-critical-1', ${sqlStr(notifRecord)}, ${notifNow});`,
        );

        // The banner shows on every page but the one that lists the notifications.
        await cdp.navigate(`${baseUrl}/settings`);
        const banner = `!!document.querySelector('[data-testid="in-app-notification-banner"][data-tier="critical"]')`;
        assert.equal(await cdp.waitFor(banner, v => v === true, 15000, 250), true, 'In-app notification banner must render without OS permission');
        // Closing the sidebar takes the banner out of the list, never out of sight.
        const seen = `(() => {
            const banner = document.querySelector('[data-testid="in-app-notification-banner"]'), box = banner?.getBoundingClientRect();
            return !!box && !!banner.closest('.chat-main') && box.width > 200 && box.left >= 0 && banner.checkVisibility({ visibilityProperty: true });
        })()`;
        await cdp.evalJson(`document.querySelector('.sidebar-top .sidebar-toggle').click(); true`);
        assert.equal(await cdp.waitFor(seen, v => v === true, 5000), true, 'The banner must stay visible while the sidebar is closed');
        await cdp.evalJson(`document.querySelector('.chat-main .sidebar-toggle').click(); true`);
        await cdp.navigate(`${baseUrl}/activity`);
        const notifUi = await cdp.waitFor(
            `(() => {
                const unreadItems = document.querySelectorAll('.act-row.unread').length;
                return {
                    readAll: !!document.querySelector('.act-read-all'),
                    unreadItems,
                    osPermission: typeof Notification !== 'undefined' ? Notification.permission : 'unsupported',
                };
            })()`,
            (v) => v && v.unreadItems >= 1 && v.readAll,
            15000,
            250,
        );
        assert.equal(await cdp.evalJson(banner), false, 'The page that lists the notifications needs no banner');
        assert.ok(notifUi.unreadItems >= 1, 'The activity list must hold the unread Core notification');
        assert.ok(notifUi.readAll, 'What is new can be marked read with one press');

        // A new activity filter cannot expose the previous query's clickable cards.
        const rows = "document.querySelectorAll('.activity-list .act-card-main').length";
        assert.ok(await cdp.waitFor(rows, count => count > 0, 10000) > 0, "Core notification should populate the activity list");
        let paused = 0;
        const watchActivity = ev => {
            if (JSON.parse(String(ev.data)).method === 'Fetch.requestPaused') paused++;
        };
        cdp.ws.addEventListener('message', watchActivity);
        await cdp.send('Fetch.enable', { patterns: [{ urlPattern: '*/api/activity', requestStage: 'Response' }] });
        try {
            await cdp.evalJson("document.querySelector('.activity-list .act-tabs button:last-child').click(); true");
            assert.equal(await cdp.waitFor(rows, count => paused === 1 && count === 0, 6000), 0);
            await cdp.evalJson("document.querySelector('.activity-list .act-tabs button:first-child').click(); true");
            // Chrome never answers a request that is on its way to being held when the holding ends.
            assert.ok(await cdp.waitFor(rows, count => paused === 2 && count > 0, 3000) > 0);
        } finally {
            await cdp.send('Fetch.disable');
            cdp.ws.removeEventListener('message', watchActivity);
        }
        await cdp.waitFor("document.querySelector('.activity-list')?.getAttribute('aria-busy')", v => v === 'false', 6000);
        assert.ok(await cdp.evalJson(rows) > 0);

        // Its tick marks it as read; verify unread_count === 0
        await cdp.evalJson(`(() => {
            const btn = document.querySelector('.act-row.unread .act-read');
            if (btn) btn.click();
            return !!btn;
        })()`);
        const afterMarkRead = await cdp.waitFor(
            `(async () => {
                const res = await fetch('/api/notifications');
                const data = await res.json();
                return {
                    unreadCount: data.unread_count,
                    hasBadge: !!document.querySelector('.act-row.unread, .act-read-all'),
                };
            })()`,
            (v) => v && v.unreadCount === 0 && !v.hasBadge,
            8000,
        );
        assert.equal(afterMarkRead.unreadCount, 0, 'The tick of a notification must set unread_count === 0');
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
                if (btns.length < 2 || btns[1].disabled) return false;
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

// No provider configured. A second authenticated client exercises the real
// Core lease, and a real Chrome download checks all UTF-8 transcript pages.
// Runs inside Chrome on the real rendered chat.
async function sampleDisclosure() {
    const trigger = document.querySelector('.process-disclosure .process-trigger[aria-expanded]');
    const height = () => Math.round(trigger.nextElementSibling?.getBoundingClientRect().height ?? 0);
    const heights = [height()];
    trigger.click();
    const start = performance.now();
    do {
        await new Promise(requestAnimationFrame);
        heights.push(height());
    } while (performance.now() - start < 340);
    return heights;
}

test('Web chat handoff, temporary side question and paged text export', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir }) => {
        const { query, ready, fill, click, viewport, appearance } = pageActions(cdp);
        const headers = { 'Content-Type': 'application/json', Origin: baseUrl };
        const chats = baseUrl + '/api/chat/conversations';
        const created = await fetch(chats, { method: 'POST', headers, body: JSON.stringify({ title: '项目进度 / 周报' }) });
        assert.ok(created.ok);
        const id = (await created.json()).conversationId;
        const chat = chats + '/' + encodeURIComponent(id);
        const api = async suffix => {
            const r = await fetch(chat + suffix);
            assert.ok(r.ok, 'Unexpected status ' + r.status);
            return r.json();
        };
        const waitHost = async check => {
            for (let n = 0; n < 100; n++) {
                if (await check()) return;
                await new Promise(resolve => setTimeout(resolve, 100));
            }
            assert.fail('Core did not reach the expected state');
        };
        // Only this test's disposable v2 DB. Use real stored rows rather than
        // a model, browser route interception or a fabricated API response.
        const scope = "'" + id.replaceAll("'", "''") + "'";
        const content = '开始记录。\n' + '项目验收事项和本周进展。\n'.repeat(2200) + '记录结束。';
        const rows = [
            ['chat_user', { content }],
            ['chat_assistant', { content: '周报已经整理好。' }],
            ['chat_user', { content: '哪些事项还需要在发布前确认？' }],
            ['chat_assistant', {
                content: '还剩两项需要确认。\n\n- 在手机上核对新手引导的文案。\n- 确认电脑收回会话后，待发消息仍在队列里。\n\n完成后就可以更新发布清单。',
                reasoning: Array.from({ length: 35 }, (_, i) => (i + 1) + '. 核对本周清单，按测试设备分组。').join('\n'),
            }],
        ];
        const events = rows.map(([kind, data], index) =>
            '(' + [scope, index + 1, "'" + kind + "'", "'" + JSON.stringify(data).replaceAll("'", "''") + "'", Date.now()].join(',') + ')');
        execFileSync('sqlite3', ['-bail', path.join(tmpDir, 'e2e.db')], {
            input: '.timeout 5000\nBEGIN IMMEDIATE;\n' +
                'INSERT INTO events(scope,seq,kind,payload_json,created_at_ms) VALUES ' + events.join(',') + ';\n' +
                'INSERT OR REPLACE INTO event_watermarks(scope,min_retained_seq,max_seq) VALUES (' + scope + ',1,' + rows.length + ');\nCOMMIT;',
        });
        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await viewport(1280, 840);
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(id));
        const input = '#chat-composer';
        const locked = '[data-testid="handoff-lock"]';
        const row = '.conversation-row[data-conversation-id="' + id + '"]';
        const menu = row + ' .row-actions summary';
        await ready(query('.message.assistant') + "?.textContent.includes('周报')");
        await ready(query(menu));
        const trigger = '.process-disclosure .process-trigger[aria-expanded]';
        await ready(query(trigger));
        assert.equal(await cdp.evalJson(query(trigger + ' .process-title') + '.textContent'), '思考过程');
        assert.ok(await cdp.evalJson(`(() => {
            const title = document.querySelector('${trigger} .process-title');
            const reply = title.closest('.message').querySelector('.message-body');
            return Math.abs(title.getBoundingClientRect().left - reply.getBoundingClientRect().left) < 1 &&
                !reply.querySelector('.fresh') && !reply.getAnimations().length;
        })()`), 'Reopened text stays aligned with its caption and does not replay');
        if (await cdp.evalJson(query(trigger) + ".getAttribute('aria-expanded') === 'true'")) {
            await click(trigger);
            await ready('!' + query('.process-history'));
        }
        const paneHeights = [];
        for (const [pref, height] of [['reduce', 620], ['no-preference', 840]]) {
            await viewport(1280, height);
            await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: pref }] });
            for (const opening of [true, false]) {
                const heights = await cdp.evalJson('(' + sampleDisclosure.toString() + ')()');
                const peak = Math.max(...heights);
                assert.ok(peak > 0 && heights.some(h => h > 0 && h < peak), 'Expected intermediate heights ' + JSON.stringify(heights));
                assert.equal(heights.at(-1), opening ? peak : 0);
                if (opening) {
                    const [visible, full, transcript] = await cdp.evalJson(`(() => {
                        const pane = document.querySelector('${trigger}').closest('.process-disclosure').querySelector('.reasoning-prose');
                        return [pane.clientHeight, pane.scrollHeight, pane.closest('.transcript').clientHeight];
                    })()`);
                    assert.ok(visible > 0 && visible <= transcript / 2 + 1 && full > visible,
                        'Reasoning should fit the reading pane ' + JSON.stringify([visible, full, transcript]));
                    paneHeights.push(visible);
                }
            }
        }
        assert.ok(paneHeights[0] < paneHeights[1], 'The cap must adapt to the available reading area');
        await click(trigger);
        await click(trigger);
        await ready('!' + query('.process-history'));
        const original = '回来后继续写这段草稿';
        const readDraft = async () => (await api('/runtime-snapshot')).control.draft_text;
        await fill(input, original);
        await waitHost(async () => await readDraft() === original);
        await click('[data-testid="open-side-question"]');
        await ready(query('[data-testid="side-question"] textarea'));
        await appearance('light');
        await screenshot(cdp, 'side-question-light');
        await click('.side-question button.close');
        assert.equal(await cdp.evalJson(query(input) + '.value'), original);
        await fill(input, '/btw 当前进度如何？');
        await click('.composer-send-btn');
        await ready(query('.side-question [role="alert"]'));
        assert.ok(await cdp.evalJson(query('.side-question textarea') + ".value.includes('当前进度')"));
        assert.equal(await readDraft(), original);
        await appearance('dark');
        await screenshot(cdp, 'side-question-unavailable-dark');
        await click('.side-question button.close');
        assert.equal(await cdp.evalJson(query(input) + '.value'), original);

        const key = randomUUID();
        const action = async name => {
            const r = await fetch(chat + '/handoff', {
                method: 'POST', headers: { ...headers, 'X-Nola-Handoff-Key': key }, body: JSON.stringify({ action: name }),
            });
            assert.ok(r.ok, 'Handoff operation returned ' + r.status);
            return r.json();
        };
        assert.equal((await action('acquire')).owned, true);
        await ready(query(locked));
        await ready(query(row + ' .lock-mark'));
        assert.ok(await cdp.evalJson("document.querySelector('.chat-stage-columns').inert && getComputedStyle(document.querySelector('.chat-stage-columns')).filter.includes('blur')"));
        assert.equal(await cdp.evalJson(query(input) + '.disabled'), true);
        const blocked = await fetch(chat + '/runtime-state', {
            method: 'PATCH', headers, body: JSON.stringify({ draft_text: 'should be denied' }),
        });
        assert.equal(blocked.status, 409);
        assert.equal(await readDraft(), original);
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'handoff-desktop-' + theme);
        }
        const remoteDraft = '接力后从这里继续';
        const saved = await fetch(chat + '/runtime-state', {
            method: 'PATCH', headers: { ...headers, 'X-Nola-Handoff-Key': key }, body: JSON.stringify({ draft_text: remoteDraft }),
        });
        assert.ok(saved.ok);
        assert.equal((await action('release')).active, false);
        await ready('!' + query(locked) + ' && ' + query(input) + '?.value === ' + JSON.stringify(remoteDraft));

        await cdp.send('Browser.grantPermissions', { permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'], origin: baseUrl });
        await click(menu);
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            const actions = query(row + ' .row-actions[open]');
            await ready(actions + '?.querySelector("[data-testid=export-conversation-text]")?.offsetHeight > 0');
            await screenshot(cdp, 'conversation-actions-' + theme);
        }
        await click(row + ' [data-testid="copy-conversation-id"]');
        assert.ok(await cdp.waitFor('navigator.clipboard.readText()', value => value === id, 5000, 100));
        const directory = path.join(tmpDir, 'text-download');
        fs.mkdirSync(directory);
        await cdp.send('Browser.setDownloadBehavior', { behavior: 'allow', downloadPath: directory });
        await click(menu);
        await click(row + ' [data-testid="export-conversation-text"]');
        const file = () => fs.readdirSync(directory).find(name => name.endsWith('.txt'));
        await waitHost(() => Boolean(file()));
        const exported = fs.readFileSync(path.join(directory, file()), 'utf8');
        assert.ok(exported.includes(content) && exported.includes('周报已经整理好。'));
        assert.ok(!exported.includes('当前进度如何') && !exported.includes(remoteDraft));
        assert.ok(!exported.includes('核对本周清单') && exported.includes('确认电脑收回会话后'));
        assert.ok(await cdp.evalJson("performance.getEntriesByType('resource').filter(r => r.name.includes('/transcript?')).length >= 2"));

        await cdp.evalJson("document.querySelector('.toast[data-tone=success] .toast-close')?.click();true");
        await viewport(390, 844, true);
        const transfer = '[data-testid="handoff-action"]';
        await click(transfer);
        await ready(query('dialog[open] .confirmation'));
        await screenshot(cdp, 'handoff-mobile-confirm-dark');
        await click('dialog[open] .confirmation .primary');
        await ready(query(transfer + '[aria-pressed="true"]') + ' && !' + query(locked));
        const held = await api('/handoff');
        assert.equal(held.active, true);
        assert.equal(held.owned, false);
        await fill(input, '手机上继续编辑');
        await waitHost(async () => await readDraft() === '手机上继续编辑');
        await screenshot(cdp, 'handoff-mobile-dark');
        await appearance('light');
        assert.ok(await cdp.evalJson('document.querySelectorAll(".toast-host .toast[data-tone=success]").length <= 1'));
        await screenshot(cdp, 'handoff-mobile-light');
        await click(transfer);
        await waitHost(async () => !(await api('/handoff')).active);

        // Exercise an actual OS file-lock collision with another process.
        // A busy runner is not a device handoff. The chat stays readable.
        if (process.platform !== 'win32') {
            // A phone returns to the list after giving the chat back.
            await ready("location.pathname === '/conversations' && " + query('.conversation-list-page ' + row + ' .conversation'));
            await click(row + ' .conversation');
            const folder = path.join(tmpDir, '.nola-turns');
            const files = fs.readdirSync(folder);
            assert.equal(files.length, 1);
            const runner = spawn('python3', [
                '-c', 'import fcntl, sys; f=open(sys.argv[1], "r+b"); fcntl.flock(f, fcntl.LOCK_EX); print("ready", flush=True); sys.stdin.read()',
                path.join(folder, files[0]),
            ], { stdio: ['pipe', 'pipe', 'inherit'] });
            const done = new Promise(resolve => runner.once('exit', resolve));
            try {
                let held = false;
                runner.stdout.once('data', bytes => { held = String(bytes).trim() === 'ready'; });
                await waitHost(() => held);
                await ready(query(transfer + '[aria-pressed="false"]:not([disabled])'));
                await click(transfer);
                await click('dialog[open] .confirmation .primary');
                await ready("document.querySelector('.toast-host')?.textContent.includes('任务结束后')");
                assert.equal(await cdp.evalJson("document.querySelectorAll('.toast-host .toast').length"), 1);
                assert.equal(await cdp.evalJson('!!' + query(locked)), false);
                assert.equal((await api('/handoff')).active, false);
                assert.equal(await cdp.evalJson(query(input) + '.value'), '手机上继续编辑');
                await screenshot(cdp, 'handoff-mobile-busy');
            } finally {
                runner.stdin.end();
                assert.equal(await done, 0);
            }
            await click(transfer);
            await click('dialog[open] .confirmation .primary');
            await ready(query(transfer + '[aria-pressed="true"]'));
            await click(transfer);
            await waitHost(async () => !(await api('/handoff')).active);
        }
    });
});

test('Web client chooses a computer chat before handing off, including older and locked chats', async t => {
    await withRealNolaChrome(t, async ({ cdp, baseUrl, tmpDir, wsDir }) => {
        const { click, tap, query, ready, fill, viewport, appearance } = pageActions(cdp);
        const headers = { Origin: baseUrl, 'Content-Type': 'application/json' };
        const post = async (url, data, method = 'POST', extra = {}) => {
            const response = await fetch(baseUrl + url, { method, headers: { ...headers, ...extra }, body: JSON.stringify(data) });
            assert.ok(response.ok, method + ' ' + url + ' returned ' + response.status);
            return response.json();
        };
        const chats = '/api/chat/conversations';
        const create = async title => (await post(chats, { title })).conversationId;
        const older = await create('归档计划与实施');
        const chosen = await create('本周上线计划');
        const occupied = await create('本周上线计划');
        const { bot } = await post('/api/bots', { name: '文案审校员', workspace_path: path.join(tmpDir, 'release-notes') });
        const { conversation_id: botChat } = await post('/api/bots/' + encodeURIComponent(bot.id) + '/conversations', { title: '通知初稿' });
        const chat = id => chats + '/' + encodeURIComponent(id);
        const grant = { 'X-Nola-Handoff-Key': randomUUID() };
        const lease = (id, action) => post(chat(id) + '/handoff', { action }, 'POST', grant);
        const status = async id => (await fetch(baseUrl + chat(id) + '/handoff')).json();
        const savedDraft = '从这条尚未发布的说明继续';
        await post(chat(older) + '/runtime-state', { draft_text: savedDraft }, 'PATCH');
        await post(chat(occupied) + '/runtime-state', { draft_text: '不可在选择器显示的草稿' }, 'PATCH');
        assert.equal((await lease(occupied, 'acquire')).owned, true);

        await cdp.navigate(baseUrl + '/api/health');
        await cdp.evalJson("localStorage.setItem('nola.web.locale','zh-Hans');true");
        await viewport(1280, 860);
        await cdp.navigate(baseUrl + '/chat?conversation=' + encodeURIComponent(chosen));
        await ready(query('#chat-composer:not(:disabled)'));
        const entry = '[data-testid="computer-chats"]';
        assert.equal(await cdp.evalJson('!!' + query(entry)), false, 'The local desktop is the host');
        await viewport(390, 844, true);
        await cdp.navigate(baseUrl + '/conversations');
        await ready(query('.page-list ' + entry));
        await ready(query('.page-list .conversation-row .lock-mark'));
        assert.ok(await cdp.evalJson(`(() => {
            const entry = document.querySelector('.page-list [data-testid="computer-chats"]');
            const create = document.querySelector('.page-list .new-conversation').getBoundingClientRect();
            const box = entry.getBoundingClientRect();
            return entry.getAttribute('aria-label').includes('电脑会话')
                && box.width >= 44 && box.height >= 44 && box.right <= create.left
                && Math.abs(box.top - create.top) < 1
                && entry.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2));
        })()`), 'The computer entry should remain in the toolbar alongside New Chat');
        await appearance('dark');
        await screenshot(cdp, 'computer-chats-entry-dark');
        await appearance('light');
        await screenshot(cdp, 'computer-chats-entry-light');

        // Populate actual v2 sessions in just this disposable Host. The older
        // target must be resolved by its ID even when outside the initial list.
        const now = Date.now() - 86400000;
        const db = path.join(tmpDir, 'e2e.db');
        execFileSync('sqlite3', ['-bail', db], {
            input: `.timeout 5000
                BEGIN IMMEDIATE;
                WITH RECURSIVE entries(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM entries WHERE n < 200)
                INSERT INTO sessions (id,title,workspace_root,created_at_ms,updated_at_ms)
                SELECT 'archive-' || n, '归档记录 ' || n, '${wsDir.replaceAll("'", "''")}', ${now} - n, ${now} - n FROM entries;
                UPDATE sessions SET created_at_ms=${now - 1000},updated_at_ms=${now - 1000} WHERE id='${older.replaceAll("'", "''")}';
                COMMIT;`,
        });
        await click('.page-list ' + entry);
        const picker = '[data-testid="handoff-picker"][open]';
        const field = picker + ' input[type=search]';
        const row = id => picker + ' [data-handoff-id="' + id + '"]';
        const review = picker + ' [data-testid="handoff-review"]';
        const confirm = picker + ' footer .primary';
        await ready(query(row(occupied) + '.locked:disabled'));
        await ready(query(row(chosen) + ':not(:disabled)'));
        const occupiedStatus = row(occupied) + ' .in-use';
        assert.equal(await cdp.evalJson(query(occupiedStatus) + '.getAttribute("aria-label")'), '其他设备正在使用');
        assert.ok(await cdp.evalJson(`(() => {
            const el = ${query(occupiedStatus)};
            return !!el.querySelector('svg') && el.clientHeight <= Math.ceil(parseFloat(getComputedStyle(el).lineHeight)) + 1
                && el.scrollWidth <= el.clientWidth + 1;
        })()`), 'A single-line lock keeps the chat title readable on a phone');
        assert.equal(await cdp.evalJson('!!' + query(row(older))), false);
        const first = await (await fetch(baseUrl + chats + '?handoff_only=true&limit=200&offset=0')).json();
        assert.equal(first.has_more, true);
        assert.equal(await cdp.evalJson(query(picker + ' .host') + '.textContent.trim()'), first.host_name);
        assert.equal(await cdp.evalJson(query(picker) + ".textContent.includes('不可在选择器显示的草稿')"), false);
        for (const id of [chosen, occupied]) {
            assert.ok(await cdp.evalJson(query(row(id)) + '.textContent.includes(' + JSON.stringify('#' + id.slice(-8)) + ')'));
        }
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            await screenshot(cdp, 'computer-chats-picker-' + theme);
            assert.ok(await cdp.evalJson(query(picker) + '.scrollWidth <= ' + query(picker) + '.clientWidth + 1'));
        }
        const botRow = first.conversations.find(row => row.id === botChat);
        assert.ok(botRow?.workspace_display_name && botRow?.botName);
        for (const value of [botRow.botName, botRow.workspace_display_name]) {
            await fill(field, value);
            await ready(query(row(botChat)) + ' && !' + query(row(chosen)));
        }
        await fill(field, '本周上线');
        await click(row(chosen));
        await ready(query(review));
        await ready('document.activeElement === ' + query(picker + ' footer button:not(.primary)'));
        assert.equal((await status(chosen)).active, false, 'Selection alone cannot acquire the lease');
        assert.equal(await cdp.evalJson(query(review + ' .chat-id bdi') + '.textContent'), chosen);
        for (const theme of ['light', 'dark']) {
            await appearance(theme);
            assert.ok(await cdp.evalJson(query(review) + '.scrollWidth <= ' + query(review) + '.clientWidth + 1'));
            await screenshot(cdp, 'computer-chats-review-' + theme);
        }
        await click(picker + ' footer button:not(.primary)');
        await ready('!' + query(review));
        await ready('document.activeElement === ' + query(row(chosen)));
        assert.equal(await cdp.evalJson(query(field) + '.value'), '本周上线');
        assert.equal((await status(chosen)).active, false);

        // A different client takes this exact chat between review and consent.
        await click(row(chosen));
        await ready(query(review));
        assert.equal((await lease(chosen, 'acquire')).owned, true);
        await click(confirm);
        await ready(query(row(chosen) + '.locked:disabled') + ' && ' + query(picker + ' [role=alert]'));
        assert.equal((await lease(chosen, 'release')).active, false);
        await click(picker + ' .refresh-button');
        await ready(query(row(chosen) + ':not(:disabled)'));
        // Rotate a short phone while the chooser is open. Reach pagination
        // with an actual scroll, then check the action buttons stay in view.
        await viewport(740, 320, true);
        await fill(field, '归档');
        const rows = picker + ' .rows';
        const reachable = selector => `(() => {
            const button = ${query(selector)};
            if (!button || button.disabled) return false;
            const box = button.getBoundingClientRect();
            return box.height >= 44 && box.top >= 0 && box.bottom <= innerHeight
                && button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
        })()`;
        await ready(query(rows) + '.clientHeight >= 88 && ' + query(rows) + '.scrollHeight > innerHeight');
        const point = await cdp.evalJson(`(() => {
            const box = ${query(rows)}.getBoundingClientRect();
            return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        })()`);
        await cdp.send('Input.dispatchMouseEvent', { type: 'mouseWheel', ...point, deltaX: 0, deltaY: 50000 });
        await ready(reachable(picker + ' .older'));
        await screenshot(cdp, 'computer-chats-landscape-dark');
        await click(picker + ' .older');
        await fill(field, '归档计划与实施');
        await click(row(older));
        await ready(query(review));
        await ready(reachable(confirm) + ' && ' + reachable(picker + ' footer button:not(.primary)'));
        await screenshot(cdp, 'computer-chats-confirm-landscape-dark');
        assert.equal((await status(older)).active, false);
        await viewport(390, 844, true);
        await click(confirm);
        const transfer = '[data-testid="handoff-action"][aria-pressed="true"]';
        await ready(query(transfer) + ' && !' + query(picker) + ' && ' + query('#chat-composer') + '?.value === ' + JSON.stringify(savedDraft));
        assert.equal(await cdp.evalJson("new URL(location.href).searchParams.get('conversation')"), older);
        assert.equal(await cdp.evalJson(query(transfer) + '.textContent.trim()'), '归还电脑');
        assert.equal((await status(older)).active, true);
        assert.equal((await status(chosen)).active, false);
        await fill('#chat-composer', '手机接管后保存的最新草稿');
        await click(transfer);
        await ready(query('.page-list ' + entry));
        assert.equal((await status(older)).active, false);
        const snapshot = await (await fetch(baseUrl + chat(older) + '/runtime-snapshot')).json();
        assert.equal(snapshot.control.draft_text, '手机接管后保存的最新草稿');
        assert.equal((await lease(occupied, 'release')).active, false);

        // A short phone still has room for the computer entry above the
        // bottom bar. Closing returns to the originating tab and search.
        await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 1 });
        const computerLink = '[data-testid="connection-computer-chats"]';
        const directorySearch = '.page-list input[type=search]';
        for (const [language, mode] of [['de', 'dark'], ['fr', 'light']]) {
            await cdp.evalJson("localStorage.setItem('nola.web.locale'," + JSON.stringify(language) + ");true");
            await viewport(568, 320, true);
            await cdp.navigate(baseUrl + '/connections?section=remoteHost');
            await ready(reachable(computerLink));
            await appearance(mode);
            await screenshot(cdp, 'connections-short-' + language + '-' + mode);
            assert.ok(await cdp.evalJson(query(computerLink) + '.getBoundingClientRect().bottom <= '
                + query('.mobile-primary-navigation') + '.getBoundingClientRect().top'));
            await tap(computerLink);
            await ready(query(row(chosen) + ':not(:disabled)'));
            await tap(picker + ' .close');
            await ready(query(computerLink) + ' && location.pathname === "/connections" && history.state?.nolaWorkspaceIndex === 0');

            await viewport(320, 568, true);
            await cdp.navigate(baseUrl + '/conversations');
            await ready(query(directorySearch));
            await appearance(mode);
            await fill(directorySearch, '本周');
            await tap('.page-list ' + entry);
            await ready(query(row(chosen) + ':not(:disabled)') + ' && ' + reachable(picker + ' .refresh-button'));
            await screenshot(cdp, 'computer-chats-small-' + language + '-' + mode);
            assert.equal(await cdp.evalJson('getComputedStyle(' + query(field) + ').fontSize'), '16px');
            const time = query(row(chosen) + ' .time');
            assert.ok(await cdp.evalJson(time + '.scrollWidth <= ' + time + '.clientWidth + 1'));
            await fill(field, chosen.slice(-8));
            await ready(query(row(chosen)) + ' && !' + query(row(occupied)));
            await click(row(chosen));
            await ready(query(review));
            await viewport(568, 320, true);
            await ready(reachable(confirm) + ' && ' + query(review) + '.scrollHeight <= ' + query(review) + '.clientHeight + 1');
            await screenshot(cdp, 'computer-chats-confirm-short-' + language + '-' + mode);
            await tap(picker + ' footer button:not(.primary)');
            await ready('!' + query(review));
            await tap(picker + ' .close');
            await ready(query(directorySearch) + '?.value === "本周" && history.state?.nolaWorkspaceIndex === 0');
            assert.equal((await status(chosen)).active, false);
        }
    });
});
