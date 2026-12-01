// SPDX-License-Identifier: Apache-2.0
// Refresh the static prototype from actual Web / Tauri page components.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createInterface } from 'node:readline';
import { chromium } from '../../../apps/windows/node_modules/playwright/index.mjs';
import { startupPageHtml } from '../../../apps/windows/dist/startupPage.js';
import { stringsFor } from '../../../apps/windows/dist/i18n.js';

const here = dirname(fileURLToPath(import.meta.url));
const target = join(here, 'web-windows');
const size = {width: 1360, height: 850};
const entries = [
    ['chat', '对话'], ['resources', '资源与能力'], ['today', '今日'], ['activity', '活动'],
    ['automations', '自动化'], ['data-sources', '数据中心'], ['models', '模型'],
    ['capabilities', '能力库'], ['experts', '管理专家'], ['inspector', '会话详情'],
    ['settings', '设置'], ['starting', 'Windows 启动'], ['recovery', 'Windows 启动恢复'],
];
const resources = entries.slice(2, 8);
const host = spawn(process.platform === 'win32' ? 'python' : 'python3', [join(here, 'web-windows-preview.py'), '--no-open', '--stop-on-stdin-close'], {
    stdio: ['pipe', 'pipe', 'inherit'],
});
const lines = createInterface({input: host.stdout});
const timeout = setTimeout(() => host.stdin.end(), 20000);
let browser;
try {
    const first = await lines[Symbol.asyncIterator]().next();
    assert.ok(!first.done && /^http:\/\/127\.0\.0\.1:\d+\/chat$/.test(first.value), 'isolated host did not start');
    clearTimeout(timeout);
    const base = new URL(first.value);
    browser = await chromium.launch({channel: 'chrome'});
    const context = await browser.newContext({viewport: size, locale:'zh-CN', reducedMotion:'reduce', colorScheme:'light'});
    await context.addCookies([{name:'nola_ui_locale', value:'zh', url:base.origin}]);
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await context.route('**/*', r => new URL(r.request().url()).origin === base.origin ? r.continue() : r.abort());
    const session = await context.newCDPSession(page);
    const manifest = {};
    await mkdir(target, {recursive:true});
    async function snapshot(id, targets = []) {
        await page.evaluate(() => document.fonts.ready);
        await page.mouse.move(1, 1);
        await page.waitForFunction(() => !document.body.innerText.includes('正在加载页面'));
        const links = [];
        for (const [key, locator] of targets) {
            if (!await locator.isVisible()) continue;
            const box = await locator.boundingBox();
            if (box && box.width && box.height) links.push([key, ...[box.x, box.y, box.width, box.height].map(Math.round)]);
        }
        const result = await session.send('Page.captureScreenshot', {format:'webp', quality:92, captureBeyondViewport:false});
        await writeFile(join(target, id + '.webp'), Buffer.from(result.data, 'base64'));
        manifest[id] = {title: entries.find(([key]) => key === id)[1], links};
    }
    const shellTargets = (sidebar = false) => [
        ...(sidebar ? [
            ['chat', page.locator('.list-categories button').first()],
            ['resources', page.locator('.list-categories button').nth(1)],
        ] : []),
        ['settings', page.locator('.sidebar-footer-item')],
        ['experts', page.getByRole('button', {name:'管理专家',exact:true})],
        ['inspector', page.getByTestId('inspector-toggle')],
        ...resources.map(([id]) => [id, page.locator(`.resource-navigation a[href="/${id}"]`)]),
    ];
    async function home() {
        await page.goto(base.href, {waitUntil:'networkidle'});
        await page.locator('#chat-composer').waitFor();
    }
    await home();
    await snapshot('chat',shellTargets(true));
    await page.locator('.list-categories button').nth(1).click();
    await snapshot('resources',shellTargets(true));
    for (const [id] of resources) {
        await home();
        await page.locator('.list-categories button').nth(1).click();
        await page.locator(`.resource-navigation a[href="/${id}"]`).click();
        await page.waitForURL(url => url.searchParams.get('content') === '/' + id);
        await page.locator('.chat-shell [role="tabpanel"]:visible h1, .chat-shell [role="tabpanel"]:visible h2').first().waitFor();
        await page.waitForLoadState('networkidle');
        await snapshot(id,shellTargets());
    }
    await home();
    await page.getByRole('button',{name:'管理专家',exact:true}).click();
    await page.getByText('Code Reviewer', {exact:true}).first().waitFor();
    await snapshot('experts');
    await home();
    await page.getByTestId('inspector-toggle').click();
    await page.locator('#conversation-inspector-panel').waitFor();
    await snapshot('inspector',shellTargets().filter(([id])=>id!=='inspector'));
    await home();
    await page.locator('.sidebar-footer-item').click();
    await page.waitForURL(url => url.searchParams.get('content')?.startsWith('/settings'));
    await page.getByText('软件更新',{exact:true}).first().waitFor();
    await snapshot('settings',shellTargets());
    for (const [id, mode] of [['starting','starting'],['recovery','failed']]) {
        await page.goto('about:blank');
        await page.setContent(startupPageHtml(stringsFor('zh-Hans'), mode, mode === 'failed' ? '本地 Nola Host 已退出（演示）' : ''));
        await snapshot(id);
    }
    assert.deepEqual(errors,[]);
    await writeFile(join(target,'screens.js'), 'window.NolaDesktopScreens = ' + JSON.stringify(manifest) + ';\n');
    console.log(`Captured ${Object.keys(manifest).length} pages from the application and desktop startup renderer.`);
} finally {
    clearTimeout(timeout);
    await browser?.close();
    lines.close();
    host.stdin.end();
}
