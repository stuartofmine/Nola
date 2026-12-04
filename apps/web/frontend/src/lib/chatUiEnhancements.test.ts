import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { apiErrorFromPayload } from './api.ts';
import { detectSlashCommandQuery, filterSlashCommands } from './slashCommands.ts';
import { extractMessageSources } from './messageSources.ts';
import { INSPECTOR_REGIONS, normalizeInspectorTab } from './inspectorTabs.ts';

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
