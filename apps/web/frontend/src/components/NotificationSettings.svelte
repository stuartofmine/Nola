<script module lang="ts">
    import type { CoreNotificationPreferences } from '../lib/notifications';

    let cachedPrefs: CoreNotificationPreferences | null = null;
</script>

<script lang="ts">
    import RefreshButton from './RefreshButton.svelte';
    import { onMount } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { onCoreChange } from '../lib/changes';
    import { browserNotifications, notificationPreferenceKey } from '../lib/browserNotifications';
    import {
        fetchCoreNotificationPreferences,
        patchCoreNotificationPreferences,
    } from '../lib/notifications';
    let status = $state(browserNotifications.snapshot());
    let prefs = $state<CoreNotificationPreferences | null>(cachedPrefs);
    let busy = $state(false), prefsLoading = $state(false), prefsSaving = $state(false), error = $state('');
    let tested = $state(false);
    let disposed = false;
    let invalidRate = $state(false);
    async function loadPrefs() {
        if (prefsLoading || prefsSaving) return;
        prefsLoading = true;
        try {
            const loaded = await fetchCoreNotificationPreferences();
            if (!disposed && !prefsSaving) {
                prefs = loaded;
                cachedPrefs = loaded;
            }
        } catch { /* Optional when offline or unauthenticated. */ }
        finally { if (!disposed) prefsLoading = false; }
    }
    onCoreChange(['notifications'], loadPrefs, () => prefsLoading || prefsSaving);
    async function updatePrefs(patch: Record<string, unknown>) {
        if (prefsSaving) return;
        prefsSaving = true;
        error = '';
        try {
            const updated = await patchCoreNotificationPreferences(patch);
            if (!disposed) {
                prefs = updated;
                cachedPrefs = updated;
            }
        } catch {
            if (!disposed) error = 'settings.notifications.failed';
        } finally {
            if (!disposed) prefsSaving = false;
        }
    }
    async function saveRate(input: HTMLInputElement, key: 'cooldown_secs' | 'max_alerts_per_minute') {
        if (!prefs || prefsSaving) return;
        const value = input.valueAsNumber;
        if (!input.reportValidity() || !Number.isInteger(value)) {
            input.value = String(prefs[key]);
            invalidRate = true;
            return;
        }
        invalidRate = false;
        if (value !== prefs[key]) await updatePrefs({ [key]: value });
        if (!disposed) input.value = String(prefs[key]);
    }
    function refresh() {
        if (disposed) return;
        const next = browserNotifications.snapshot();
        if (next.permission !== status.permission || next.enabled !== status.enabled) {
            error = ''; tested = false;
        }
        status = next;
    }
    async function change(event: Event) {
        if (busy) return;
        const toggle = event.currentTarget as HTMLInputElement;
        const requested = toggle.checked;
        busy = true; error = ''; tested = false;
        try {
            const allowed = await browserNotifications.setEnabled(requested);
            if (disposed) return;
            refresh();
            if (requested && !allowed && status.permission === 'default') error = 'settings.notifications.dismissed';
        } catch { if (!disposed) { refresh(); error = 'settings.notifications.failed'; } }
        finally {
            if (!disposed) {
                toggle.checked = status.enabled;
                busy = false;
            }
        }
    }
    function test() {
        error = ''; tested = false;
        try {
            browserNotifications.test(t($locale, 'settings.notifications.testTitle'), t($locale, 'settings.notifications.testBody'));
            tested = true;
        } catch { refresh(); error = 'settings.notifications.failed'; }
    }
    onMount(() => {
        refresh();
        void loadPrefs();
        let permission: PermissionStatus | undefined;
        navigator.permissions?.query({name: 'notifications'}).then(result => {
            if (disposed) return;
            permission = result;
            result.addEventListener('change', refresh);
            refresh();
        }).catch(() => {});
        return () => { disposed = true; permission?.removeEventListener('change', refresh); };
    });
</script>
<svelte:window onfocus={refresh} onstorage={event => { if (event.key === notificationPreferenceKey || event.key === null) refresh(); }} />
<svelte:document onvisibilitychange={refresh} />
<section class="card preferences-card" aria-busy={busy}>
    <div class="card-head">
        <h2>{t($locale, 'settings.category.notifications')}</h2>
        <RefreshButton loading={prefsLoading} disabled={busy || prefsSaving} refresh={() => { refresh(); void loadPrefs(); }} />
    </div>
    <p>{t($locale, 'settings.notifications.summary')}</p>
    <label>
        <span>{t($locale, 'settings.notifications.enable')}</span>
        <input type="checkbox" role="switch" checked={status.enabled} onchange={change} disabled={busy || (!status.enabled && (!status.supported || status.permission === 'denied'))} />
    </label>
    <p role="status" data-permission={status.permission}>{t($locale, `settings.notifications.${status.permission}`)}{#if status.permission === 'denied'}<br />{t($locale, 'settings.notifications.deniedHint')}{/if}</p>
    {#if error}<p role="alert" class="error">{t($locale, error)}</p>{/if}
    {#if status.permission === 'granted'}<div class="actions"><button type="button" disabled={busy} onclick={test}>{t($locale, 'settings.notifications.test')}</button>{#if tested}<span role="status">{t($locale, 'settings.notifications.testSent')}</span>{/if}</div>{/if}
    <details><summary class="disclosure-toggle">{t($locale, 'settings.notifications.details')}</summary><p class="muted">{t($locale, 'settings.notifications.scope')}</p></details>
</section>
{#if prefs}
    <section class="card preferences-card" aria-busy={prefsSaving}>
        <h2>{t($locale, 'settings.notifications.corePolicyTitle')}</h2>
        <p>{t($locale, 'settings.notifications.corePolicyHint')}</p>
        <label>
            <span>{t($locale, 'settings.notifications.masterEnabled')}</span>
            <input type="checkbox" role="switch" checked={prefs.enabled} disabled={prefsSaving} onchange={e => void updatePrefs({ enabled: e.currentTarget.checked })} />
        </label>
        <label>
            <span>{t($locale, 'settings.notifications.prefCritical')}</span>
            <input type="checkbox" role="switch" checked={prefs.tiers.critical} disabled={prefsSaving || !prefs.enabled}
                onchange={e => void updatePrefs({ tiers: { critical: e.currentTarget.checked } })} />
        </label>
        <label>
            <span>{t($locale, 'settings.notifications.prefActionable')}</span>
            <input type="checkbox" role="switch" checked={prefs.tiers.actionable} disabled={prefsSaving || !prefs.enabled}
                onchange={e => void updatePrefs({ tiers: { actionable: e.currentTarget.checked } })} />
        </label>
        <label>
            <span>{t($locale, 'settings.notifications.prefDigest')}</span>
            <input type="checkbox" role="switch" checked={prefs.tiers.digest} disabled={prefsSaving || !prefs.enabled}
                onchange={e => void updatePrefs({ tiers: { digest: e.currentTarget.checked } })} />
        </label>
        <label>
            <span>{t($locale, 'settings.notifications.quietHours')}</span>
            <input type="checkbox" role="switch" checked={prefs.quiet_hours.enabled} disabled={prefsSaving || !prefs.enabled}
                onchange={e => void updatePrefs({ quiet_hours: { enabled: e.currentTarget.checked } })} />
        </label>
        <p>{t($locale, 'settings.notifications.quietHint')}</p>
        {#if prefs.quiet_hours.enabled}
            <label>
                <span>{t($locale, 'settings.notifications.quietStart')}</span>
                <select value={String(prefs.quiet_hours.start_hour)} disabled={prefsSaving || !prefs.enabled}
                    onchange={e => void updatePrefs({ quiet_hours: { start_hour: Number(e.currentTarget.value) } })}>
                    {#each Array.from({ length: 24 }, (_, h) => h) as hour (hour)}<option value={String(hour)}>{String(hour).padStart(2, '0')}:00</option>{/each}
                </select>
            </label>
            <label>
                <span>{t($locale, 'settings.notifications.quietEnd')}</span>
                <select value={String(prefs.quiet_hours.end_hour)} disabled={prefsSaving || !prefs.enabled}
                    onchange={e => void updatePrefs({ quiet_hours: { end_hour: Number(e.currentTarget.value) } })}>
                    {#each Array.from({ length: 24 }, (_, h) => h) as hour (hour)}<option value={String(hour)}>{String(hour).padStart(2, '0')}:00</option>{/each}
                </select>
            </label>
        {/if}
        <label>
            <span>{t($locale, 'settings.notifications.cooldownSecs')}</span>
            <input type="number" min="10" max="3600" step="1" required value={prefs.cooldown_secs} disabled={prefsSaving || !prefs.enabled}
                onchange={e => void saveRate(e.currentTarget, 'cooldown_secs')} />
        </label>
        <label>
            <span>{t($locale, 'settings.notifications.maxPerMinute')}</span>
            <input type="number" min="1" max="20" step="1" required value={prefs.max_alerts_per_minute} disabled={prefsSaving || !prefs.enabled}
                onchange={e => void saveRate(e.currentTarget, 'max_alerts_per_minute')} />
        </label>
        {#if invalidRate}<p role="alert" class="error">{t($locale, 'settings.notifications.invalidRate')}</p>{/if}
    </section>
{/if}
