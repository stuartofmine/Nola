// SPDX-License-Identifier: AGPL-3.0-only
// Every open page keeps one long poll on the change feed, so Playwright's own
// "networkidle" never happens. Idle here means nothing else is in flight.
const QUIET_MS = 500;
const FEED_PATH = '/api/changes';

export function ignoreChangeFeedWhenIdle(page) {
    const pending = new Map();
    let quietSince = Date.now();
    const settle = request => { if (pending.delete(request)) quietSince = Date.now(); };
    page.on('request', request => {
        if (new URL(request.url()).pathname === FEED_PATH) return;
        pending.set(request, Date.now());
        quietSince = Date.now();
    });
    page.on('requestfinished', settle);
    page.on('requestfailed', settle);
    // The page being left does not always report its own requests as ended.
    page.on('framenavigated', frame => { if (frame === page.mainFrame()) pending.clear(); });

    async function idle(timeout) {
        const deadline = Date.now() + timeout;
        while (pending.size || Date.now() - quietSince < QUIET_MS) {
            if (Date.now() > deadline) {
                throw new Error('Page still loading: ' + [...pending].map(([r, at]) => `${r.method()} ${r.url()} (${Date.now() - at} ms)`).join(', '));
            }
            await new Promise(resolve => setTimeout(resolve, 50));
        }
    }
    for (const name of ['goto', 'reload']) {
        const navigate = page[name].bind(page);
        page[name] = async (...args) => {
            const options = args.at(-1);
            if (options?.waitUntil !== 'networkidle') return navigate(...args);
            const response = await navigate(...args.slice(0, -1), { ...options, waitUntil: 'load' });
            await idle(options.timeout ?? 15_000);
            return response;
        };
    }
    return page;
}

// The finished turn folds its reasoning and tools behind one button.
export const processToggle = scope => scope.locator('.process-disclosure .process-trigger[aria-expanded]');

/** Rows of a finished turn, with the payloads a reader sees after opening each card. */
export async function readToolTrace(turn) {
    const cards = turn.locator('details.tool-card');
    const rows = [];
    await cards.first().waitFor({ state: 'visible' });
    for (const card of await cards.all()) {
        const wasOpen = await card.evaluate(el => el.open);
        if (!wasOpen) await card.locator('> summary').click();
        const row = await card.evaluate(el => ({ id: el.dataset.callId, status: el.dataset.status, name: el.dataset.toolName }));
        await card.locator('.tool-detail-section').waitFor({ state: 'visible' });
        const panes = card.locator('.tool-switch');
        if (await panes.count()) {
            for (const pane of await panes.all()) {
                await pane.click();
                row[await pane.getAttribute('data-pane')] = await card.locator('.tool-detail-section pre').innerText();
            }
        } else row.only = await card.locator('.tool-detail-section pre').innerText();
        if (!wasOpen) await card.locator('> summary').click();
        rows.push(row);
    }
    return rows;
}
