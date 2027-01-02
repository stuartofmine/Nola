<script module lang="ts">
    import type { CoreNotificationPreferences } from '../lib/notifications';

    let cachedPrefs: CoreNotificationPreferences | null = null;
</script>

<script lang="ts">
    import { onMount } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { onCoreChange } from '../lib/changes';
    import { browserNotifications, notificationPreferenceKey } from '../lib/browserNotifications';
    import { fetchCoreNotificationPreferences, patchCoreNotificationPreferences } from '../lib/notifications';

    const kinds = [['critical', 'needs'], ['actionable', 'results'], ['digest', 'finished']] as const;
    const hours = Array.from({ length: 24 }, (_, hour) => hour);
    let device = $state(browserNotifications.snapshot());
    let prefs = $state<CoreNotificationPreferences | null>(cachedPrefs);
    let asking = $state(false), saving = $state(false), tested = $state(false), deviceError = $state(''), saveError = $state(false);
    let disposed = false;

    async function load() {
        try {
            const loaded = await fetchCoreNotificationPreferences();
            if (!disposed && !saving) prefs = cachedPrefs = loaded;
        } catch { /* Optional when offline or unauthenticated. */ }
    }
    onCoreChange(['notifications'], load, () => saving);
    async function save(control: HTMLInputElement | HTMLSelectElement, patch: Record<string, unknown>) {
        saving = true; saveError = false;
        try {
            const saved = await patchCoreNotificationPreferences(patch);
            if (!disposed) prefs = cachedPrefs = saved;
        } catch {
            saveError = true;
            if (control instanceof HTMLInputElement) control.checked = !control.checked;
            else void load();
        } finally { saving = false; }
    }
    function refreshDevice() {
        if (disposed) return;
        const next = browserNotifications.snapshot();
        if (next.permission !== device.permission || next.enabled !== device.enabled) { deviceError = ''; tested = false; }
        device = next;
    }
    async function changeDevice(toggle: HTMLInputElement) {
        const requested = toggle.checked;
        asking = true; deviceError = ''; tested = false;
        try {
            const allowed = await browserNotifications.setEnabled(requested);
            refreshDevice();
            if (requested && !allowed && device.permission === 'default') deviceError = 'settings.notifications.dismissed';
        } catch { refreshDevice(); deviceError = 'settings.notifications.failed'; }
        toggle.checked = device.enabled;
        asking = false;
    }
    function test() {
        deviceError = ''; tested = false;
        try {
            browserNotifications.test(t($locale, 'settings.notifications.testTitle'), t($locale, 'settings.notifications.testBody'));
            tested = true;
        } catch { refreshDevice(); deviceError = 'settings.notifications.failed'; }
    }
    onMount(() => {
        refreshDevice();
        void load();
        let permission: PermissionStatus | undefined;
        navigator.permissions?.query({ name: 'notifications' }).then(result => {
            if (disposed) return;
            permission = result;
            result.addEventListener('change', refreshDevice);
        }).catch(() => {});
        return () => { disposed = true; permission?.removeEventListener('change', refreshDevice); };
    });
</script>

<svelte:window onfocus={refreshDevice} onstorage={event => { if (event.key === notificationPreferenceKey || event.key === null) refreshDevice(); }} />
<svelte:document onvisibilitychange={refreshDevice} />
<section class="card preferences-card" aria-busy={asking}>
    <label>
        <span>{t($locale, 'notice.device')}</span>
        <input type="checkbox" role="switch" checked={device.enabled} onchange={e => void changeDevice(e.currentTarget)}
            disabled={asking || (!device.enabled && (!device.supported || device.permission === 'denied'))} />
    </label>
    {#if device.permission === 'denied'}
        <p role="status">{t($locale, 'settings.notifications.denied')}<br />{t($locale, 'settings.notifications.deniedHint')}</p>
    {:else}
        <p>{t($locale, device.supported ? 'notice.deviceHint' : 'settings.notifications.unsupported')}</p>
    {/if}
    {#if deviceError}<p role="alert" class="error">{t($locale, deviceError)}</p>{/if}
    {#if device.enabled && device.permission === 'granted'}
        <div class="actions">
            <button type="button" disabled={asking} onclick={test}>{t($locale, 'settings.notifications.test')}</button>
            {#if tested}<span role="status">{t($locale, 'settings.notifications.testSent')}</span>{/if}
        </div>
    {/if}
</section>
{#if prefs}
    <section class="card preferences-card" aria-busy={saving}>
        <h2>{t($locale, 'notice.when')}</h2>
        {#each kinds as [tier, name] (tier)}
            <label>
                <span>{t($locale, `notice.${name}`)}</span>
                <input type="checkbox" role="switch" checked={prefs.tiers[tier]} disabled={saving} aria-describedby="notice-{name}"
                    onchange={e => void save(e.currentTarget, { tiers: { [tier]: e.currentTarget.checked } })} />
            </label>
            <p id="notice-{name}">{t($locale, `notice.${name}Hint`)}</p>
        {/each}
    </section>
    <p class="muted group-hint">{t($locale, 'notice.listHint')}</p>
    <section class="card preferences-card" aria-busy={saving}>
        <label>
            <span>{t($locale, 'notice.quiet')}</span>
            <input type="checkbox" role="switch" checked={prefs.quiet_hours.enabled} disabled={saving} aria-describedby="notice-quiet"
                onchange={e => void save(e.currentTarget, { quiet_hours: { enabled: e.currentTarget.checked } })} />
        </label>
        <p id="notice-quiet">{t($locale, 'notice.quietHint')}</p>
        {#if prefs.quiet_hours.enabled}
            {#each [['start_hour', 'quietFrom'], ['end_hour', 'quietTo']] as const as [field, name] (field)}
                <label>
                    <span>{t($locale, `notice.${name}`)}</span>
                    <select value={String(prefs.quiet_hours[field])} disabled={saving}
                        onchange={e => void save(e.currentTarget, { quiet_hours: { [field]: Number(e.currentTarget.value) } })}>
                        {#each hours as hour (hour)}<option value={String(hour)}>{String(hour).padStart(2, '0')}:00</option>{/each}
                    </select>
                </label>
            {/each}
        {/if}
    </section>
{/if}
{#if saveError}<p role="alert" class="error">{t($locale, 'notice.failed')}</p>{/if}

<style>
    .group-hint { margin: -6px 16px 0; font-size: var(--text-panel); }
</style>
