import test from 'node:test';
import assert from 'node:assert/strict';
import { extractAvailableUpdate, updateBannerDismissKey } from './softwareUpdateBanner.ts';
import { resolveSettingsCategory } from './settingsCategories.ts';

test('extractAvailableUpdate returns banner info only when an update is available with a version', () => {
    assert.deepEqual(
        extractAvailableUpdate({
            status: 'available',
            release: { release_id: 'rel-2.1.0', version: '2.1.0', build: 210 },
        }),
        { version: '2.1.0', build: 210, releaseId: 'rel-2.1.0' },
    );
    assert.deepEqual(
        extractAvailableUpdate({
            status: 'update_available',
            release: { version: '2.2.0' },
        }),
        { version: '2.2.0', build: undefined, releaseId: undefined },
    );
    assert.equal(extractAvailableUpdate({ status: 'up_to_date', release: { version: '2.0.0' } }), null);
    assert.equal(extractAvailableUpdate({ status: 'disabled', release: null }), null);
    assert.equal(extractAvailableUpdate({ status: 'available', release: null }), null);
    assert.equal(extractAvailableUpdate(null), null);
});

test('updateBannerDismissKey prefers releaseId and falls back cleanly', () => {
    assert.equal(updateBannerDismissKey({ version: '2.1.0', build: 210, releaseId: 'rel-2.1.0' }), 'rel-2.1.0');
    assert.equal(updateBannerDismissKey({ version: '2.1.0', build: 210 }), '2.1.0+210');
    assert.equal(updateBannerDismissKey({ version: '2.1.0' }), '2.1.0');
});

test('resolveSettingsCategory routes updates section to general settings', () => {
    assert.equal(resolveSettingsCategory('updates'), 'general');
    assert.equal(resolveSettingsCategory('notifications'), 'general');
    assert.equal(resolveSettingsCategory('unknown'), null);
});
