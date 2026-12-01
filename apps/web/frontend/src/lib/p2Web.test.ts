import test from 'node:test';
import assert from 'node:assert/strict';
import { composerHeightFor } from './composerSize.ts';
import { inspectorUsesOverlay, trapFocusTarget } from './workspaceLayout.ts';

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
