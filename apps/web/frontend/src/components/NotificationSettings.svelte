<script module lang="ts">
    import type { CoreNotificationPreferences } from '../lib/notifications';

    let cachedPrefs: CoreNotificationPreferences | null = null;
</script>

<script lang="ts">
    import { onMount } from 'svelte';
    import { locale, t } from '../lib/i18n';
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
            if (!disposed) {
                prefs = loaded;
                cachedPrefs = loaded;
            }
        } catch { /* Optional when offline or unauthenticated. */ }
        finally { if (!disposed) prefsLoading = false; }
    }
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
<section class="card" aria-busy={busy || prefsSaving || (prefsLoading && !prefs)}>
    <h2>{t($locale, 'settings.category.notifications')}</h2>
    <p class="muted">{t($locale, 'settings.notifications.summary')}</p>
    <div class="notification-status-callout" data-permission={status.permission}>
        <span class="notification-status-icon" aria-hidden="true">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                <path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9" />
                <path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" />
            </svg>
        </span>
        <div class="notification-status-copy">
            <p role="status">{t($locale, `settings.notifications.${status.permission}`)}</p>
            {#if status.permission === 'denied'}<p class="muted">{t($locale, 'settings.notifications.deniedHint')}</p>{/if}
        </div>
    </div>
    {#if error}<p role="alert" class="error">{t($locale, error)}</p>{/if}
    <label><input type="checkbox" role="switch" checked={status.enabled} onchange={change} disabled={busy || (!status.enabled && (!status.supported || status.permission === 'denied'))} />{t($locale, 'settings.notifications.enable')}</label>
    <div class="actions"><button type="button" disabled={busy || prefsLoading || prefsSaving} onclick={() => { refresh(); void loadPrefs(); }}>{t($locale, 'models.reload')}</button><button type="button" disabled={busy || status.permission !== 'granted'} onclick={test}>{t($locale, 'settings.notifications.test')}</button></div>
    {#if tested}<p role="status">{t($locale, 'settings.notifications.testSent')}</p>{/if}

    {#if prefs}
        <div class="core-policy">
            <h3>{t($locale, 'settings.notifications.corePolicyTitle')}</h3>
            <p class="muted">{t($locale, 'settings.notifications.corePolicyHint')}</p>
            <label>
                <input
                    type="checkbox"
                    role="switch"
                    checked={prefs.enabled}
                    disabled={prefsSaving}
                    onchange={e => void updatePrefs({ enabled: e.currentTarget.checked })}
                />
                {t($locale, 'settings.notifications.masterEnabled')}
            </label>
            <label>
                <input
                    type="checkbox"
                    role="switch"
                    checked={prefs.tiers.critical}
                    disabled={prefsSaving || !prefs.enabled}
                    onchange={e => void updatePrefs({ tiers: { critical: e.currentTarget.checked } })}
                />
                {t($locale, 'settings.notifications.prefCritical')}
            </label>
            <label>
                <input
                    type="checkbox"
                    role="switch"
                    checked={prefs.tiers.actionable}
                    disabled={prefsSaving || !prefs.enabled}
                    onchange={e => void updatePrefs({ tiers: { actionable: e.currentTarget.checked } })}
                />
                {t($locale, 'settings.notifications.prefActionable')}
            </label>
            <label>
                <input
                    type="checkbox"
                    role="switch"
                    checked={prefs.tiers.digest}
                    disabled={prefsSaving || !prefs.enabled}
                    onchange={e => void updatePrefs({ tiers: { digest: e.currentTarget.checked } })}
                />
                {t($locale, 'settings.notifications.prefDigest')}
            </label>
            <label>
                <input
                    type="checkbox"
                    role="switch"
                    checked={prefs.quiet_hours.enabled}
                    disabled={prefsSaving || !prefs.enabled}
                    onchange={e => void updatePrefs({ quiet_hours: { enabled: e.currentTarget.checked } })}
                />
                {t($locale, 'settings.notifications.quietHours')} ({String(prefs.quiet_hours.start_hour).padStart(2, '0')}:00–{String(prefs.quiet_hours.end_hour).padStart(2, '0')}:00)
            </label>
            {#if prefs.quiet_hours.enabled}
            <div class="rate-grid">
                    <label class="num-field">
                        <span>{t($locale, 'settings.notifications.quietStart')}</span>
                        <select
                            value={String(prefs.quiet_hours.start_hour)}
                            disabled={prefsSaving || !prefs.enabled}
                            onchange={e => void updatePrefs({ quiet_hours: { start_hour: Number(e.currentTarget.value) } })}
                        >
                            {#each Array.from({ length: 24 }, (_, h) => h) as hour (hour)}
                                <option value={String(hour)}>{String(hour).padStart(2, '0')}:00</option>
                            {/each}
                        </select>
                    </label>
                    <label class="num-field">
                        <span>{t($locale, 'settings.notifications.quietEnd')}</span>
                        <select
                            value={String(prefs.quiet_hours.end_hour)}
                            disabled={prefsSaving || !prefs.enabled}
                            onchange={e => void updatePrefs({ quiet_hours: { end_hour: Number(e.currentTarget.value) } })}
                        >
                            {#each Array.from({ length: 24 }, (_, h) => h) as hour (hour)}
                                <option value={String(hour)}>{String(hour).padStart(2, '0')}:00</option>
                            {/each}
                        </select>
                    </label>
                </div>
            {/if}
            {#if invalidRate}<p role="alert" class="error">{t($locale, 'settings.notifications.invalidRate')}</p>{/if}
            <div class="rate-grid">
                <label class="num-field">
                    <span>{t($locale, 'settings.notifications.cooldownSecs')}</span>
                    <input
                        type="number"
                        min="10"
                        max="3600"
                        value={prefs.cooldown_secs}
                        disabled={prefsSaving || !prefs.enabled}
                        required
                        step="1"
                        onchange={e => void saveRate(e.currentTarget, 'cooldown_secs')}
                    />
                </label>
                <label class="num-field">
                    <span>{t($locale, 'settings.notifications.maxPerMinute')}</span>
                    <input
                        type="number"
                        min="1"
                        max="20"
                        value={prefs.max_alerts_per_minute}
                        disabled={prefsSaving || !prefs.enabled}
                        required
                        step="1"
                        onchange={e => void saveRate(e.currentTarget, 'max_alerts_per_minute')}
                    />
                </label>
            </div>
        </div>
    {/if}

    <details><summary class="disclosure-toggle">{t($locale, 'settings.notifications.details')}</summary><p class="muted">{t($locale, 'settings.notifications.scope')}</p></details>
</section>
<style>
    section{display:grid;gap:14px}h2,h3,p{margin:0}h3{font-size:.9375rem}label:not(.num-field){display:flex;flex-direction:row-reverse;justify-content:space-between;gap:12px;align-items:center;min-height:38px;cursor:pointer}input[type="checkbox"]{width:auto;flex-shrink:0}.actions{display:flex;flex-wrap:wrap;gap:8px}
    .notification-status-callout{display:flex;align-items:center;gap:12px;padding:12px 14px;border-radius:10px;background:color-mix(in srgb, var(--content) 3.5%, transparent);border:1px solid var(--hairline)}
    .notification-status-icon{display:grid;place-items:center;flex:none;width:34px;height:34px;border-radius:9px;background:color-mix(in srgb, var(--content) 6%, transparent);color:var(--content)}
    .notification-status-copy{display:grid;gap:2px;min-width:0}
    .notification-status-copy [role="status"]{font-size:0.84rem;font-weight:500;color:var(--content)}
    .actions button:disabled{opacity:0.58;color:var(--content-muted, var(--muted));background:var(--control-bg);border-color:var(--border)}
    .core-policy{display:grid;gap:10px;padding-top:12px;border-top:1px solid var(--border)}
    .rate-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:10px}
    label.num-field{display:grid;gap:4px;align-items:stretch;font-size:.8125rem;color:var(--muted)}
    label.num-field input,label.num-field select{width:100%}
</style>
