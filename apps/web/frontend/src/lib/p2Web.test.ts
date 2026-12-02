import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { composerHeightFor } from './composerSize.ts';
import { inspectorUsesOverlay, trapFocusTarget } from './workspaceLayout.ts';
import { sourceKinds, sourcePayload } from './dataSources.ts';
import { builtin, restoredSkill } from './capabilities.ts';

test('composer height is clamped', () => {
    assert.equal(composerHeightFor(10), 44);
    assert.equal(composerHeightFor(100), 100);
    assert.equal(composerHeightFor(900), 220);
    assert.equal(composerHeightFor(NaN), 44);
});
test('inspector overlays up to 1080px', () => {
    assert.equal(inspectorUsesOverlay(761), true);
    assert.equal(inspectorUsesOverlay(1080), true);
    assert.equal(inspectorUsesOverlay(1081), false);
});
test('trapFocusTarget wraps focus', () => {
    const l = ['a', 'b', 'c'];
    assert.equal(trapFocusTarget(l, 'c', false), 'a');
    assert.equal(trapFocusTarget(l, 'a', true), 'c');
    assert.equal(trapFocusTarget(l, 'b', false), null);
    assert.equal(trapFocusTarget(l, null, false), 'a');
    assert.equal(trapFocusTarget([], null, false), null);
});

test('dataSources supports localFolder and directory kinds', () => {
    assert.ok(sourceKinds.includes('localFolder'));
    assert.ok(sourceKinds.includes('directory'));
    const folder = sourcePayload({
        name: 'Team Docs',
        kind: 'localFolder',
        location: '~/Documents/team',
        accessPolicy: 'conversationOptIn',
        maximumAgeMinutes: '60',
    });
    assert.equal(folder.kind, 'localFolder');
    const dir = sourcePayload({
        name: 'Agent Dir',
        kind: 'directory',
        location: '/tmp/project',
        accessPolicy: 'defaultEnabled',
        maximumAgeMinutes: '30',
    });
    assert.equal(dir.kind, 'directory');
});

test('capabilities builtin and restoredSkill recognize isBuiltIn and built-in', () => {
    assert.equal(builtin({ isBuiltIn: true }), true);
    assert.equal(builtin({ source: 'built-in' }), true);
    const restoredByFlag = restoredSkill({ isBuiltIn: true, content: 'edited', default_content: 'original' });
    assert.equal(restoredByFlag.content, 'original');
    const restoredBySource = restoredSkill({ source: 'built-in', content: 'edited', default_content: 'default' });
    assert.equal(restoredBySource.content, 'default');
});

test('ExpertRoomManager uses canonical Rust Core tool names', () => {
    const src = readFileSync(new URL('../components/ExpertRoomManager.svelte', import.meta.url), 'utf8');
    assert.ok(src.includes("'bash'"));
    assert.ok(src.includes("'git'"));
    assert.ok(src.includes("'skill_load'"));
    assert.equal(src.includes("'run_shell'"), false);
    assert.equal(src.includes("'git_diff'"), false);
    assert.equal(src.includes("'skill_invoke'"), false);
});

test('ModelConnections aborts in-flight discover fetch on cancel', () => {
    const src = readFileSync(new URL('../components/ModelConnections.svelte', import.meta.url), 'utf8');
    assert.ok(src.includes('discoveryController'));
    assert.ok(src.includes('signal: discoverAbort.signal'));
});

test('WorkspaceReview disables undo/redo when workspace is not a git repository', () => {
    const src = readFileSync(new URL('../pages/WorkspaceReview.svelte', import.meta.url), 'utf8');
    assert.ok(src.includes('!review?.isGitRepository'));
});
