<script module lang="ts">
    import type { CapabilitySettings } from '../lib/capabilities';

    type ExecutionBackendInfo = { id: string; display_name: string; capabilities: { supports_permission_bridge: boolean } };

    let cachedSettings: CapabilitySettings | undefined;
    let cachedExecutionBackends: ExecutionBackendInfo[] = [];
</script>

<script lang="ts">
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import { randomId } from '../lib/randomId';
    import { workspaceBeforeUnload, workspaceDialog, workspaceElements, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    const pageElements = workspaceElements();
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    const pageLocation = workspacePageLocation();
    const hostedInWorkspace = Boolean(pageLocation.key);
    import { onMount, tick, untrack } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { builtin, capabilitySnapshot, capabilityName, capabilityDraft, capabilityMutation, updatedCapability, capabilityCatalog, capabilitySections, restoredSkill, stdioMcp, CapabilityValidationError } from '../lib/capabilities';
    import { buildGithubSkillInstallPayload, parseGithubSkillInstallResponse, parseGithubSkillSearchResponse, type GithubSkillSearchResult } from '../lib/githubSkills';
    import { safeExternalHttpUrl } from '../lib/safeUrl';
    import { locale, t } from '../lib/i18n';
    import type { Capability, CapabilityMode } from '../lib/capabilities';
    import HarnessPlugins from '../components/HarnessPlugins.svelte';
    import ExpertRoomManager from '../components/ExpertRoomManager.svelte';
    import CustomToolsAndToolsets from '../components/CustomToolsAndToolsets.svelte';
    const allTabs = ['skills', 'mcp', 'toolsets', 'experts', 'plugins'] as const;
    type CapabilityTab = typeof allTabs[number];
    const requestedTab = $derived.by((): CapabilityTab => {
        const raw = pageLocation.read().searchParams.get('tab');
        return raw === 'plugins' || raw === 'mcp' || raw === 'toolsets' || raw === 'experts' || raw === 'skills' ? raw : 'skills';
    });
    let activeTab = $state<CapabilityTab>(untrack(() => requestedTab));
    let visitedTabs = $state<Record<CapabilityTab, boolean>>(untrack(() => ({
        skills: requestedTab === 'skills' || requestedTab === 'mcp',
        mcp: requestedTab === 'skills' || requestedTab === 'mcp',
        toolsets: requestedTab === 'toolsets',
        experts: requestedTab === 'experts',
        plugins: requestedTab === 'plugins',
    })));
    const plugins = $derived(activeTab === 'plugins');
    const experts = $derived(activeTab === 'experts');
    const toolsetsTab = $derived(activeTab === 'toolsets');
    const isCapabilityListTab = $derived(activeTab === 'skills' || activeTab === 'mcp');
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    let confirmation = $state<ConfirmationHandle>(null!);
    let mode = $state<CapabilityMode>(untrack(() => (requestedTab === 'mcp' ? 'mcp' : 'skills')));
    $effect(() => {
        const next = requestedTab;
        if (next !== activeTab) {
            activeTab = next;
            if (next === 'skills' || next === 'mcp') {
                mode = next;
            }
        }
        visitedTabs[activeTab] = true;
        if (isCapabilityListTab && untrack(() => !settings && !refreshing)) {
            void load();
        }
    });
    let settings = $state<CapabilitySettings | undefined>(cachedSettings);
    let executionBackends = $state<ExecutionBackendInfo[]>(cachedExecutionBackends);
    let skillReview = $state<{ expected_revision: number; pending: boolean; previous: unknown; current: Capability[] }>();
    let reviewDialog = $state<HTMLDialogElement>(null!);
    let query = $state('');
    let source = $state('all');
    let busy = $state(false);
    let refreshing = $state(false);
    let error = $state('');
    let errorDetail = $state('');
    let dialogError = $state('');
    let dialogErrorDetail = $state('');
    let notice = $state('');
    let noticeParams = $state<Record<string, string | number>>({});
    let original = $state<Capability>();
    let selected = $state<number | null>(null);
    let draft = $state(capabilityDraft({ name: '' }));
    let dialog = $state<HTMLDialogElement>(null!);
    let githubDialog = $state<HTMLDialogElement>(null!);
    let githubQuery = $state('');
    let githubResults = $state<GithubSkillSearchResult[]>([]);
    let githubSearched = $state(false);
    let githubSearching = $state(false);
    let githubInstallingSource = $state<string | null>(null);
    let githubSource = $state('');
    let githubSkillPath = $state('');
    let githubError = $state('');
    let githubSearchRead: AbortController | undefined;
    let retryButton = $state<HTMLButtonElement>();
    let read: AbortController | undefined;
    let reviewRead: AbortController | undefined;
    let reviewLoading = $state(false);
    let disposed = false;
    const builtInCategories = [
        'documents', 'data-analysis', 'design-presentations', 'communication',
        'planning-automation', 'knowledge-research', 'workspace',
    ] as const;
    function isBuiltIn(item: Capability): boolean {
        return builtin(item) || item.isBuiltIn === true || item.source === 'built-in';
    }
    type SkillTone = 'code' | 'research' | 'writing' | 'other';
    function skillTone(item: Capability): SkillTone {
        const key = `${item.id || ''} ${item.name || ''} ${item.category_id || ''}`.toLowerCase();
        if (/(code|debug|review|tdd|dev|test|git|refactor|workspace|engineer|programming)/.test(key)) return 'code';
        if (/(research|data|analy|knowledge|search|sql|metric|chart|insight)/.test(key)) return 'research';
        if (/(writ|summar|doc|meeting|polish|comm|design|present|note|mail|report)/.test(key)) return 'writing';
        return 'other';
    }
    const builtinDescKeys: Record<string, string> = {
        'code-review': 'capability.builtinDesc.code-review',
        'debugging': 'capability.builtinDesc.debugging',
        'tdd': 'capability.builtinDesc.tdd',
        'deep-research': 'capability.builtinDesc.deep-research',
        'meeting-summary': 'capability.builtinDesc.meeting-summary',
        'writing-polish': 'capability.builtinDesc.writing-polish',
    };
    function displayDescription(item: Capability): string {
        if (mode === 'skills' && isBuiltIn(item)) {
            const key = builtinDescKeys[String(item.id || item.name || '').trim().toLowerCase()]
                ?? builtinDescKeys[String(item.name || '').trim().toLowerCase()];
            if (key) return t($locale, key);
        }
        return String(item.description || item.summary || t($locale, 'capability.noDescription'));
    }
    const items = $derived(settings ? mode === 'skills' ? settings.skills : settings.mcp_servers : []);
    const filtered = $derived(items.map((item, index) => ({ item, index })).filter(({ item }) =>
        (source === 'all' || (source === 'builtin') === isBuiltIn(item)) &&
        `${capabilityName(item)} ${displayDescription(item)} ${item.description || item.summary || ''} ${item.category_name || ''}`.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())));
    const dirty = $derived(!!original && JSON.stringify(draft) !== JSON.stringify(capabilityDraft(original)));
    const sections = $derived.by(() => {
        if (mode === 'mcp') return capabilitySections(filtered, mode);
        const groups = [...builtInCategories, 'builtin', 'custom'] as const;
        return groups.map(id => ({
            id,
            titleKey: `capability.category.${id}`,
            entries: filtered.filter(({ item }) => {
                if (!isBuiltIn(item)) return id === 'custom';
                const category = builtInCategories.some(key => key === item.category_id) ? item.category_id : 'builtin';
                return category === id;
            }).sort((a, b) => Number(isBuiltIn(b.item)) - Number(isBuiltIn(a.item)) || capabilityName(a.item).localeCompare(capabilityName(b.item))),
        })).filter(group => group.entries.length > 0);
    });
    function displayName(item: Capability) { return capabilityName(item, t($locale, 'capability.unnamed')); }
    function showError(cause: unknown, inDialog = false) {
        if (disposed) return;
        const conflict = cause instanceof ApiError && (cause.code === 'skill_settings_conflict' || cause.code === 'mcp_settings_conflict');
        const nextError = conflict ? 'capability.conflict' : cause instanceof CapabilityValidationError ? cause.key : 'capability.requestFailed';
        const nextDetail = conflict || cause instanceof CapabilityValidationError ? '' : errorMessage(cause);
        if (inDialog) {
            dialogError = nextError;
            dialogErrorDetail = nextDetail;
        } else {
            error = nextError;
            errorDetail = nextDetail;
        }
    }
    async function load() {
        if (refreshing || busy) return;
        read?.abort(); const controller = new AbortController(); read = controller;
        refreshing = true;
        try {
            const result = capabilitySnapshot(await api<unknown>('/api/agent/settings', { signal: controller.signal }));
            if (!controller.signal.aborted) {
                const restoreResultFocus = !!retryButton && document.activeElement === retryButton;
                executionBackends = result.execution_backends;
                settings = { skills: result.skills ?? [], mcp_servers: result.mcp_servers ?? [], skill_settings_backup_key: result.skill_settings_backup_key };
                cachedExecutionBackends = executionBackends;
                cachedSettings = settings;
                error = ''; errorDetail = '';
                await tick();
                if (restoreResultFocus && !controller.signal.aborted && document.activeElement === document.body) pageElements.element('capability-panel')?.focus({ preventScroll: true });
            }
        } catch (cause) {
            if (!controller.signal.aborted) {
                if (cause instanceof ApiError && cause.code === 'skill_settings_review_required') { error = ''; errorDetail = ''; await openSkillReview(); }
                else {
                    showError(cause);
                    if (error === 'capability.requestFailed') error = 'capability.loadFailed';
                }
            }
        }
        finally { refreshing = false; }
    }
    onMount(() => { if (isCapabilityListTab) void load(); return () => { disposed = true; read?.abort(); reviewRead?.abort(); githubSearchRead?.abort(); }; });
    function openGithubInstall() {
        if (busy || !settings || mode !== 'skills') return;
        githubError = notice = '';
        noticeParams = {};
        githubDialog.showModal();
    }
    function closeGithubInstall(event?: Event) {
        event?.preventDefault();
        if (githubInstallingSource !== null) return;
        githubSearchRead?.abort();
        githubSearching = githubSearched = false;
        githubQuery = githubError = githubSource = githubSkillPath = '';
        githubResults = [];
        githubDialog.close();
    }
    async function searchGithubSkills(event: SubmitEvent) {
        event.preventDefault();
        if (disposed || githubSearching || githubInstallingSource !== null) return;
        const trimmed = githubQuery.trim();
        if (!trimmed) { githubError = t($locale, 'capability.githubQueryRequired'); return; }
        githubSearchRead?.abort();
        const controller = new AbortController();
        githubSearchRead = controller;
        githubSearching = true;
        githubError = '';
        try {
            const payload = await api<unknown>(`/api/skills/github/search?q=${encodeURIComponent(trimmed)}&limit=10`, { signal: controller.signal });
            if (disposed || controller.signal.aborted) return;
            githubResults = parseGithubSkillSearchResponse(payload);
            githubSearched = true;
        } catch (cause) {
            if (!disposed && !controller.signal.aborted) githubError = errorMessage(cause);
        } finally {
            if (!disposed && githubSearchRead === controller) githubSearching = false;
        }
    }
    async function installGithubSkill(sourceValue: string, skillPath?: string, ref?: string) {
        if (disposed || githubInstallingSource !== null) return;
        const trimmed = sourceValue.trim();
        if (!trimmed) { githubError = t($locale, 'capability.githubSourceRequired'); return; }
        githubInstallingSource = trimmed;
        githubError = '';
        try {
            const response = await api<unknown>('/api/skills/github/install', {
                method: 'POST',
                body: JSON.stringify(buildGithubSkillInstallPayload({ source: trimmed, skillPath, ref })),
            });
            if (disposed) return;
            const installed = parseGithubSkillInstallResponse(response, trimmed);
            githubDialog.close();
            githubSource = githubSkillPath = '';
            githubInstallingSource = null;
            await load();
            if (!disposed) { notice = 'capability.githubInstalled'; noticeParams = { name: installed.name }; }
        } catch (cause) {
            if (!disposed) githubError = errorMessage(cause);
        } finally {
            if (!disposed) githubInstallingSource = null;
        }
    }
    async function submitDirectGithubInstall(event: SubmitEvent) {
        event.preventDefault();
        await installGithubSkill(githubSource, githubSkillPath);
    }
    function edit(item?: Capability, index: number | null = null) {
        if (busy) return;
        try {
            const next = item ?? { name: t($locale, mode === 'skills' ? 'capability.newSkill' : 'capability.newMcp'), enabled: mode === 'skills', ...(mode === 'skills' ? { id: randomId(), category_id: 'custom' } : { server_id: randomId() }) };
            selected = index; original = next;
            draft = capabilityDraft(original); dialogError = ''; dialogErrorDetail = ''; notice = ''; dialog.showModal();
        } catch (cause) { showError(cause); }
    }
    function addLocalMcp() {
        try { edit({ server_id: randomId(), name: t($locale, 'capability.newMcp'), command: '', enabled: false }); }
        catch (cause) { showError(cause); }
    }
    async function openSkillReview() {
        if (disposed || reviewLoading) return;
        const controller = new AbortController(); reviewRead = controller;
        reviewLoading = true;
        try {
            const result = await api<typeof skillReview>('/api/agent/skill-settings-review', {signal: controller.signal});
            if (disposed || controller.signal.aborted) return;
            skillReview = result;
            await tick();
            if (!disposed && !controller.signal.aborted) reviewDialog.showModal();
        } catch (cause) { if (!controller.signal.aborted) showError(cause); }
        finally { if (!disposed) reviewLoading = false; }
    }
    async function confirmSkillReview() {
        if (!skillReview?.pending || busy) return;
        if (!await confirmation.ask({ title: t($locale, 'capability.reviewTitle'), description: t($locale, 'capability.reviewHint'), confirmLabel: t($locale, 'capability.useCore'), cancelLabel: t($locale, 'capability.cancel') })) return;
        if (disposed) return;
        busy = true;
        try {
            await api('/api/agent/skill-settings-review', { method: 'POST', body: JSON.stringify({ expected_revision: skillReview.expected_revision, use_core_settings: true }) });
            if (disposed) return;
            reviewDialog.close(); skillReview = undefined; error = ''; errorDetail = '';
        } catch (cause) { showError(cause); return; }
        finally { busy = false; }
        await load();
    }
    async function close(event?: Event) {
        event?.preventDefault(); if (busy) return;
        if (dirty && !await confirmation.ask({ title: t($locale, 'capability.discardTitle'), description: t($locale, 'capability.discardBody'), confirmLabel: t($locale, 'capability.discard'), cancelLabel: t($locale, 'capability.keepEditing'), destructive: true })) return;
        if (!disposed) { dialog.close(); original = undefined; dialogError = ''; dialogErrorDetail = ''; }
    }
    async function persist(replacement?: Capability, inlineIndex?: number) {
        if (disposed || busy || !settings) return;
        const inDialog = inlineIndex === undefined;
        busy = true; error = ''; dialogError = ''; dialogErrorDetail = ''; notice = '';
        try {
            const mutation = capabilityMutation(settings, mode, inlineIndex ?? selected, replacement);
            const result = capabilitySnapshot(await api<unknown>('/api/agent/settings', { method: 'POST', body: JSON.stringify(mutation) }));
            if (disposed) return;
            settings = result;
            executionBackends = result.execution_backends;
            cachedSettings = settings;
            cachedExecutionBackends = executionBackends;
            if (inDialog) { dialog.close(); original = undefined; }
            notice = replacement ? 'capability.saved' : 'capability.deleted';
        } catch (cause) {
            showError(cause instanceof CapabilityValidationError && cause.key === 'capability.loadFailed'
                ? new CapabilityValidationError('capability.requestFailed') : cause, inDialog);
        } finally { busy = false; }
    }
    async function save(event: SubmitEvent) {
        event.preventDefault(); if (!original || busy) return;
        try { await persist(updatedCapability(original, draft, mode)); } catch (cause) { showError(cause, true); }
    }
    async function remove() {
        if (busy || !original || (mode === 'skills' && isBuiltIn(original))) return;
        if (!await confirmation.ask({ title: t($locale, 'capability.deleteTitle'), description: t($locale, 'capability.deleteBody'), confirmLabel: t($locale, 'capability.delete'), destructive: true })) return;
        if (disposed) return;
        if (selected === null) { dialog.close(); original = undefined; dialogError = ''; dialogErrorDetail = ''; return; }
        await persist();
    }
    async function restore() {
        if (busy || !original || mode !== 'skills') return;
        if (!await confirmation.ask({ title: t($locale, 'capability.restoreTitle'), description: t($locale, 'capability.restoreBody'), confirmLabel: t($locale, 'capability.restore') })) return;
        if (disposed || !original) return;
        try { await persist(restoredSkill(original)); } catch (cause) { showError(cause, true); }
    }
    function switchTab(next: CapabilityTab) {
        activeTab = next;
        visitedTabs[next] = true;
        if (next === 'skills' || next === 'mcp') {
            mode = next; source = 'all'; query = ''; notice = '';
            if (settings) { error = ''; errorDetail = ''; }
            else void load();
        }
        const url = pageLocation.read(); url.searchParams.set('tab', next); pageLocation.replace(url);
    }
    function tabKey(event: KeyboardEvent) {
        if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
        event.preventDefault();
        const index = allTabs.indexOf(activeTab);
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? allTabs.length - 1
            : event.key === 'ArrowRight' ? (index + 1) % allTabs.length : (index + allTabs.length - 1) % allTabs.length;
        switchTab(allTabs[next]);
        pageElements.element(`capability-${allTabs[next]}`)?.focus();
    }
    const beforeUnload = workspaceBeforeUnload(() => Boolean(dirty || (busy && original)));
</script>

<svelte:window onbeforeunload={beforeUnload} />
<svelte:head>{#if pageLocation.active()}<title>{t($locale, plugins ? 'plugin.title' : experts ? 'rooms.experts' : toolsetsTab ? 'customTools.tabTitle' : 'shell.quickNav.expertsSkills')} — Nola</title>{/if}</svelte:head>
<ConfirmationDialog bind:this={confirmation} />
{#snippet listActions()}
    <div class="actions">
        {#if mode === 'skills'}<button type="button" disabled={busy || !settings} onclick={openGithubInstall}>{t($locale, 'capability.githubInstallButton')}</button>{/if}
        {#if mode === 'mcp'}<button type="button" disabled={busy || !settings} onclick={addLocalMcp}>{t($locale, 'capability.addLocalMcp')}</button>{/if}
        <button type="button" class="primary" disabled={busy || !settings} onclick={() => edit()}>{t($locale, mode === 'skills' ? 'capability.addSkill' : 'capability.addMcp')}</button>
    </div>
{/snippet}
{#if !hostedInWorkspace}
<header class="page-header">
    <div><h1>{t($locale, 'shell.quickNav.expertsSkills')}</h1><p class="muted">{t($locale, 'capability.subtitle')}</p></div>
    {#if isCapabilityListTab}{@render listActions()}{:else}<div class="actions"></div>{/if}
</header>
{/if}
<div class="content management-content" class:hosted-in-workspace={hostedInWorkspace}>
    <div class="capabilities-toolbar">
        <div class="tabs" role="tablist" aria-label={t($locale, 'capability.type')}>
            {#each allTabs as value}<button type="button" id="capability-{value}" role="tab" aria-selected={activeTab === value} aria-controls="capability-panel" tabindex={activeTab === value ? 0 : -1} onkeydown={tabKey} onclick={() => switchTab(value)}>{t($locale, value === 'skills' ? 'capability.skills' : value === 'mcp' ? 'capability.mcp' : value === 'toolsets' ? 'customTools.tabTitle' : value === 'experts' ? 'rooms.experts' : 'plugin.title')}</button>{/each}
        </div>
        {#if hostedInWorkspace && isCapabilityListTab}{@render listActions()}{/if}
    </div>
    {#if visitedTabs.plugins}
    <div class="capability-panel" role="tabpanel" aria-labelledby="capability-plugins" hidden={!plugins}><HarnessPlugins /></div>
    {/if}
    {#if visitedTabs.experts}
    <div class="capability-panel" role="tabpanel" aria-labelledby="capability-experts" hidden={!experts}><ExpertRoomManager standalone={true} /></div>
    {/if}
    {#if visitedTabs.toolsets}
    <div class="capability-panel" role="tabpanel" aria-labelledby="capability-toolsets" hidden={!toolsetsTab}><CustomToolsAndToolsets /></div>
    {/if}
    <div class="capability-list-panel" hidden={!isCapabilityListTab}>
    <details class="scope-disclosure" aria-label={t($locale, 'execution.scope.host')}>
        <summary class="scope-disclosure-summary">
            <span>{t($locale, 'execution.scope.host')}</span>
        </summary>
        <div class="scope-disclosure-body">
            <p class="muted">{t($locale, 'execution.scope.child')}</p>
            {#each executionBackends.filter(backend=>!backend.capabilities.supports_permission_bridge) as backend}
                <p class="muted">{backend.display_name}: {t($locale, 'execution.scope.noApprovalBridge')}</p>
            {/each}
        </div>
    </details>
    <div class="retained-settings">{#if skillReview?.pending || settings?.skill_settings_backup_key}<button type="button" disabled={busy || reviewLoading} aria-busy={reviewLoading} onclick={openSkillReview}>{t($locale, 'capability.reviewTitle')}</button>{/if}</div>
    {#if skillReview?.pending}<p class="notice" role="status">{t($locale, 'capability.reviewHint')}</p>{/if}

    <div class="capability-filters"><label><span class="filter-caption">{t($locale, 'capability.search')}</span><input type="search" bind:value={query} placeholder={t($locale, 'capability.searchHint')} /></label>{#if mode === 'skills'}<label><span class="filter-caption">{t($locale, 'capability.source')}</span><select bind:value={source}><option value="all">{t($locale, 'capability.all')}</option><option value="builtin">{t($locale, 'capability.builtin')}</option><option value="custom">{t($locale, 'capability.custom')}</option></select></label>{/if}</div>
    {#if error}<div class="notice error" role="alert">{t($locale, error, { detail: errorDetail })} <button type="button" bind:this={retryButton} onclick={load} aria-disabled={refreshing || busy}>{t($locale, 'capability.reload')}</button></div>{/if}
    {#if notice}<p role="status">{t($locale, notice, noticeParams)}</p>{/if}
    <div id="capability-panel" role="tabpanel" aria-labelledby="capability-{mode}" aria-busy={refreshing || busy}>
        {#if !settings && refreshing}<p role="status">{t($locale, 'capability.loading')}</p>{:else if settings}
        {#each sections as section (section.id)}
        <section class="category" aria-label={t($locale, section.titleKey)}><h2>{t($locale, section.titleKey)} <span class="muted">{section.entries.length.toLocaleString($locale)}</span></h2>
        <div class="gallery">{#each section.entries as { item, index }}
            <div class="card capability">
                <div class="capability-row">
                    <button type="button" class="capability-open" onclick={() => edit(item, index)} disabled={busy}>
                        <span class="capability-title-row">
                            <span class="capability-icon" class:connection={mode === 'mcp'} data-tone={mode === 'skills' ? skillTone(item) : undefined}>
                                <PrototypeIcon name={mode === 'mcp' ? 'link' : 'puzzle'} size={17} />
                            </span>
                            <strong>{displayName(item)}</strong>
                        </span>
                        <span class="summary muted">{displayDescription(item)}</span>
                        {#if item.category_name}<span class="capability-category muted">{item.category_name}</span>{/if}
                    </button>
                    <div class="capability-footer">
                        <span class="capability-badge">
                            {#if isBuiltIn(item)}
                                <svg class="capability-badge-icon" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2 3 7v10l9 5 9-5V7l-9-5Z" /><path d="M12 22V12M12 12 3 7M12 12l9-5" /></svg>
                            {:else}
                                <svg class="capability-badge-icon" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9" /><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" /></svg>
                            {/if}
                            <span>{t($locale, isBuiltIn(item) ? 'capability.builtin' : 'capability.custom')}</span>
                        </span>
                        <label class="capability-switch">
                            <input type="checkbox" role="switch" aria-label={displayName(item)} checked={item.enabled !== false} disabled={busy} onchange={event => {
                                const next = event.currentTarget.checked;
                                event.currentTarget.checked = item.enabled !== false;
                                void persist({ ...item, enabled: next }, index);
                            }} />
                        </label>
                    </div>
                </div>
            </div>
        {/each}</div></section>
        {:else}<div class="card"><h2>{t($locale, query || source !== 'all' ? 'capability.noMatches' : 'capability.empty')}</h2><p class="muted">{t($locale, query || source !== 'all' ? 'capability.noMatchesHint' : 'capability.emptyHint')}</p></div>{/each}
        {/if}
    </div>
    </div>
</div>
{#if isCapabilityListTab}
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void close(); }} bind:this={dialog} oncancel={close} aria-label={t($locale, mode === 'skills' ? 'capability.skillSettings' : 'capability.mcpSettings')}>
    {#if original}<form onsubmit={save} aria-busy={busy}>
        <h2>{displayName(original)}</h2>
        {#if dialogError}<p class="error" role="alert">{t($locale, dialogError, { detail: dialogErrorDetail })}</p>{/if}
        <fieldset disabled={busy}>
            <label class="row"><input class="check" type="checkbox" role="switch" bind:checked={draft.enabled} />{t($locale, 'capability.enable')}</label>
            <p class="muted">{t($locale, 'capability.permissionHint')}</p>
            <label>{t($locale, 'capability.name')}<input bind:value={draft.name} readonly={mode === 'skills' && isBuiltIn(original)} required /></label>
            <label>{t($locale, 'capability.description')}<textarea bind:value={draft.description} required={mode === 'skills'} rows="3" readonly={mode === 'skills' && isBuiltIn(original)}></textarea></label>
            {#if mode === 'skills'}<label>{t($locale, 'capability.content')}<textarea class="instructions" required bind:value={draft.primary} rows="12"></textarea></label><small>{t($locale, 'capability.characterCount', { count: draft.primary.length.toLocaleString($locale) })}</small>
            {:else if stdioMcp(original)}<label>{t($locale, 'capability.launch')}<textarea class="instructions" bind:value={draft.primary} placeholder={'{"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "/path"]}'} required rows="7"></textarea></label>
            {:else}<label>{t($locale, 'capability.endpoint')}<input type="url" bind:value={draft.primary} required /></label><p class="muted">{t($locale, 'capability.discoveryHint')}</p>{/if}
        </fieldset>
        {#if mode === 'mcp'}
            <section><h2>{t($locale, 'capability.catalogTitle')}</h2><p class="muted">{original.protocol_version ? `MCP ${original.protocol_version}` : t($locale, 'capability.notDiscovered')}</p>
                {#each capabilityCatalog(original) as group}<details open={group.entries.length > 0 && group.entries.length <= 6}><summary>{t($locale, group.titleKey)} · {group.entries.length.toLocaleString($locale)}</summary>{#each group.entries as entry}<p title={entry.description}>{entry.name}</p>{/each}</details>{/each}
            </section>
        {/if}
        <div class="actions">
            {#if mode === 'skills' && isBuiltIn(original) && typeof original.default_content === 'string'}<button type="button" disabled={busy || (!dirty && original.content === original.default_content)} onclick={restore}>{t($locale, 'capability.restore')}</button>{/if}
            {#if selected !== null && (mode !== 'skills' || !isBuiltIn(original))}<button type="button" class="danger" disabled={busy} onclick={remove}>{t($locale, 'capability.delete')}</button>{/if}
            <button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'capability.cancel')}</button><button type="submit" class="primary" disabled={busy || (selected !== null && !dirty)}>{t($locale, busy ? 'capability.saving' : 'capability.save')}</button>
        </div>
    </form>{/if}
</dialog>
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) reviewDialog.close(); }} bind:this={reviewDialog} oncancel={event => { if (busy) event.preventDefault(); }} aria-label={t($locale, 'capability.reviewTitle')}>
    {#if skillReview}
        <h2>{t($locale, 'capability.reviewTitle')}</h2>
        {#if skillReview.pending}<p>{t($locale, 'capability.reviewHint')}</p>{/if}
        {#if error}<p class="error" role="alert">{t($locale, error, { detail: errorDetail })}</p>{/if}
        <h3>{t($locale, 'capability.previousSettings')}</h3>
        {#if Array.isArray(skillReview.previous)}
            {#each skillReview.previous as prev}<p>{typeof prev === 'object' && prev !== null ? displayName(prev as Capability) : String(prev)}{#if typeof prev === 'object' && prev !== null && 'enabled' in prev} · {t($locale, (prev as { enabled?: boolean }).enabled === false ? 'capability.disabled' : 'capability.enabled')}{/if}</p>{/each}
        {:else if skillReview.previous && typeof skillReview.previous === 'object'}
            {#each Object.entries(skillReview.previous as Record<string, unknown>) as [key, value]}
                <p>{key}{#if typeof value === 'boolean'} · {t($locale, value ? 'capability.enabled' : 'capability.disabled')}{:else if value && typeof value === 'object' && 'enabled' in value} · {t($locale, (value as { enabled?: boolean }).enabled === false ? 'capability.disabled' : 'capability.enabled')}{/if}</p>
            {/each}
        {:else}
            <p class="muted">{t($locale, 'capability.empty')}</p>
        {/if}
        <details><summary>{t($locale, 'capability.coreSettings')}</summary>
            {#each skillReview.current as item}<p>{displayName(item)} · {t($locale, item.enabled === false ? 'capability.disabled' : 'capability.enabled')}</p>{/each}
        </details>
        <div class="actions"><button type="button" disabled={busy} onclick={() => reviewDialog.close()}>{t($locale, 'capability.cancel')}</button>{#if skillReview.pending}<button type="button" class="primary" disabled={busy} onclick={confirmSkillReview}>{t($locale, 'capability.useCore')}</button>{/if}</div>
    {/if}
</dialog>
<dialog class="github-dialog" use:ownDialog use:dialogBackdropDismiss={() => { if (githubInstallingSource === null) closeGithubInstall(); }} bind:this={githubDialog} oncancel={closeGithubInstall} aria-label={t($locale, 'capability.githubDialogTitle')}>
    <div class="github-modal" aria-busy={githubSearching || githubInstallingSource !== null}>
        <h2>{t($locale, 'capability.githubDialogTitle')}</h2>
        {#if githubError}<p class="error" role="alert">{githubError}</p>{/if}
        <form class="github-search-form" onsubmit={searchGithubSkills}>
            <label>
                {t($locale, 'capability.githubSearchLabel')}
                <div class="github-search-row">
                    <input type="search" bind:value={githubQuery} placeholder={t($locale, 'capability.githubSearchPlaceholder')} disabled={githubSearching || githubInstallingSource !== null} />
                    <button type="submit" disabled={githubSearching || githubInstallingSource !== null}>{t($locale, githubSearching ? 'capability.githubSearching' : 'capability.githubSearchAction')}</button>
                </div>
            </label>
        </form>
        {#if githubSearching}
            <p class="muted" role="status">{t($locale, 'capability.githubSearching')}</p>
        {:else if githubResults.length > 0}
            <ul class="github-results">
                {#each githubResults as item (item.repo)}
                    {@const safeUrl = safeExternalHttpUrl(item.url)}
                    <li class="github-result-item">
                        <div class="github-result-info">
                            <div class="github-result-head">
                                {#if safeUrl}
                                    <a href={safeUrl} target="_blank" rel="noopener noreferrer">{item.repo}</a>
                                {:else}
                                    <strong>{item.repo}</strong>
                                {/if}
                                <span class="github-stars muted"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2" /></svg>{item.stars.toLocaleString($locale)}</span>
                            </div>
                            {#if item.description}<p class="muted github-result-desc">{item.description}</p>{/if}
                        </div>
                        <button
                            type="button"
                            class="primary"
                            disabled={githubInstallingSource !== null}
                            onclick={() => void installGithubSkill(item.repo, undefined, item.default_branch || undefined)}
                        >
                            {t($locale, githubInstallingSource === item.repo ? 'capability.githubInstalling' : 'capability.githubInstallAction')}
                        </button>
                    </li>
                {/each}
            </ul>
        {:else if githubSearched}
            <p class="muted">{t($locale, 'capability.githubNoResults')}</p>
        {/if}
        <form class="github-direct-form" onsubmit={submitDirectGithubInstall}>
            <h3>{t($locale, 'capability.githubDirectHeading')}</h3>
            <label>
                {t($locale, 'capability.githubSourceLabel')}
                <input type="text" bind:value={githubSource} placeholder={t($locale, 'capability.githubSourcePlaceholder')} disabled={githubInstallingSource !== null} required />
            </label>
            <label>
                {t($locale, 'capability.githubPathLabel')}
                <input type="text" bind:value={githubSkillPath} placeholder={t($locale, 'capability.githubPathPlaceholder')} disabled={githubInstallingSource !== null} />
            </label>
            <div class="actions">
                <button type="button" disabled={githubInstallingSource !== null} onclick={closeGithubInstall}>{t($locale, 'capability.githubClose')}</button>
                <button type="submit" class="primary" disabled={githubInstallingSource !== null || !githubSource.trim()}>{t($locale, githubInstallingSource !== null && githubInstallingSource === githubSource.trim() ? 'capability.githubInstalling' : 'capability.githubInstallAction')}</button>
            </div>
        </form>
    </div>
</dialog>
{/if}
<style>
    .retained-settings:empty { display: none; }
    .notice button[aria-disabled="true"] { color: var(--muted); background: var(--panel); border-color: var(--border); cursor: progress; }
    .capabilities-toolbar .actions button,
    .page-header .actions button {
        border-radius: 8px;
        min-height: 32px;
        padding: 0 13px;
        font-size: 13px;
    }
    .capabilities-toolbar .actions button.primary:not(:disabled),
    .page-header .actions button.primary:not(:disabled),
    .capability-panel :global(button.primary:not(:disabled)) {
        background: var(--btn-primary-fill);
        border-color: var(--btn-primary-border);
        color: var(--btn-primary-fg);
        font-weight: 600;
        box-shadow: var(--primary-inset-shadow);
    }
    @media (hover: hover) {
        .capabilities-toolbar .actions button.primary:not(:disabled):hover,
        .page-header .actions button.primary:not(:disabled):hover,
        .capability-panel :global(button.primary:not(:disabled):hover) {
            background: var(--btn-primary-hover-fill);
            border-color: var(--btn-primary-hover-border);
            color: var(--btn-primary-fg);
        }
    }
    .capabilities-toolbar .actions button.primary:not(:disabled):active,
    .page-header .actions button.primary:not(:disabled):active,
    .capability-panel :global(button.primary:not(:disabled):active) {
        background: var(--btn-primary-pressed-fill);
        border-color: var(--btn-primary-hover-border);
        color: var(--btn-primary-fg);
    }
    .capability-filters { display: flex; gap: 10px; flex-wrap: wrap; align-items: center; }
    .capability-filters label { flex: 0 1 176px; min-width: 0; }
    .capability-filters label:first-child { flex: 1 1 220px; }
    .capability-filters input,
    .capability-filters select {
        border-radius: 8px;
        min-height: 34px;
        border: 1px solid var(--input-border);
        transition: border-color var(--motion-fast) ease, box-shadow var(--motion-fast) ease, background-color var(--motion-fast) ease;
    }
    .capability-filters input { padding-inline: 14px; }
    .capability-filters input:focus-visible,
    .capability-filters select:focus-visible {
        border-color: var(--info);
        box-shadow: 0 0 0 3px var(--focus-ring);
        outline: none;
    }
    .filter-caption { position: absolute; width: 1px; height: 1px; clip-path: inset(50%); overflow: hidden; }
    .category h2 { font-size: 13px; font-weight: 600; letter-spacing: 0.01em; color: var(--muted); }
    .category h2 .muted { font-size: 12px; margin-left: 5px; font-weight: 500; opacity: 0.8; }
    .category { display: grid; gap: 10px; margin-bottom: 24px; }
    .gallery { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(306px, 100%), 1fr)); gap: 12px; }
    .hosted-in-workspace { padding-top: 16px; gap: 14px; }
    .gallery .capability {
        padding: 15px 16px 11px;
        border: 1px solid var(--hairline);
        border-radius: 14px;
        align-content: stretch;
        transition: border-color var(--motion-base) ease, background-color var(--motion-base) ease, transform 180ms var(--motion-spring), box-shadow var(--motion-base) ease;
    }
    :global(:root[data-appearance='dark']) .gallery .capability {
        box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .gallery .capability {
            box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06);
        }
    }
    .gallery .capability:focus-within { border-color: var(--info); box-shadow: 0 0 0 3px var(--focus-ring); }
    @media (hover: hover) {
        .gallery .capability:has(.capability-open:hover) {
            border-color: color-mix(in srgb, var(--content) 20%, transparent);
            background: var(--surface-elevated);
            transform: translateY(-1px);
            box-shadow: 0 4px 14px -8px rgba(0, 0, 0, 0.14);
        }
        :global(:root[data-appearance='dark']) .gallery .capability:has(.capability-open:hover) {
            box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.09), 0 6px 18px -10px rgba(0, 0, 0, 0.45);
        }
        @media (prefers-color-scheme: dark) {
            :global(:root:not([data-appearance='light'])) .gallery .capability:has(.capability-open:hover) {
                box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.09), 0 6px 18px -10px rgba(0, 0, 0, 0.45);
            }
        }
    }
    .capability-panel :global(.card),
    .capability-panel :global(.expert-card),
    .capability-panel :global(.ct-card) {
        border-radius: 14px;
        border-color: var(--hairline);
    }
    @media (max-width: 760px) {
        .capability-filters label { flex: 1 1 90px; }
        .capability-filters label:first-child { flex: 2 1 130px; }
        .capabilities-toolbar > .tabs {
            flex-wrap: nowrap;
            overflow-x: auto;
            scrollbar-width: none;
            -webkit-overflow-scrolling: touch;
        }
        .capabilities-toolbar > .tabs::-webkit-scrollbar { display: none; }
        .capabilities-toolbar > .tabs button { flex: 0 0 auto; white-space: nowrap; padding-inline: 14px; }
    }
    .capabilities-toolbar { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; min-width: 0; padding-bottom: 2px; }
    .capabilities-toolbar > .tabs { max-width: 100%; flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; padding: 3px; gap: 2px; border-radius: 10px; }
    .capabilities-toolbar > .tabs::-webkit-scrollbar { display: none; }
    .capabilities-toolbar > .tabs button { flex: none; min-height: 30px; padding-inline: 14px; border-radius: 8px; font-size: 13px; font-weight: 500; }
    #capability-panel, .capability-panel { min-width: 0; }
    .capability-panel[hidden], .capability-list-panel[hidden] { display: none; }
    .capability-list-panel { display: contents; }
    .capability { text-align: start; min-width: 0; overflow-wrap: anywhere; padding: 16px 20px; gap: 6px; }

    .capability-open { display: grid; align-content: start; gap: 10px; white-space: normal; min-width: 0; text-align: start; border: 0; border-radius: 10px; background: transparent; box-shadow: none; padding: 2px 0; min-height: 0; }
    .capability-open:hover:not(:disabled),
    .capability-open:active:not(:disabled) { background: transparent; border-color: transparent; }
    .capability-open:focus-visible { outline: none; box-shadow: none; }
    .capability-title-row { display: flex; align-items: center; flex-wrap: nowrap; gap: 10px; }

    .capability-category { font-size: .8125rem; }
    .capability-switch { display: inline-flex; align-items: center; flex: none; padding: 0; min-height: 32px; }
    .capability .summary { font-size: 13px; font-weight: 400; line-height: 1.55; }
    .capability strong { font-size: 1rem; font-weight: 600; }
    .summary { display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
    fieldset { border: 0; padding: 0; margin: 0; min-width: 0; display: grid; gap: 12px; }
    textarea { width: 100%; resize: vertical; min-height: 72px; font: inherit; color: inherit; background: var(--input-bg); border: 1px solid var(--input-border); border-radius: var(--radius-control); padding: 12px; }
    @media (max-width: 560px) {
        .capability-row { gap: 8px; }
    }
    .instructions { font-family: ui-monospace, monospace; } .check { width: auto; }
    details { border-bottom: 1px solid var(--border); padding: 10px 0; overflow-wrap: anywhere; } summary { cursor: pointer; }
    .github-dialog { width: min(640px, calc(100vw - 32px)); }
    .github-modal { display: grid; gap: 16px; }
    .github-modal h2, .github-modal h3 { margin: 0; }
    .github-search-form, .github-direct-form { display: grid; gap: 10px; }
    .github-direct-form { border-top: 1px solid var(--border); padding-top: 14px; }
    .github-search-row { display: flex; gap: 8px; align-items: center; }
    .github-search-row input { flex: 1; min-width: 0; }
    .github-results { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; max-height: 260px; overflow-y: auto; }
    .github-result-item { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; padding: 14px 16px; border: 1px solid var(--glass-rim); border-radius: 14px; background: var(--panel); }
    .github-result-info { min-width: 0; flex: 1; display: grid; gap: 4px; }
    .github-result-head { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
    .github-result-head a { font-weight: 600; color: var(--content); text-decoration: none; overflow-wrap: anywhere; }
    .github-result-head a:hover { text-decoration: underline; }
    .github-stars { display: inline-flex; align-items: center; gap: 4px; font-size: .8125rem; white-space: nowrap; }
    .github-result-desc { margin: 0; font-size: .875rem; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .scope-disclosure {
        border: 1px solid var(--hairline);
        border-radius: 10px;
        background: color-mix(in srgb, var(--content) 3%, var(--surface));
        padding: 4px 12px;
        font-size: 13px;
    }
    .scope-disclosure-summary { cursor: pointer; color: var(--muted); user-select: none; min-height: 30px; padding-block: 4px; }
    .scope-disclosure-body { margin-top: 6px; padding: 8px 0 4px; border-top: 1px solid var(--hairline); display: grid; gap: 4px; }
    .scope-disclosure-body p { margin: 0; font-size: 12.5px; }
    .capability-icon {
        display: grid;
        place-items: center;
        flex: none;
        width: 36px;
        height: 36px;
        color: #8B6CE0;
        background: rgba(139, 108, 224, 0.11);
        border: 0;
        border-radius: 10px;
    }
    .capability-icon[data-tone='code'] {
        color: #4F6BED;
        background: rgba(79, 107, 237, 0.11);
    }
    .capability-icon[data-tone='research'] {
        color: #2A9D8F;
        background: rgba(42, 157, 143, 0.11);
    }
    .capability-icon[data-tone='writing'] {
        color: #D98A2B;
        background: rgba(217, 138, 43, 0.11);
    }
    .capability-icon[data-tone='other'] {
        color: #8B6CE0;
        background: rgba(139, 108, 224, 0.11);
    }
    :global(:root[data-appearance='dark']) .capability-icon[data-tone='code'] {
        color: #7C9BFF;
        background: rgba(124, 155, 255, 0.14);
    }
    :global(:root[data-appearance='dark']) .capability-icon[data-tone='research'] {
        color: #5CCBB8;
        background: rgba(92, 203, 184, 0.14);
    }
    :global(:root[data-appearance='dark']) .capability-icon[data-tone='writing'] {
        color: #EDB361;
        background: rgba(237, 179, 97, 0.14);
    }
    :global(:root[data-appearance='dark']) .capability-icon[data-tone='other'] {
        color: #B296FF;
        background: rgba(178, 150, 255, 0.14);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .capability-icon[data-tone='code'] {
            color: #7C9BFF;
            background: rgba(124, 155, 255, 0.14);
        }
        :global(:root:not([data-appearance='light'])) .capability-icon[data-tone='research'] {
            color: #5CCBB8;
            background: rgba(92, 203, 184, 0.14);
        }
        :global(:root:not([data-appearance='light'])) .capability-icon[data-tone='writing'] {
            color: #EDB361;
            background: rgba(237, 179, 97, 0.14);
        }
        :global(:root:not([data-appearance='light'])) .capability-icon[data-tone='other'] {
            color: #B296FF;
            background: rgba(178, 150, 255, 0.14);
        }
    }
    .capability-icon.connection {
        color: var(--success);
        background: color-mix(in srgb, var(--success) 12%, transparent);
    }
    .capability-title-row strong { flex: 1; min-width: 0; font-size: 14px; overflow-wrap: anywhere; }
    .capability-footer {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding-top: 8px;
        margin-top: 2px;
        border-top: 1px solid color-mix(in srgb, var(--hairline) 70%, transparent);
    }
    .capability-footer .capability-badge {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 0;
        border-radius: 0;
        background: transparent;
        border: 0;
        color: var(--muted);
        font-size: 12px;
        font-weight: 500;
        line-height: 1.4;
    }
    .capability-badge-icon {
        flex: none;
        opacity: 0.78;
    }
    .capability-row { display: grid; grid-template-rows: 1fr auto; gap: 8px; min-width: 0; }
</style>
