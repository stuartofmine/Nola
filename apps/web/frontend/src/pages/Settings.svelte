<script lang="ts">
    import { appearance } from '../lib/appearance';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { workspaceElements } from '../lib/workspacePageLocation';
    const pageElements = workspaceElements();
    import DesktopSettings from '../components/DesktopSettings.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import SoftwareUpdateSettings from '../components/SoftwareUpdateSettings.svelte';
    import LanguagePreference from '../components/LanguagePreference.svelte';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    const pageLocation = workspacePageLocation();
    const hostedInWorkspace = Boolean(pageLocation.key);
    $effect(() => { if (pageLocation.active()) untrack(resize); });
    import { onMount, untrack, tick } from 'svelte';
    import { settingsCategories as categories, resolveSettingsCategory, type SettingsCategory as Category } from '../lib/settingsCategories';
    import { api as unscopedApi, errorMessage } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { latestRequest } from '../lib/latestRequest';
    import { settingsSession, logoutConfirmed } from '../lib/settingsSession';
    import { visibleTabScrollLeft } from '../lib/settingsTabVisibility.ts';
    import type { SettingsSession } from '../lib/settingsSession';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import PermissionsAndDataSettings from '../components/PermissionsAndDataSettings.svelte';
    import MessagingSettings from '../components/MessagingSettings.svelte';
    import HostDiagnostics from '../components/HostDiagnostics.svelte';
    import ProviderSettings from '../components/ProviderSettings.svelte';
    import NotificationSettings from '../components/NotificationSettings.svelte';
    import { readWebPreferences, writeWebPreferences, type SendShortcutMode } from '../lib/webPreferences';
    import type { V2ReasoningEffort } from '../lib/v2Chat';
    const BASE_AUTO_COMPACT_OPTIONS = [50, 60, 70, 75, 80, 85, 90, 92] as const;
    let webPrefs = $state(readWebPreferences());
    let agentPrefError = $state('');
    const autoCompactOptions = $derived(
        (BASE_AUTO_COMPACT_OPTIONS as readonly number[]).includes(webPrefs.autoCompactTriggerPercent)
            ? [...BASE_AUTO_COMPACT_OPTIONS]
            : [...BASE_AUTO_COMPACT_OPTIONS, webPrefs.autoCompactTriggerPercent].sort((a, b) => a - b)
    );
    function updateWebPref<K extends keyof typeof webPrefs>(key: K, value: (typeof webPrefs)[K]) {
        const previous = webPrefs[key];
        webPrefs = writeWebPreferences({ [key]: value });
        if (key === 'autoCompactTriggerPercent' && typeof value === 'number') {
            agentPrefError = '';
            void api('/api/settings/compaction', {
                method: 'PATCH',
                body: JSON.stringify({ autoCompactTriggerPercent: value }),
            }).catch((cause) => {
                if (disposed) return;
                webPrefs = writeWebPreferences({ autoCompactTriggerPercent: previous as number });
                agentPrefError = errorMessage(cause) || t($locale, 'models.reloadFailed');
            });
        }
    }
    let confirmation: ConfirmationDialog;
    let session = $state<SettingsSession>();
    let loading = $state(false), busy = $state(false);
    let error = $state('');
    let disposed = false;
    const categoryIcons = {
        general: 'settings', providers: 'models', agent: 'person',
        permissions: 'review', connections: 'folder', diagnostics: 'overview',
    } as const satisfies Record<Category, string>;
    let selected = $state<Category>('general');
    let narrow = $state(window.innerWidth <= 760);
    let overview = $state(!resolveSettingsCategory(pageLocation.read().searchParams.get('section')));
    const showMobileOverview = $derived(narrow && overview);
    let visited = $state<Set<Category>>(new Set(['general']));
    function select(category: Category) {
        selected = category; overview = false;
        visited = new Set([...visited, category]);
        const url = pageLocation.read();
        url.searchParams.set('section', category);
        pageLocation.replace(url);
        revealTab(category);
    }
    function showOverview() {
        if (narrow && !pageLocation.key && history.state?.nolaSettingsSection) {
            history.back();
            return;
        }
        overview = true;
        const url = pageLocation.read(); url.searchParams.delete('section'); pageLocation.replace(url);
    }
    function openCategory(event: MouseEvent, category: Category) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        if (narrow && overview && !pageLocation.key) {
            history.pushState({...history.state, nolaSettingsSection: true}, '', (event.currentTarget as HTMLAnchorElement).href);
        }
        select(category);
    }
    function restoreSection() {
        if (pageLocation.key || location.pathname !== '/settings') return;
        const category = resolveSettingsCategory(pageLocation.read().searchParams.get('section'));
        if (category) select(category);
        else overview = true;
    }
    function revealTab(category: Category) {
        if (!pageLocation.active() || !narrow) return;
        requestAnimationFrame(() => {
            if (!pageLocation.active() || disposed) return;
            const rail = pageElements.query<HTMLElement>('.settings-sidebar [role="tablist"]');
            const tab = pageElements.element(`settings-tab-${category}`);
            if (!rail || !tab) return;
            const railBounds = rail.getBoundingClientRect();
            const tabBounds = tab.getBoundingClientRect();
            rail.scrollLeft = visibleTabScrollLeft(rail.scrollLeft, railBounds.left, railBounds.right, tabBounds.left, tabBounds.right);
        });
    }
    function resize() {
        if (!pageLocation.active() || disposed) return;
        narrow = window.innerWidth <= 760;
        revealTab(selected);
    }
    function navigate(event: KeyboardEvent, category: Category) {
        const index = categories.indexOf(category);
        let next: number;
        if (event.key === 'Home') next = 0;
        else if (event.key === 'End') next = categories.length - 1;
        else if (event.key === 'ArrowDown' || event.key === 'ArrowRight') next = (index + 1) % categories.length;
        else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') next = (index + categories.length - 1) % categories.length;
        else return;
        event.preventDefault(); select(categories[next]);
        pageElements.element(`settings-tab-${categories[next]}`)?.focus();
    }
    const reads = latestRequest<SettingsSession>();
    async function load() {
        if (busy || disposed) return;
        loading = true; error = '';
        try {
            const result = await reads.run(async signal => settingsSession(await api('/api/web/session', { signal })));
            if (result && !disposed) session = result;
        } catch { if (!disposed) error = 'settings.sessionError'; }
        finally { if (!disposed) loading = false; }
    }
    onMount(() => {
        narrow = window.innerWidth <= 760;
        const currentUrl = pageLocation.read();
        const section = currentUrl.searchParams.get('section') || currentUrl.hash.replace(/^#/, '') || null;
        const destination = resolveSettingsCategory(section);
        if (destination) select(destination);
        if (section === 'notifications' || section === 'updates') void tick().then(() => {
            if (!disposed && pageLocation.active()) pageElements.element(section === 'updates' ? 'settings-updates' : 'settings-notifications')?.scrollIntoView({block: 'start'});
        });
        void load();
        void api<{ autoCompactTriggerPercent?: number }>('/api/settings/compaction')
            .then(res => {
                if (disposed) return;
                const pct = res?.autoCompactTriggerPercent;
                if (typeof pct === 'number' && Number.isFinite(pct) && pct >= 50 && pct <= 92) {
                    webPrefs = writeWebPreferences({ autoCompactTriggerPercent: Math.round(pct) });
                }
            })
            .catch(() => {});
        return () => { disposed = true; reads.cancel(); };
    });
    async function logout() {
        if (busy || !session?.sessionAuthenticated) return;
        busy = true;
        const approved = await confirmation.ask({ title: t($locale, 'settings.logoutTitle'), description: t($locale, 'settings.logoutBody'), confirmLabel: t($locale, 'settings.logout'), destructive: true });
        if (!approved || disposed) { busy = false; return; }
        reads.cancel(); error = '';
        try {
            const result = await api('/api/web/logout', { method: 'POST', body: '{}' });
            if (disposed) return;
            if (!logoutConfirmed(result)) throw new Error('Unconfirmed logout');
            session = { ...session, sessionAuthenticated: false, authenticated: session.localTrust };
            window.location.assign('/login?logged_out=1&next=%2Fsettings%3Fsection%3Dconnections');
        } catch { if (!disposed) error = 'settings.logoutError'; }
        finally { if (!disposed) busy = false; }
    }
</script>

<svelte:head>{#if pageLocation.active()}<title>{t($locale, 'shell.settings')} — Nola</title>{/if}</svelte:head>
<svelte:window onresize={resize} onpopstate={restoreSection} />
<ConfirmationDialog bind:this={confirmation} />
<div class="settings-container">
{#if narrow && !overview}<div class="settings-back"><button type="button" onclick={showOverview}><PrototypeIcon name="back" size={18} />{t($locale, 'shell.settings')}</button></div>{/if}
{#if !hostedInWorkspace || narrow}
<header class="page-header" class:mobile-overview={showMobileOverview}><div><h1 id="settings-mobile-title">{t($locale, narrow && !overview ? `settings.category.${selected}` : 'shell.settings')}</h1></div></header>
{:else}
<h1 id="settings-mobile-title" class="sr-only">{t($locale, 'shell.settings')}</h1>
{/if}
<div class="content management-content settings-layout" class:mobile-overview={showMobileOverview} class:overview={showMobileOverview} class:hosted-in-workspace={hostedInWorkspace && !narrow}>
    {#if showMobileOverview}
    <div class="settings-overview-groups">
        <nav class="settings-overview" aria-label={t($locale, 'settings.sections')}>
            {#each categories as category}<a href={`/settings?section=${category}`} onclick={event => openCategory(event, category)}><PrototypeIcon name={categoryIcons[category]} /><span><strong>{t($locale, `settings.category.${category}`)}</strong></span><span class="settings-chevron" aria-hidden="true">›</span></a>{/each}
        </nav>
        <nav class="settings-overview" aria-label={t($locale, 'settings.workspace')}>
            <a href="/capabilities"><PrototypeIcon name="artifacts" /><span><strong>{t($locale, 'shell.quickNav.expertsSkills')}</strong></span><span class="settings-chevron" aria-hidden="true">›</span></a>
            <a href="/scheduled-actions"><PrototypeIcon name="clock" /><span><strong>{t($locale, 'shell.nav.automation')}</strong></span><span class="settings-chevron" aria-hidden="true">›</span></a>
        </nav>
    </div>
    {/if}
    <aside class="settings-sidebar" hidden={showMobileOverview}>
        <div role="tablist" aria-label={t($locale, 'settings.sections')} aria-orientation={narrow ? 'horizontal' : 'vertical'}>
            {#each categories as category}
                <button type="button" role="tab" id={`settings-tab-${category}`} aria-controls={`settings-panel-${category}`} aria-selected={selected === category} tabindex={selected === category ? 0 : -1} onclick={() => select(category)} onkeydown={event => navigate(event, category)}>
                    <PrototypeIcon name={categoryIcons[category]} size={16} />
                    <span>{t($locale, `settings.category.${category}`)}</span>
                </button>
            {/each}
        </div>
    </aside>
    <div class="settings-panels" hidden={showMobileOverview}>
        {#if !narrow}
            <h2 class="section-title">
                <PrototypeIcon name={categoryIcons[selected]} size={16} />
                {t($locale, `settings.category.${selected}`)}
            </h2>
        {/if}
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-general" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-general"} hidden={selected !== 'general'}>
    <section class="card preferences-card"><LanguagePreference />
    <label>{t($locale, 'shell.appearance')}<select bind:value={$appearance}>
        <option value="system">{t($locale, 'shell.appearanceSystem')}</option><option value="light">{t($locale, 'shell.appearanceLight')}</option><option value="dark">{t($locale, 'shell.appearanceDark')}</option>
    </select></label>
    <label>{t($locale, 'settings.sendShortcut')}<select value={webPrefs.sendShortcut} onchange={e => updateWebPref('sendShortcut', e.currentTarget.value as SendShortcutMode)}>
        <option value="enter">{t($locale, 'settings.sendShortcutEnter')}</option>
        <option value="mod_enter">{t($locale, 'settings.sendShortcutModEnter')}</option>
    </select></label></section>
    <div id="settings-notifications"><NotificationSettings /></div>
    <div id="settings-updates"><SoftwareUpdateSettings /></div>
    <DesktopSettings />

    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-agent" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-agent"} hidden={selected !== 'agent'}>
        {#if narrow}<nav class="settings-child-links" aria-label={t($locale, 'settings.workspace')}><a class="button" href="/capabilities">{t($locale, 'shell.quickNav.expertsSkills')}</a><a class="button" href="/scheduled-actions">{t($locale, 'shell.nav.automation')}</a></nav>{/if}
        {#if visited.has('agent')}
            <section class="card preferences-card">
                <h2>{t($locale, 'settings.agentDefaults.title')}</h2>
                <label>{t($locale, 'settings.agentDefaults.executionBackend')}
                    <select value={webPrefs.defaultExecutionBackend} onchange={e => updateWebPref('defaultExecutionBackend', e.currentTarget.value)}>
                        <option value="nola">Nola</option>
                        <option value="codex">Codex</option>
                        <option value="claude_code">Claude Code</option>
                        <option value="antigravity">Antigravity</option>
                        <option value="opencode">OpenCode</option>
                    </select>
                </label>
                <label>{t($locale, 'settings.agentDefaults.reasoning')}
                    <select value={webPrefs.defaultReasoningEffort} onchange={e => updateWebPref('defaultReasoningEffort', e.currentTarget.value as V2ReasoningEffort)}>
                        <option value="automatic">{t($locale, 'chatSession.automatic')}</option>
                        <option value="none">{t($locale, 'chatSession.none')}</option>
                        <option value="low">{t($locale, 'chatSession.low')}</option>
                        <option value="medium">{t($locale, 'chatSession.medium')}</option>
                        <option value="high">{t($locale, 'chatSession.high')}</option>
                        <option value="xhigh">{t($locale, 'chatSession.xhigh')}</option>
                        <option value="max">{t($locale, 'chatSession.max')}</option>
                    </select>
                </label>
                <label>{t($locale, 'settings.agentDefaults.autoCompact')}
                    <select value={String(webPrefs.autoCompactTriggerPercent)} onchange={e => updateWebPref('autoCompactTriggerPercent', Number(e.currentTarget.value))}>
                        {#each autoCompactOptions as pct (pct)}
                            <option value={String(pct)}>{pct}%</option>
                        {/each}
                    </select>
                </label>
                {#if agentPrefError}<p role="alert" class="error">{agentPrefError}</p>{/if}
            </section>
            <section class="card permissions-redirect-card">
                <h2>{t($locale, 'settings.agentPermissionsLink.title')}</h2>
                <p class="muted">{t($locale, 'settings.agentPermissionsLink.body')}</p>
                <div class="actions">
                    <button type="button" class="primary" onclick={() => select('permissions')}>
                        {t($locale, 'settings.agentPermissionsLink.open')}
                    </button>
                </div>
            </section>
        {/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-permissions" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-permissions"} hidden={selected !== 'permissions'}>
        {#if visited.has('permissions')}<PermissionsAndDataSettings />{/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-providers" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-providers"} hidden={selected !== 'providers'}>
        {#if visited.has('providers')}<ProviderSettings />{/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-connections" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-connections"} hidden={selected !== 'connections'}>
    <section class="card host-session" id="host-session" aria-busy={loading || busy}>
        <div class="row between"><h2>{t($locale, 'settings.session')}</h2><button type="button" disabled={loading || busy} onclick={load}>{t($locale, 'models.reload')}</button></div>
        {#if loading}<p role="status">{t($locale, 'settings.loading')}</p>{/if}
        {#if error}<p role="alert" class="error">{t($locale, error)}</p>{/if}
        {#if session}
            <dl><dt>{t($locale, 'settings.host')}</dt><dd title={session.hostId}>{session.localTrust ? t($locale, 'chatOverview.localHost') : session.hostId}</dd><dt>{t($locale, 'settings.connection')}</dt><dd>{t($locale, session.sessionAuthenticated ? 'settings.signedIn' : session.localTrust ? 'settings.local' : 'settings.signedOut')}</dd></dl>
            {#if session.transportIngress === "tailcat"}<p class="muted">{t($locale, 'settings.tailcatIngress')}</p>{/if}
            {#if session.localTrust}<p class="muted">{t($locale, 'settings.localHint')}</p>{/if}
            {#if session.sessionAuthenticated}<div class="actions"><button type="button" class="danger" disabled={busy || loading} onclick={logout}>{t($locale, 'settings.logout')}</button></div>
            {:else}
                <p class="muted">{t($locale, 'settings.tokenAuth')}</p>
                <a class="button" href="/login?next=%2Fsettings%3Fsection%3Dconnections">{t($locale, 'settings.signIn')}</a>
            {/if}
        {/if}
    </section>
        {#if visited.has('connections')}<div id="messaging-settings"><MessagingSettings /></div>{/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-diagnostics" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-diagnostics"} hidden={selected !== 'diagnostics'}>
        {#if visited.has('diagnostics')}<HostDiagnostics />{/if}
    </div>
    </div>
</div>
</div>
<style>
    .settings-container { container-type: inline-size; container-name: settings; min-width: 0; }
    .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .settings-layout.hosted-in-workspace { padding-top: 16px; }
    .section-title { display: flex; align-items: center; gap: 9px; margin-bottom: 14px; }
    .settings-panels { width: 100%; max-width: 780px; justify-self: center; }
    .settings-panels .preferences-card { gap: 0; padding: 4px 18px; }
    .preferences-card :global(label + label) { border-top: 1px solid var(--hairline); }
    @container settings (min-width: 721px) {
        .settings-layout .settings-sidebar {
            padding-right: 14px;
            border-right: 1px solid var(--hairline);
            min-height: min(480px, 75vh);
        }
    }
    .preferences-card :global(label){display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px 24px;min-height:52px;padding-block:6px}
    .preferences-card :global(select){width:min(260px,100%);min-width:min(160px,100%);min-height:38px}
    @media (pointer: coarse) { .preferences-card :global(select) { min-height: 44px; } }
    .settings-layout.overview{display:block}
    .settings-sidebar[hidden]{display:none}
    .settings-layout{display:grid;grid-template-columns:180px minmax(0,1fr);gap:32px;align-items:start}
    .settings-sidebar{position:sticky;top:20px;min-width:0}.settings-sidebar [role=tablist]{display:flex;flex-direction:column;gap:3px}
    .settings-sidebar button{display:flex;align-items:center;gap:9px;border-color:transparent;background:transparent;box-shadow:none;color:var(--muted);border-radius:10px;min-height:36px;text-align:start;white-space:normal;overflow-wrap:anywhere;padding:7px 12px;font-size:13.5px;font-weight:500}
    .settings-sidebar button:hover:not(:disabled){background:var(--composer-pill-hover-bg);border-color:transparent;color:var(--content)}
    .settings-sidebar button[aria-selected=true]{background:var(--accent-subtle);color:var(--content);border-color:transparent;box-shadow:none;font-weight:600;border-radius:10px}
    .settings-panels{min-width:0}.settings-panels [role=tabpanel]{outline-offset:4px}.settings-panels > div:not([hidden]){display:grid;gap:16px}.settings-panels[hidden],.settings-panels > div[hidden]{display:none}
    .settings-child-links { display: flex; flex-wrap: wrap; gap: 12px; }
    .settings-overview-groups { display: grid; gap: 16px; }
    .settings-overview { display: grid; gap: 0; background: var(--surface); border-radius: 18px; overflow: hidden; }
    .settings-overview a { display: flex; align-items: center; position: relative; gap: 14px; padding: 14px; min-height: 56px; border: 0; outline-offset: -3px; border-radius: 0; transition: background-color var(--motion-fast) ease; }
    .settings-overview a + a::before { content: ''; position: absolute; inset: 0 0 auto 48px; height: 1px; background: var(--border); }
    .settings-overview a > span:not(.settings-chevron) { flex: 1; min-width: 0; display: grid; gap: 4px; }
    .settings-overview a:hover { background: var(--accent-subtle); }
    .settings-overview strong { font-size: 16px; line-height: 22px; font-weight: 550; }
    .settings-chevron { flex: none; color: var(--ink-muted, var(--muted)); font-size: 20px; line-height: 1; font-weight: 400; }
    .settings-back { padding: 4px 16px 0; }
    .settings-back button { min-height: 44px; padding: 4px; background: transparent; box-shadow: none; border: 0; display: flex; gap: 8px; align-items: center; }
    @container settings (max-width: 720px) {
        .settings-layout { grid-template-columns: minmax(0, 1fr); gap: 16px; }
        .settings-sidebar { position: static; }
        .settings-sidebar [role=tablist] { display: flex; flex-direction: row; overflow-x: auto; scrollbar-width: thin; gap: 4px; padding: 4px; scroll-padding-inline: 4px; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); border-radius: 999px; }
        .settings-sidebar button { flex: 0 0 auto; text-align: center; padding: 8px 12px; white-space: nowrap; }
    }
    @media (max-width: 760px) {
        .settings-layout { grid-template-columns: minmax(0, 1fr); gap: 16px; }
        .settings-sidebar { display: none; }
        .page-header.mobile-overview { padding: 4px 20px 22px; }
        .page-header.mobile-overview h1 { font-size: 28px; line-height: 36px; font-weight: 650; }
        .settings-layout.mobile-overview { padding: 0 20px 28px; }
    }
    dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px 16px; }
    dt { color: var(--muted); } dd { margin: 0; overflow-wrap: anywhere; }
    .host-session > dl, .host-session > p { margin-block: 0; }
    #agent-access, #messaging-settings, #host-session { scroll-margin-top: 20px; }
    .settings-panels :global([data-workspace-id="agent-access"]), .settings-panels :global([data-workspace-id="messaging-settings"]), .settings-panels :global([data-workspace-id="host-session"]) { scroll-margin-top: 20px; }
    .settings-panels .section-title { margin-block: 2px 0; }
    .settings-panels .preferences-card { border-radius: 14px; }
    @media(min-width: 1024px) {
        .settings-layout { gap: 24px; }
        .settings-sidebar button { min-height: 36px; padding: 6px 10px; }
        .settings-panels { width: 100%; max-width: 820px; }
    }
</style>
