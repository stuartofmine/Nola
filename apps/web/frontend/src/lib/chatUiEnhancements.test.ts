import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { apiErrorFromPayload } from './api.ts';
import { detectSlashCommandQuery, filterSlashCommands } from './slashCommands.ts';
import { extractMessageSources } from './messageSources.ts';
import { INSPECTOR_REGIONS, normalizeInspectorTab } from './inspectorTabs.ts';
import { parseMarkdown } from './markdown.ts';
import type { InlineNode } from './markdown.ts';

test('apiErrorFromPayload surfaces specific message when backend returns { error, message }', () => {
    const err = apiErrorFromPayload(403, {
        error: 'sensitive_workspace_path',
        message: 'Access to sensitive directory (.ssh) is blocked',
    });
    assert.equal(err.status, 403);
    assert.equal(err.code, 'sensitive_workspace_path');
    assert.equal(err.message, 'Access to sensitive directory (.ssh) is blocked');
});

test('slashCommands detects leading slash queries and filters commands', () => {
    assert.equal(detectSlashCommandQuery(''), null);
    assert.equal(detectSlashCommandQuery('hello /compact'), null);
    assert.equal(detectSlashCommandQuery('/compact extra'), null);
    assert.equal(detectSlashCommandQuery('/'), '');
    assert.equal(detectSlashCommandQuery('/co'), 'co');
    assert.equal(detectSlashCommandQuery('/CL'), 'cl');

    assert.deepEqual(
        filterSlashCommands('').map(c => c.command),
        ['/compact', '/clear'],
    );
    assert.deepEqual(
        filterSlashCommands('comp').map(c => c.command),
        ['/compact'],
    );
    assert.deepEqual(
        filterSlashCommands('cl').map(c => c.command),
        ['/clear'],
    );
    assert.deepEqual(filterSlashCommands('unknown'), []);
});

test('extractMessageSources extracts deduplicated HTTP(S) citations and rejects unsafe URLs', () => {
    const md = [
        'See [Rust Docs](https://doc.rust-lang.org/book/) and [1](https://doc.rust-lang.org/book/).',
        'Also check [来源](https://example.com/guide/intro-page) and https://news.ycombinator.com/item?id=1.',
        'Ignore image ![diagram](https://example.com/diagram.png) and code `https://ignored.example/in-code`.',
        '```ts\nconst url = "https://ignored.example/fenced";\n```',
        'Reject [bad](javascript:alert(1)) and [data](data:text/html,hi) and [file](file:///etc/passwd).',
    ].join('\n');

    const sources = extractMessageSources(md);
    assert.equal(sources.length, 3);
    assert.deepEqual(sources[0], {
        url: 'https://doc.rust-lang.org/book/',
        title: 'Rust Docs',
        host: 'doc.rust-lang.org',
    });
    assert.deepEqual(sources[1], {
        url: 'https://example.com/guide/intro-page',
        title: 'example.com · intro page',
        host: 'example.com',
    });
    assert.deepEqual(sources[2], {
        url: 'https://news.ycombinator.com/item?id=1',
        title: 'news.ycombinator.com · item',
        host: 'news.ycombinator.com',
    });
});

test('inspectorTabs exposes exactly 3 prototype regions and maps legacy tabs cleanly', () => {
    assert.deepEqual(
        INSPECTOR_REGIONS.map(r => r.id),
        ['tasks', 'artifacts', 'context'],
    );
    assert.equal(normalizeInspectorTab('tasks'), 'tasks');
    assert.equal(normalizeInspectorTab('browser'), 'context');
    assert.equal(normalizeInspectorTab('artifacts'), 'artifacts');
    assert.equal(normalizeInspectorTab('diff'), 'artifacts');
    assert.equal(normalizeInspectorTab('context'), 'context');
    assert.equal(normalizeInspectorTab('recall'), 'context');
    assert.equal(normalizeInspectorTab('data-sources'), 'context');
    assert.equal(normalizeInspectorTab('knowledge'), 'context');
    assert.equal(normalizeInspectorTab(undefined), 'tasks');
    assert.equal(normalizeInspectorTab('unknown'), 'tasks');
});

test('ExpertRoomManager omits bubble color picker and legacy Rooms tab', () => {
    const source = readFileSync(new URL('../components/ExpertRoomManager.svelte', import.meta.url), 'utf8');
    assert.equal(source.includes('ExpertBubbleColorPicker'), false);
    assert.equal(source.includes("activeTab === 'rooms'"), false);
    assert.equal(source.includes('role="tablist"'), false);
});

test('InspectorBrowserPdfPanel keeps browser section visible when native browser is connected (#67)', () => {
    const source = readFileSync(new URL('../components/InspectorBrowserPdfPanel.svelte', import.meta.url), 'utf8');
    assert.equal(source.includes("section === 'browser' && !browserState.nativeConnected"), false);
    assert.equal(source.includes("{#if section === 'browser'}"), true);
});

test('parseMarkdown converts <br> variants inside 8KB+ tables to br nodes while preserving inline code and escaping arbitrary HTML', () => {
    const rows: string[] = [];
    for (let i = 0; i < 45; i++) {
        rows.push(
            `| Row ${i} Line A<br>Line B | Variant ${i}<br/>Second line<br />Third line | Use \`<br>\` in code & <script>alert(${i})</script> | Detailed notes for row ${i} with extra padding to exceed eight kilobytes cleanly. |`,
        );
    }
    const md = [
        '# Large Table Regression Report',
        '',
        'Intro paragraph with inline break<br />and literal `<br>` code span.',
        '',
        '| Column A<br>Header | Column B<br/>Header | Code & HTML<br />Column | Notes |',
        '| --- | --- | --- | --- |',
        ...rows,
        '',
        'Closing summary with **bold<br>break** and `<br/>` literal.',
    ].join('\n');

    assert.ok(Buffer.byteLength(md, 'utf8') >= 8192, `expected >= 8KB markdown, got ${Buffer.byteLength(md, 'utf8')}`);

    const blocks = parseMarkdown(md);
    const tables = blocks.filter(b => b.kind === 'table');
    assert.equal(tables.length, 1);
    const table = tables[0];
    assert.equal(table.rows.length, 45);

    let brCount = 0;
    let codeBrCount = 0;
    let escapedScriptCount = 0;

    function walkInlines(nodes: InlineNode[]) {
        for (const node of nodes) {
            if (node.kind === 'br') {
                brCount++;
            } else if (node.kind === 'code') {
                if (node.text === '<br>') codeBrCount++;
            } else if (node.kind === 'text') {
                assert.equal(
                    /<br\s*\/?>/i.test(node.text),
                    false,
                    `unexpected literal <br> in text node: ${JSON.stringify(node.text)}`,
                );
                if (node.text.includes('<script>')) escapedScriptCount++;
            } else if ('children' in node) {
                walkInlines(node.children);
            }
        }
    }

    for (const headerCell of table.header) walkInlines(headerCell);
    for (const row of table.rows) {
        for (const cell of row) walkInlines(cell);
    }

    // 3 header <br> variants + 45 rows * (1 in col 0 + 2 in col 1) = 138 <br> nodes
    assert.equal(brCount, 3 + 45 * 3);
    assert.equal(codeBrCount, 45);
    assert.equal(escapedScriptCount, 45);

    // Also verify paragraph <br> and inline code outside tables
    const paragraphs = blocks.filter(b => b.kind === 'paragraph');
    assert.ok(paragraphs.length >= 2);
    let paraBrCount = 0;
    let paraCodeBrCount = 0;
    function walkParaInlines(nodes: InlineNode[]) {
        for (const node of nodes) {
            if (node.kind === 'br') paraBrCount++;
            else if (node.kind === 'code' && (node.text === '<br>' || node.text === '<br/>')) paraCodeBrCount++;
            else if (node.kind === 'text') {
                assert.equal(/<br\s*\/?>/i.test(node.text), false);
            } else if ('children' in node) {
                walkParaInlines(node.children);
            }
        }
    }
    for (const p of paragraphs) walkParaInlines(p.children);
    assert.equal(paraBrCount, 2);
    assert.equal(paraCodeBrCount, 2);
});

test('ChatMessageItem gates extractMessageSources on !isStreamingMessage and Chat flips streaming=false in onTurnCompleted', () => {
    const itemSource = readFileSync(
        new URL('../components/chat/ChatMessageItem.svelte', import.meta.url),
        'utf8',
    );
    assert.match(
        itemSource,
        /messageSources\s*=\s*\$derived\(\s*!isStreamingMessage\s*&&\s*msg\.role\s*===\s*'assistant'\s*&&\s*msg\.content\s*\?\s*extractMessageSources\(msg\.content\)\s*:\s*\[\]/,
    );

    const chatSource = readFileSync(new URL('../pages/Chat.svelte', import.meta.url), 'utf8');
    const onTurnCompletedBlocks = [...chatSource.matchAll(/onTurnCompleted:\s*\([^)]*\)\s*=>\s*\{[\s\S]*?\n\s{24}\},/g)];
    assert.ok(onTurnCompletedBlocks.length >= 2, 'expected both stream and reconnect onTurnCompleted handlers');
    for (const match of onTurnCompletedBlocks) {
        assert.ok(
            match[0].includes('streaming = false;'),
            `expected streaming = false in onTurnCompleted handler:\n${match[0]}`,
        );
    }
});
