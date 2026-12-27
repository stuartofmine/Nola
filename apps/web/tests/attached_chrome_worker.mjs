// SPDX-License-Identifier: AGPL-3.0-only
// Real Chromium extension runner for the Rust attached-browser E2E.
// Replace only Native Messaging transport, keeping the user's Chrome profile isolated.
import { chromium } from '../../windows/node_modules/playwright/index.mjs';
import { cp, readFile, writeFile } from 'node:fs/promises';
import { createInterface } from 'node:readline';
import { join } from 'node:path';

const root = process.argv[2];
const extension = join(root, 'extension');
await cp(new URL('../native_browser/extension/', import.meta.url), extension, { recursive: true });
const manifestPath = join(extension, 'manifest.json');
const manifest = JSON.parse(await readFile(manifestPath, 'utf8'));
manifest.permissions = manifest.permissions.filter(name => name !== 'nativeMessaging');
await writeFile(manifestPath, JSON.stringify(manifest));
const context = await chromium.launchPersistentContext(join(root, 'profile'), {
    channel: 'chromium',
    headless: true,
    args: [`--disable-extensions-except=${extension}`, `--load-extension=${extension}`],
});
try {
    const worker = context.serviceWorkers()[0] ??
        await context.waitForEvent('serviceworker', { timeout: 15000 });
    console.log('ready');
    for await (const line of createInterface({ input: process.stdin })) {
        const command = JSON.parse(line);
        try {
            const result = await worker.evaluate(cmd => executeOrderedCommand(cmd), command);
            console.log(JSON.stringify(result));
        } catch (error) {
            console.log(JSON.stringify({ ok: false, error: String(error) }));
        }
    }
} finally {
    await context.close();
}
