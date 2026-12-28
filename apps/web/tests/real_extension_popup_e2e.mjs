// SPDX-License-Identifier: AGPL-3.0-only
// Requires the packaged Chrome for Testing and Playwright from apps/windows.
// This is a real Native Messaging registration under a disposable profile only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import net from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from '../../windows/node_modules/playwright/index.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const extension = path.join(root, 'apps/web/native_browser/extension');
const nativeHost = path.join(extension, '../host');
const locales = ['zh-CN', 'zh-TW', 'en', 'ja', 'ko', 'fr', 'de', 'ru', 'es'];
const quote = word => "'" + word.replaceAll("'", "'\\''") + "'";

async function chromeLocale(home, locale) {
    if (process.platform !== 'darwin') return {};
    // On macOS --lang changes the web locale, but not the language of the
    // extension bundle. Supply the preference to this process only.
    const executablePath = path.join(home, 'chrome-' + locale);
    const languages = quote('("' + locale + '")');
    await writeFile(executablePath, '#!/bin/sh\nexec ' + quote(chromium.executablePath()) +
        ' -AppleLanguages ' + languages + ' "$@"\n', { mode: 0o700 });
    return { executablePath, ignoreDefaultArgs: ['about:blank'] };
}

async function availablePort() {
    const server = net.createServer();
    await new Promise((resolve, reject) => server.on('error', reject).listen(0, '127.0.0.1', resolve));
    const { port } = server.address();
    await new Promise(resolve => server.close(resolve));
    return port;
}

async function waitForOnline(url, check) {
    const deadline = Date.now() + 15_000;
    do {
        try {
            const res = await fetch(url, { signal: AbortSignal.timeout(1500) });
            if (res.ok && check(await res.json())) return;
        } catch { /* Host may still be starting. */ }
        await delay(150);
    } while (Date.now() < deadline);
    assert.fail('No verified connection to the isolated Host at ' + url);
}

async function installNativeHost(profile, extensionId, delayFirstLaunch) {
    const template = JSON.parse(await readFile(path.join(nativeHost, 'com.nola.native_browser.json.template'), 'utf8'));
    const launcher = path.join(profile, 'run-bridge');
    // Delay only the first process launch. Every attempt uses Chrome's native
    // messaging port and the shipped Python bridge with the real Nola host.
    const startup = delayFirstLaunch
        ? 'if mkdir ' + quote(path.join(profile, 'first-start')) + ' 2>/dev/null; then sleep 14; fi\n'
        : '';
    await writeFile(launcher, '#!/bin/sh\n' + startup + 'exec python3 ' + quote(path.join(nativeHost, 'nola_native_browser_host.py')) + ' "$@"\n',
        { mode: 0o700 });
    const dir = path.join(profile, 'NativeMessagingHosts');
    await mkdir(dir, { recursive: true });
    template.path = launcher;
    template.allowed_origins = ['chrome-extension://' + extensionId + '/'];
    await writeFile(path.join(dir, template.name + '.json'), JSON.stringify(template));
}

async function checkPopup(page, state, language) {
    const main = page.locator('main[data-state="' + state + '"]');
    await main.waitFor({ timeout: 12_000 });
    const bundle = JSON.parse(await readFile(path.join(extension, '_locales', language.replace('-', '_'), 'messages.json'), 'utf8'));
    assert.equal(await main.locator('h1').textContent(), bundle[state].message);
    assert.equal(await main.locator('p').textContent(), bundle[state + 'Hint'].message);
    assert.equal(await page.locator('#retry').isVisible(), state !== 'connected');
    for (const colorScheme of ['light', 'dark']) {
        await page.emulateMedia({ colorScheme });
        const bounds = await page.evaluate(() => {
            const box = document.body.getBoundingClientRect();
            const target = document.getElementById('retry').getBoundingClientRect();
            return { width: document.documentElement.scrollWidth, screen: innerWidth,
                height: box.height, target: target.height };
        });
        assert.ok(bounds.width <= bounds.screen && bounds.height <= 600, language + ' ' + state);
        if (state !== 'connected') assert.ok(bounds.target >= 44);
        if (process.env.NOLA_E2E_EVIDENCE_DIR) {
            const images = path.join(process.env.NOLA_E2E_EVIDENCE_DIR, 'web');
            await mkdir(images, { recursive: true });
            const file = ['bridge', language, state, colorScheme].join('-') + '.png';
            await page.locator('body').screenshot({ path: path.join(images, file) });
        }
    }
}

test('Real Chrome popup recovers from a missing Native Messaging host in the same profile', async () => {
    if (process.platform === 'win32') throw new Error('This isolated profile registration requires macOS or Linux');
    const home = await mkdtemp(path.join(tmpdir(), 'nola-extension-'));
    const port = await availablePort();
    const web = 'http://127.0.0.1:' + port;
    const env = {
        HOME: home, PATH: process.env.PATH, TMPDIR: home,
        NOLA_DB_PATH: path.join(home, 'host.db'), NOLA_PROJECT_ROOT: home, NOLA_CLI_PROJECT_ROOT: home,
        NOLA_NATIVE_BROWSER_CONFIG: path.join(home, 'bridge.json'),
        NOLA_NATIVE_BROWSER_TOKEN: randomBytes(32).toString('hex'), NOLA_NATIVE_BROWSER_SERVER_URL: web,
        XDG_CONFIG_HOME: path.join(home, 'config'), XDG_CACHE_HOME: path.join(home, 'cache'),
        XDG_DATA_HOME: path.join(home, 'data'), XDG_STATE_HOME: path.join(home, 'state'),
    };
    const nola = spawn(process.env.NOLA_BIN || path.join(root, 'target/debug/nola'),
        ['web', '--host', '127.0.0.1', '--port', String(port), '--web-root', path.join(root, 'apps/web')],
        { env, cwd: home, stdio: 'ignore' });
    const exited = new Promise(resolve => { nola.once('exit', resolve); nola.once('error', resolve); });
    try {
        await waitForOnline(web + '/api/health', () => true);
        for (const locale of locales) {
            const profile = path.join(home, 'profile-' + locale);
            const context = await chromium.launchPersistentContext(profile, {
                channel: 'chromium', headless: true, chromiumSandbox: true, env, locale,
                ...await chromeLocale(home, locale),
                args: ['--lang=' + locale, '--disable-extensions-except=' + extension, '--load-extension=' + extension],
                viewport: { width: 320, height: 600 },
            });
            try {
                const worker = context.serviceWorkers()[0] ?? await context.waitForEvent('serviceworker', { timeout: 12000 });
                const page = context.pages()[0];
                const errors = [];
                page.on('pageerror', e => errors.push(e.message));
                await page.goto(new URL('popup.html', worker.url()).href);
                await checkPopup(page, 'disconnected', locale);
                const delayFirstLaunch = locale === locales[0];
                await installNativeHost(profile, new URL(worker.url()).hostname, delayFirstLaunch);
                const beforeInstall = Date.now();
                await page.locator('#retry').click();
                if (delayFirstLaunch) {
                    await page.locator('main[data-state="connecting"]').waitFor({ timeout: 3000 });
                    await page.locator('main[data-state="disconnected"] + #retry').waitFor({ timeout: 12_000 });
                    assert.ok(Date.now() - beforeInstall >= 9_000, 'Wait for the native handshake deadline');
                    await page.locator('#retry').click();
                }
                await checkPopup(page, 'connected', locale);
                await waitForOnline(web + '/api/native-browser/status',
                    status => status.connected && status.last_poll_ms >= beforeInstall);
                await page.reload();
                await page.locator('main[data-state="connected"]').waitFor({ timeout: 5000 });
                assert.deepEqual(errors, []);
                console.log('Verified native handshake and reopen in ' + locale);
            } finally {
                await context.close();
            }
        }
    } finally {
        nola.kill();
        await exited;
        await rm(home, { recursive: true, force: true });
    }
});
