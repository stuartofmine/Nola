<script module lang="ts">
    import type { SettingsSession } from '../lib/settingsSession';

    type HookEventName = 'PreToolUse' | 'PostToolUse' | 'SessionStart' | 'Stop';
    type CommandHookItem = {
        event: HookEventName;
        matcher: string;
        command: string;
        timeout_ms: number;
        fail_closed: boolean;
    };

    let cachedSession: SettingsSession | undefined;
    let cachedUserHooks: CommandHookItem[] = [];
    let cachedHooksEnabled = false;
    let cachedPluginHooksEnabled = false;
    let cachedHooksCount = 0;
    let cachedAppVersion = '2.0.0';
</script>

<script lang="ts">
    import { appearance, readingFont, uiFont } from '../lib/appearance';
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
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import PermissionsAndDataSettings from '../components/PermissionsAndDataSettings.svelte';
    import MessagingSettings from '../components/MessagingSettings.svelte';
    import HostDiagnostics from '../components/HostDiagnostics.svelte';
    import ProviderSettings from '../components/ProviderSettings.svelte';
    import NotificationSettings from '../components/NotificationSettings.svelte';
    import { readWebPreferences, writeWebPreferences, type FontScale, type SendShortcutMode } from '../lib/webPreferences';
    import type { V2ReasoningEffort } from '../lib/v2Chat';
    const BASE_AUTO_COMPACT_OPTIONS = [50, 60, 70, 75, 80, 85, 90, 92] as const;
    const BASE_AUTO_ARCHIVE_OPTIONS = [0, 3, 7, 14, 30, 90] as const;
    let webPrefs = $state(readWebPreferences());
    let generalPrefError = $state('');
    let agentPrefError = $state('');
    let hooksError = $state('');
    const autoCompactOptions = $derived(
        (BASE_AUTO_COMPACT_OPTIONS as readonly number[]).includes(webPrefs.autoCompactTriggerPercent)
            ? [...BASE_AUTO_COMPACT_OPTIONS]
            : [...BASE_AUTO_COMPACT_OPTIONS, webPrefs.autoCompactTriggerPercent].sort((a, b) => a - b)
    );
    const autoArchiveOptions = $derived(
        (BASE_AUTO_ARCHIVE_OPTIONS as readonly number[]).includes(webPrefs.conversationAutoArchiveDays)
            ? [...BASE_AUTO_ARCHIVE_OPTIONS]
            : [...BASE_AUTO_ARCHIVE_OPTIONS, webPrefs.conversationAutoArchiveDays].sort((a, b) => a - b)
    );
    const HOOK_EVENTS: readonly HookEventName[] = ['PreToolUse', 'PostToolUse', 'SessionStart', 'Stop'];
    let hooksEnabled = $state(cachedHooksEnabled);
    let pluginHooksEnabled = $state(cachedPluginHooksEnabled);
    let hooksCount = $state(cachedHooksCount);
    let hooksBusy = $state(false);
    let userHooks = $state<CommandHookItem[]>(cachedUserHooks);
    let newHookEvent = $state<HookEventName>('PreToolUse');
    let newHookMatcher = $state('*');
    let newHookCommand = $state('');
    let newHookFailClosed = $state(false);
    let hooksFileInput = $state<HTMLInputElement | null>(null);

    async function loadUserHooks() {
        try {
            const res = await api<{ user_hooks?: CommandHookItem[] }>('/api/settings/hooks');
            if (!disposed && Array.isArray(res?.user_hooks)) {
                userHooks = res.user_hooks;
                cachedUserHooks = userHooks;
            }
        } catch {
            // Keep existing list on transient read error
        }
    }

    async function saveUserHooks(next: CommandHookItem[]) {
        if (hooksBusy || disposed) return;
        hooksBusy = true;
        hooksError = '';
        try {
            const res = await api<{ user_hooks?: CommandHookItem[] }>('/api/settings/hooks', {
                method: 'POST',
                body: JSON.stringify({ action: 'save', hooks: next }),
            });
            if (!disposed && Array.isArray(res?.user_hooks)) {
                userHooks = res.user_hooks;
                cachedUserHooks = userHooks;
                const agentRes = await api<{ hooks_count?: number }>('/api/agent/settings').catch(() => null);
                if (!disposed) {
                    hooksCount = typeof agentRes?.hooks_count === 'number' ? agentRes.hooks_count : res.user_hooks.length;
                    cachedHooksCount = hooksCount;
                }
            }
        } catch (cause) {
            if (!disposed) hooksError = errorMessage(cause);
        } finally {
            if (!disposed) hooksBusy = false;
        }
    }

    async function addCustomHook() {
        const cmd = newHookCommand.trim();
        if (!cmd) return;
        const next: CommandHookItem[] = [
            ...userHooks,
            {
                event: newHookEvent,
                matcher: newHookMatcher.trim() || '*',
                command: cmd,
                timeout_ms: 10000,
                fail_closed: newHookFailClosed,
            },
        ];
        await saveUserHooks(next);
        if (!hooksError) {
            newHookCommand = '';
            newHookMatcher = '*';
            newHookFailClosed = false;
        }
    }

    async function removeUserHook(index: number) {
        const next = userHooks.filter((_, i) => i !== index);
        await saveUserHooks(next);
    }

    async function importHooksFile(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const file = input.files?.[0];
        input.value = '';
        if (!file || hooksBusy || disposed) return;
        hooksBusy = true;
        hooksError = '';
        try {
            const raw = await file.text();
            const res = await api<{ user_hooks?: CommandHookItem[] }>('/api/settings/hooks', {
                method: 'POST',
                body: JSON.stringify({ action: 'import', raw }),
            });
            if (!disposed && Array.isArray(res?.user_hooks)) {
                userHooks = res.user_hooks;
                cachedUserHooks = userHooks;
                const agentRes = await api<{ hooks_count?: number }>('/api/agent/settings').catch(() => null);
                if (!disposed) {
                    hooksCount = typeof agentRes?.hooks_count === 'number' ? agentRes.hooks_count : res.user_hooks.length;
                    cachedHooksCount = hooksCount;
                }
            }
        } catch (cause) {
            if (!disposed) hooksError = errorMessage(cause);
        } finally {
            if (!disposed) hooksBusy = false;
        }
    }

    function exportHooksJson() {
        const blob = new Blob([JSON.stringify(userHooks, null, 2) + '\n'], { type: 'application/json' });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = 'hooks.json';
        a.click();
        URL.revokeObjectURL(url);
    }

    async function updateHookSetting(patch: { hooks_enabled?: boolean; plugin_hooks_enabled?: boolean }) {
        if (hooksBusy || disposed) return;
        hooksBusy = true;
        agentPrefError = '';
        const prevHooks = hooksEnabled;
        const prevPluginHooks = pluginHooksEnabled;
        if (typeof patch.hooks_enabled === 'boolean') hooksEnabled = patch.hooks_enabled;
        if (typeof patch.plugin_hooks_enabled === 'boolean') pluginHooksEnabled = patch.plugin_hooks_enabled;
        try {
            const res = await api<{ hooks_enabled?: boolean; plugin_hooks_enabled?: boolean; hooks_count?: number }>('/api/agent/settings', {
                method: 'POST',
                body: JSON.stringify(patch),
            });
            if (!disposed && res) {
                if (typeof res.hooks_enabled === 'boolean') { hooksEnabled = res.hooks_enabled; cachedHooksEnabled = hooksEnabled; }
                if (typeof res.plugin_hooks_enabled === 'boolean') { pluginHooksEnabled = res.plugin_hooks_enabled; cachedPluginHooksEnabled = pluginHooksEnabled; }
                if (typeof res.hooks_count === 'number') { hooksCount = res.hooks_count; cachedHooksCount = hooksCount; }
            }
        } catch (cause) {
            if (!disposed) {
                hooksEnabled = prevHooks;
                pluginHooksEnabled = prevPluginHooks;
                hooksError = errorMessage(cause);
            }
        } finally {
            if (!disposed) hooksBusy = false;
        }
    }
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
        } else if (key === 'conversationAutoArchiveDays' && typeof value === 'number') {
            generalPrefError = '';
            void api('/api/settings/conversations', {
                method: 'PATCH',
                body: JSON.stringify({ autoArchiveDays: value }),
            }).catch((cause) => {
                if (disposed) return;
                webPrefs = writeWebPreferences({ conversationAutoArchiveDays: previous as number });
                generalPrefError = errorMessage(cause) || t($locale, 'models.reloadFailed');
            });
        } else if (key === 'groupConversationsByWorkspace' && typeof value === 'boolean') {
            generalPrefError = '';
            void api('/api/settings/conversations', {
                method: 'PATCH',
                body: JSON.stringify({ groupByWorkspace: value }),
            }).catch((cause) => {
                if (disposed) return;
                webPrefs = writeWebPreferences({ groupConversationsByWorkspace: previous as boolean });
                generalPrefError = errorMessage(cause) || t($locale, 'models.reloadFailed');
            });
        }
    }
    let confirmation: ConfirmationDialog;
    let session = $state<SettingsSession | undefined>(cachedSession);
    let loading = $state(false), busy = $state(false);
    let error = $state('');
    let disposed = false;
    let appVersion = $state(cachedAppVersion);
    const platformLabel = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
        ? (navigator.userAgent.includes('Windows') ? 'Windows' : navigator.userAgent.includes('Mac') ? 'macOS' : 'Desktop')
        : 'Web';
    const categoryIcons = {
        general: 'settings', providers: 'models', agent: 'person', hooks: 'link',
        permissions: 'shield', messaging: 'chat', connections: 'host', diagnostics: 'execution', about: 'info',
    } as const satisfies Record<Category, string>;
    const settingsGroups: ReadonlyArray<{ id: string; titleKey: string; items: readonly Category[]; pinnedBottom?: boolean }> = [
        { id: 'application', titleKey: 'settings.category.general', items: ['general'] },
        { id: 'intelligence', titleKey: 'shell.nav.models', items: ['providers', 'agent', 'hooks'] },
        { id: 'workspace', titleKey: 'settings.group.workspace', items: ['permissions', 'messaging', 'connections'] },
        { id: 'system', titleKey: 'settings.group.system', items: ['diagnostics', 'about'], pinnedBottom: true },
    ];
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
            if (result && !disposed) { session = result; cachedSession = result; }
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
        void loadUserHooks();
        void api<{ version?: string }>('/api/health')
            .then(res => {
                if (!disposed && typeof res?.version === 'string' && res.version.trim()) {
                    appVersion = res.version.trim();
                    cachedAppVersion = appVersion;
                }
            })
            .catch(() => {});
        void api<{ hooks_enabled?: boolean; plugin_hooks_enabled?: boolean; hooks_count?: number }>('/api/agent/settings')
            .then(res => {
                if (disposed || !res) return;
                if (typeof res.hooks_enabled === 'boolean') { hooksEnabled = res.hooks_enabled; cachedHooksEnabled = hooksEnabled; }
                if (typeof res.plugin_hooks_enabled === 'boolean') { pluginHooksEnabled = res.plugin_hooks_enabled; cachedPluginHooksEnabled = pluginHooksEnabled; }
                if (typeof res.hooks_count === 'number') { hooksCount = res.hooks_count; cachedHooksCount = hooksCount; }
            })
            .catch(() => {});
        void api<{ autoArchiveDays?: number; groupByWorkspace?: boolean }>('/api/settings/conversations')
            .then(res => {
                if (disposed || !res) return;
                const patch: Partial<typeof webPrefs> = {};
                if (typeof res.autoArchiveDays === 'number' && Number.isFinite(res.autoArchiveDays) && res.autoArchiveDays >= 0 && res.autoArchiveDays <= 365) {
                    patch.conversationAutoArchiveDays = Math.round(res.autoArchiveDays);
                }
                if (typeof res.groupByWorkspace === 'boolean') {
                    patch.groupConversationsByWorkspace = res.groupByWorkspace;
                }
                if (Object.keys(patch).length > 0) {
                    webPrefs = writeWebPreferences(patch);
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
            cachedSession = session;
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
            <a href="/capabilities"><PrototypeIcon name="puzzle" /><span><strong>{t($locale, 'shell.quickNav.expertsSkills')}</strong></span><span class="settings-chevron" aria-hidden="true">›</span></a>
            <a href="/scheduled-actions"><PrototypeIcon name="automation" /><span><strong>{t($locale, 'shell.nav.automation')}</strong></span><span class="settings-chevron" aria-hidden="true">›</span></a>
        </nav>
    </div>
    {/if}
    <aside class="settings-sidebar" hidden={showMobileOverview}>
        <div role="tablist" aria-label={t($locale, 'settings.sections')} aria-orientation={narrow ? 'horizontal' : 'vertical'}>
            {#each settingsGroups as group (group.id)}
                <div class="settings-group" class:pinned-bottom={group.pinnedBottom}>
                    <div class="settings-group-label" aria-hidden="true">{t($locale, group.titleKey)}</div>
                    {#each group.items as category}
                        <button type="button" role="tab" id={`settings-tab-${category}`} aria-controls={`settings-panel-${category}`} aria-selected={selected === category} tabindex={selected === category ? 0 : -1} onclick={() => select(category)} onkeydown={event => navigate(event, category)}>
                            <PrototypeIcon name={categoryIcons[category]} size={15} />
                            <span>{t($locale, `settings.category.${category}`)}</span>
                        </button>
                    {/each}
                </div>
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
    <label>{t($locale, 'shell.readingFont')}<select bind:value={$readingFont}>
        <option value="system">{t($locale, 'shell.readingFontSystem')}</option><option value="serif">{t($locale, 'shell.readingFontSerif')}</option><option value="mono">{t($locale, 'shell.readingFontMono')}</option>
    </select></label>
    <label>{t($locale, 'shell.uiFont')}<select bind:value={$uiFont}>
        <option value="system">{t($locale, 'shell.readingFontSystem')}</option><option value="serif">{t($locale, 'shell.readingFontSerif')}</option><option value="mono">{t($locale, 'shell.readingFontMono')}</option>
    </select></label>
    <label>{t($locale, 'shell.fontSize')}<select value={webPrefs.fontScale} onchange={e => updateWebPref('fontScale', e.currentTarget.value as FontScale)}>
        <option value="small">{t($locale, 'shell.fontSizeSmall')}</option>
        <option value="standard">{t($locale, 'shell.fontSizeStandard')}</option>
        <option value="large">{t($locale, 'shell.fontSizeLarge')}</option>
        <option value="xlarge">{t($locale, 'shell.fontSizeXLarge')}</option>
    </select></label>
    <label>{t($locale, 'settings.sendShortcut')}<select value={webPrefs.sendShortcut} onchange={e => updateWebPref('sendShortcut', e.currentTarget.value as SendShortcutMode)}>
        <option value="enter">{t($locale, 'settings.sendShortcutEnter')}</option>
        <option value="mod_enter">{t($locale, 'settings.sendShortcutModEnter')}</option>
    </select></label>
    <label class="preference-switch-row">
        <span>{t($locale, 'settings.conversations.groupByWorkspace')}</span>
        <input type="checkbox" role="switch" checked={webPrefs.groupConversationsByWorkspace} onchange={e => updateWebPref('groupConversationsByWorkspace', e.currentTarget.checked)} />
    </label>
    <label>{t($locale, 'settings.conversations.autoArchive')}<select value={String(webPrefs.conversationAutoArchiveDays)} onchange={e => updateWebPref('conversationAutoArchiveDays', Number(e.currentTarget.value))}>
        {#each autoArchiveOptions as days (days)}
            <option value={String(days)}>{days === 0 ? t($locale, 'settings.conversations.autoArchiveOff') : t($locale, 'settings.conversations.autoArchiveDays', { days })}</option>
        {/each}
    </select></label>
    {#if generalPrefError}<p role="alert" class="error">{generalPrefError}</p>{/if}</section>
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
                        <option value="dsh">DeepSeek Harness</option>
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
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-hooks" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-hooks"} hidden={selected !== 'hooks'}>
        {#if visited.has('hooks')}
            <section class="card preferences-card">
                <h2>{t($locale, 'settings.hooks.title')}</h2>
                <label class="preference-switch-row">
                    <span>{t($locale, 'settings.hooks.enable')}</span>
                    <input type="checkbox" role="switch" checked={hooksEnabled} disabled={hooksBusy} onchange={e => void updateHookSetting({ hooks_enabled: e.currentTarget.checked })} />
                </label>
                <p class="muted">{t($locale, 'settings.hooks.enableDetail')}</p>
                {#if hooksEnabled}
                    <label class="preference-switch-row">
                        <span>{t($locale, 'settings.hooks.pluginEnable')}</span>
                        <input type="checkbox" role="switch" checked={pluginHooksEnabled} disabled={hooksBusy} onchange={e => void updateHookSetting({ plugin_hooks_enabled: e.currentTarget.checked })} />
                    </label>
                    <p class="muted">{t($locale, 'settings.hooks.pluginEnableDetail')}</p>
                {/if}
                <p class="muted">{t($locale, 'settings.hooks.count', { count: hooksCount })}</p>
                <div class="hooks-toolbar">
                    <input bind:this={hooksFileInput} type="file" accept=".json,application/json" hidden onchange={e => void importHooksFile(e)} />
                    <button type="button" disabled={hooksBusy} onclick={() => hooksFileInput?.click()}>{t($locale, 'settings.hooks.import')}</button>
                    <button type="button" disabled={hooksBusy || !userHooks.length} onclick={exportHooksJson}>{t($locale, 'settings.hooks.export')}</button>
                </div>
                {#if userHooks.length}
                    <ul class="hooks-list">
                        {#each userHooks as hook, idx (`${hook.event}:${hook.matcher}:${hook.command}:${idx}`)}
                            <li class="hook-item">
                                <div class="hook-item-main">
                                    <span class="hook-badge">{hook.event}</span>
                                    <code class="hook-matcher">{hook.matcher}</code>
                                    <code class="hook-cmd">{hook.command}</code>
                                </div>
                                <button type="button" class="danger-link" disabled={hooksBusy} onclick={() => void removeUserHook(idx)}>{t($locale, 'settings.hooks.delete')}</button>
                            </li>
                        {/each}
                    </ul>
                {:else}
                    <p class="muted">{t($locale, 'settings.hooks.empty')}</p>
                {/if}
                <div class="hook-add-form">
                    <label>{t($locale, 'settings.hooks.event')}
                        <select bind:value={newHookEvent} disabled={hooksBusy}>
                            {#each HOOK_EVENTS as ev (ev)}
                                <option value={ev}>{ev}</option>
                            {/each}
                        </select>
                    </label>
                    <label>{t($locale, 'settings.hooks.matcher')}
                        <input type="text" bind:value={newHookMatcher} placeholder="*" disabled={hooksBusy} />
                    </label>
                    <label>{t($locale, 'settings.hooks.command')}
                        <input type="text" bind:value={newHookCommand} placeholder="echo ok" disabled={hooksBusy} />
                    </label>
                    <label class="preference-switch-row">
                        <span>{t($locale, 'settings.hooks.failClosed')}</span>
                        <input type="checkbox" role="switch" bind:checked={newHookFailClosed} disabled={hooksBusy} />
                    </label>
                    <div class="actions">
                        <button type="button" class="primary" disabled={hooksBusy || !newHookCommand.trim()} onclick={() => void addCustomHook()}>
                            {t($locale, 'settings.hooks.add')}
                        </button>
                    </div>
                </div>
                {#if hooksError}<p role="alert" class="error">{hooksError}</p>{/if}
            </section>
        {/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-permissions" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-permissions"} hidden={selected !== 'permissions'}>
        {#if visited.has('permissions')}<PermissionsAndDataSettings />{/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-messaging" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-messaging"} hidden={selected !== 'messaging'}>
        {#if visited.has('messaging')}<div id="messaging-settings"><MessagingSettings /></div>{/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-providers" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-providers"} hidden={selected !== 'providers'}>
        {#if visited.has('providers')}<ProviderSettings />{/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-connections" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-connections"} hidden={selected !== 'connections'}>
    <section class="card host-session" id="host-session" aria-busy={loading || busy}>
        <div class="row between"><h2>{t($locale, 'settings.session')}</h2><button type="button" disabled={loading || busy} onclick={load}>{t($locale, 'models.reload')}</button></div>
        {#if loading && !session}<p role="status">{t($locale, 'settings.loading')}</p>{/if}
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
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-diagnostics" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-diagnostics"} hidden={selected !== 'diagnostics'}>
        {#if visited.has('diagnostics')}<HostDiagnostics />{/if}
    </div>
    <div role={narrow ? "region" : "tabpanel"} id="settings-panel-about" class="about-panel" aria-labelledby={narrow ? "settings-mobile-title" : "settings-tab-about"} hidden={selected !== 'about'}>
        <section class="card preferences-card about-card">
            <dl class="about-dl">
                <dt>{t($locale, 'settings.about.github')}</dt>
                <dd><a href="https://github.com/stuartofmine/Nola" target="_blank" rel="noopener noreferrer">https://github.com/stuartofmine/Nola</a></dd>
                <dt>{t($locale, 'settings.about.platform')}</dt>
                <dd>{platformLabel}</dd>
                <dt>{t($locale, 'settings.about.version')}</dt>
                <dd><code>{appVersion}</code></dd>
            </dl>
        </section>
        <section class="card preferences-card about-me-card">
            <h2>{t($locale, 'settings.about.me')}</h2>
            <p class="about-creator">{t($locale, 'settings.about.createdBy')}</p>
        </section>
        <footer class="about-poem" lang="zh-Hans" aria-hidden="true">
            <p>多年之前的一个黄昏</p>
            <p>我听见巨石落下。有人在耳边轻声说</p>
            <p>“痛苦不会摧毁痛苦的可能性……”</p>
        </footer>
    </div>
    </div>
</div>
</div>
<style>
    .settings-container { container-type: inline-size; container-name: settings; min-width: 0; min-height: 100%; display: flex; flex-direction: column; }
    .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .settings-layout.hosted-in-workspace { padding-top: 16px; }
    .section-title { display: flex; align-items: center; gap: 9px; margin-bottom: 14px; }
    .settings-panels { width: 100%; max-width: 780px; justify-self: center; }
    .settings-panels .preferences-card { gap: 0; padding: 4px 0; border-radius: 14px; border-color: var(--hairline); }
    .settings-panels .preferences-card:has(> h2) { padding: 16px 20px; gap: 4px; }
    .settings-panels .preferences-card:has(> h2) > :global(label) { padding-inline: 0; }
    .settings-panels .preferences-card > h2 { margin-bottom: 8px; }
    .preferences-card > :global(* + label),
    .preferences-card > :global(label + label) { border-top: 1px solid var(--hairline); }
    .settings-panels :global(.card) { border-radius: 14px; border-color: var(--hairline); }
    :global(:root[data-appearance='dark']) .settings-panels :global(.card) { box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055); }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .settings-panels :global(.card) { box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055); }
    }
    @container settings (min-width: 721px) {
        .settings-layout .settings-sidebar {
            padding-right: 14px;
            border-right: 1px solid var(--hairline);
            min-height: min(480px, 75vh);
        }
    }
    .preferences-card > :global(label){display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px 24px;min-height:44px;padding:10px 16px;border-radius:0}
    .preferences-card > :global(label.preference-switch-row){border-radius:0}
    .preferences-card > :global(label select){appearance:none;-webkit-appearance:none;background-color:transparent;border:1px solid transparent;border-radius:7px;width:auto;min-width:0;max-width:260px;min-height:30px;padding:5px 26px 5px 10px;background-position:right 8px center;text-align:right;text-align-last:right;color:var(--content);font-size:0.84rem;cursor:pointer;box-shadow:none}
    .preferences-card > :global(label select:not(:disabled):hover){background-color:color-mix(in srgb, var(--content) 5%, transparent);border-color:transparent}
    .preferences-card > :global(label select:focus-visible),
    .preferences-card > :global(label select:focus){border-color:var(--hairline);background-color:color-mix(in srgb, var(--content) 7%, transparent);outline:none;box-shadow:none}
    #settings-notifications :global(.card) { padding: 18px 20px; gap: 12px; }
    #settings-notifications :global(label:not(.num-field)) { min-height: 44px; padding-block: 4px; border-top: 1px solid var(--hairline); }
    #settings-notifications :global(.actions) { justify-content: flex-start; gap: 10px; padding-top: 4px; }
    #settings-notifications :global(.core-policy) { gap: 4px; padding-top: 14px; border-top: 1px solid var(--hairline); }
    #settings-notifications :global(.core-policy .rate-grid) { margin-top: 8px; gap: 12px; }
    #settings-notifications :global(select),
    #settings-notifications :global(input[type='number']) { border-radius: 10px; min-height: 36px; }
    .hooks-toolbar{display:flex;flex-wrap:wrap;gap:8px;padding:8px 0}
    .hooks-list{list-style:none;margin:4px 0 8px;padding:0;display:grid;gap:6px}
    .hook-item{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:8px 10px;border:1px solid var(--hairline);border-radius:10px;background:color-mix(in srgb,var(--content) 4%,transparent)}
    .hook-item-main{display:flex;flex-wrap:wrap;align-items:center;gap:6px;min-width:0}
    .hook-badge{font-size:11px;font-weight:600;padding:2px 7px;border-radius:999px;background:var(--accent-subtle);color:var(--content)}
    .hook-matcher,.hook-cmd{font-family:var(--font-code,monospace);font-size:12px;word-break:break-all}
    .danger-link{border:0;border-radius:6px;background:transparent;color:var(--danger-button-text, var(--danger));font-size:12.5px;padding:4px 8px;cursor:pointer;transition:background-color var(--motion-fast) ease}
    .danger-link:hover:not(:disabled){background:var(--danger-hover-bg, var(--danger-bg))}
    .hook-add-form{border-top:1px solid var(--hairline);margin-top:8px;padding-top:12px;display:grid;gap:10px}
    .hook-add-form label:not(.preference-switch-row){display:grid;gap:6px}
    .hook-add-form label.preference-switch-row{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px 16px;min-height:44px;padding-block:4px}
    .hook-add-form select,.hook-add-form input[type='text']{width:min(340px,100%);min-height:36px}
    .about-card,.about-me-card{padding:16px 18px !important}
    .about-dl{margin:0;display:grid;grid-template-columns:minmax(110px,auto) minmax(0,1fr);gap:12px 20px;align-items:center}
    .about-dl dt{color:var(--muted);font-size:13.5px}
    .about-dl dd{margin:0;font-size:14px;word-break:break-all}
    .about-dl a{color:var(--accent);text-decoration:underline;text-decoration-color:color-mix(in srgb,var(--accent) 42%,transparent);text-underline-offset:3px}
    .about-dl a:hover{text-decoration-color:var(--accent)}
    .about-creator{margin:8px 0 2px;font-size:14.5px;color:var(--content)}
    .about-poem{margin-top:auto;padding:32px 4px 8px;background:transparent;text-align:center;color:var(--muted);opacity:0.88;font-size:13px;line-height:1.9;letter-spacing:0.02em}
    .about-poem p{margin:0}
    @media (pointer: coarse), (max-width: 760px) { .preferences-card :global(select), .danger-link { min-height: 44px; } }
    .settings-layout.overview{display:block}
    .settings-sidebar[hidden]{display:none}
    .settings-layout{display:grid;grid-template-columns:212px minmax(0,1fr);gap:28px;align-items:start;flex:1 1 auto}
    .settings-sidebar{position:sticky;top:20px;min-width:0}
    .settings-sidebar [role=tablist]{display:flex;flex-direction:column;gap:14px;min-height:min(480px, 72vh)}
    .settings-group{display:flex;flex-direction:column;gap:2px}
    .settings-group.pinned-bottom{margin-top:auto;padding-top:12px;border-top:1px solid var(--hairline)}
    .settings-group-label{font-size:11px;font-weight:600;color:var(--ink-muted, var(--muted));padding:0 11px 4px;letter-spacing:0.04em;opacity:0.85;user-select:none}
    .settings-sidebar button{display:flex;align-items:center;gap:9px;border:0;background:transparent;box-shadow:none;color:var(--muted);border-radius:9px;min-height:34px;text-align:start;white-space:nowrap;padding:6px 11px;font-size:13.5px;font-weight:500;transition:background-color 140ms ease,color 140ms ease}
    .settings-sidebar button span{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
    .settings-sidebar button :global(svg){color:var(--muted);transition:color 140ms ease}
    .settings-sidebar button:hover:not(:disabled){background:var(--composer-pill-hover-bg);border:0;color:var(--content)}
    .settings-sidebar button:hover:not(:disabled) :global(svg),
    .settings-sidebar button[aria-selected=true] :global(svg){color:var(--content)}
    .settings-sidebar button[aria-selected=true]{background:var(--accent-subtle);color:var(--content);border:0;box-shadow:none;font-weight:600;border-radius:9px}
    .settings-panels{min-width:0;align-self:stretch;display:flex;flex-direction:column}.settings-panels [role=tabpanel]{outline-offset:4px}.settings-panels > div:not([hidden]){display:grid;gap:16px}.settings-panels > div.about-panel:not([hidden]){display:flex;flex-direction:column;flex:1 1 auto;gap:16px;min-height:calc(100dvh - 120px)}.settings-panels[hidden],.settings-panels > div[hidden]{display:none}
    .settings-child-links { display: flex; flex-wrap: wrap; gap: 12px; }
    .settings-overview-groups { display: grid; gap: 16px; }
    .settings-overview { display: grid; gap: 0; background: var(--surface); border: 1px solid var(--hairline); border-radius: 18px; overflow: hidden; }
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
        .settings-sidebar [role=tablist] { display: flex; flex-direction: row; min-height: 0; overflow-x: auto; scrollbar-width: thin; gap: 4px; padding: 3px; scroll-padding-inline: 4px; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); border-radius: 10px; }
        .settings-group, .settings-group.pinned-bottom { display: contents; margin-top: 0; padding-top: 0; border-top: 0; }
        .settings-group-label { display: none; }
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
    @media (max-width: 480px) {
        .about-dl,
        .host-session dl {
            grid-template-columns: minmax(0, 1fr);
            gap: 4px 0;
        }
        .about-dl dd + dt,
        .host-session dl dd + dt {
            margin-top: 8px;
        }
    }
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
