<script module lang="ts">
    import type { CapabilitySnapshot } from '../lib/capabilities';
    const capabilityEndpoint = '/api/agent/settings?view=capabilities';
    let cachedCapabilities: { revision: number; snapshot: CapabilitySnapshot } | undefined;
</script>

<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { navigateTabs, slideTabs } from '../lib/slideTabs';
    import McpLaunchEditor from '../components/McpLaunchEditor.svelte';
    import PluginOrigin from '../components/PluginOrigin.svelte';
    import { onMount, tick, untrack, type Snippet } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { relayTransportRevision } from '../lib/relayTransport';
    import { builtin, capabilitySnapshot, capabilityName, capabilityDraft, capabilityMutation, updatedCapability, capabilityCatalog, capabilitySections, restoredSkill, stdioMcp, CapabilityValidationError, type Capability, type CapabilityMode } from '../lib/capabilities';
    import { buildGithubSkillInstallPayload, parseGithubSkillInstallResponse, parseGithubSkillSearchResponse, type GithubSkillSearchResult } from '../lib/githubSkills';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, t } from '../lib/i18n';
    import { randomId } from '../lib/randomId';
    import { desktopPluginsChanged } from '../lib/desktopPluginPages';
    import { safeExternalHttpUrl } from '../lib/safeUrl';
    import { workspaceBeforeUnload, workspaceDialog, workspaceElements, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import CustomToolsAndToolsets from '../components/CustomToolsAndToolsets.svelte';
    import ExpertRoomManager from '../components/ExpertRoomManager.svelte';
    import HarnessPlugins from '../components/HarnessPlugins.svelte';
    import SearchField from '../components/SearchField.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import PageAction from '../components/PageAction.svelte';

    const api = workspacePageApi(unscopedApi), pageElements = workspaceElements(), ownDialog = workspaceDialog(), pageLocation = workspacePageLocation();
    const hostedInWorkspace = Boolean(pageLocation.key);
    const allTabs = ['skills', 'mcp', 'toolsets', 'experts', 'plugins'] as const;
    type CapabilityTab = typeof allTabs[number];
    const tabLabelKeys: Record<CapabilityTab, string> = { skills: 'capability.skills', mcp: 'capability.mcp', toolsets: 'customTools.tabTitle', experts: 'rooms.experts', plugins: 'plugin.title' };
    const builtInCategories = ['documents', 'data-analysis', 'design-presentations', 'communication', 'planning-automation', 'knowledge-research'] as const;

    const requestedTab = $derived.by((): CapabilityTab => {
        const url = pageLocation.read(), raw = url.searchParams.get('tab') ?? (url.pathname === '/experts' ? 'experts' : null);
        return allTabs.includes(raw as CapabilityTab) ? (raw as CapabilityTab) : 'skills';
    });
    let activeTab = $state<CapabilityTab>(untrack(() => requestedTab));
    let visitedTabs = $state<Record<CapabilityTab, boolean>>(untrack(() => ({
        skills: requestedTab === 'skills' || requestedTab === 'mcp', mcp: requestedTab === 'skills' || requestedTab === 'mcp',
        toolsets: requestedTab === 'toolsets', experts: requestedTab === 'experts', plugins: requestedTab === 'plugins',
    })));
    const plugins = $derived(activeTab === 'plugins'), experts = $derived(activeTab === 'experts'), toolsetsTab = $derived(activeTab === 'toolsets');
    /** The other tabs lend their actions to the title row on a phone and the tab row elsewhere. */
    const placed = $state<{ experts?: Snippet; plugins?: Snippet }>({});
    let viewportWidth = $state(window.innerWidth);
    const narrow = $derived(viewportWidth <= 760);
    const isCapabilityListTab = $derived(activeTab === 'skills' || activeTab === 'mcp');

    let confirmation = $state<ConfirmationHandle>(null!);
    let mode = $state<CapabilityMode>(untrack(() => (requestedTab === 'mcp' ? 'mcp' : 'skills')));
    $effect(() => {
        const next = requestedTab;
        if (next !== activeTab) { activeTab = next; if (next === 'skills' || next === 'mcp') mode = next; }
        visitedTabs[activeTab] = true;
        if (isCapabilityListTab && untrack(() => !settings && !refreshing)) void load();
    });

    let settings = $state.raw<CapabilitySnapshot | undefined>(
        cachedCapabilities && cachedCapabilities.revision === relayTransportRevision()
            ? cachedCapabilities.snapshot
            : undefined
    );
    let nameInput = $state<HTMLInputElement>();
    let skillReview = $state<{ expected_revision: number; pending: boolean; previous: unknown; current: Capability[] }>();
    let reviewDialog = $state<HTMLDialogElement>(null!), dialog = $state<HTMLDialogElement>(null!), githubDialog = $state<HTMLDialogElement>(null!);
    let retryButton = $state<HTMLButtonElement>();
    let searchInput = $state<HTMLInputElement>();
    const queries = $state({ skills: '', mcp: '' });
    let source = $state('all'), busy = $state(false), refreshing = $state(false), reviewLoading = $state(false);
    let error = $state(''), errorDetail = $state(''), dialogError = $state(''), dialogErrorDetail = $state(''), notice = $state('');
    let noticeParams = $state<Record<string, string | number>>({});
    let original = $state<Capability>(), selected = $state<number | null>(null), draft = $state(capabilityDraft({ name: '' }));
    const editorConflict = $derived(dialogError === 'capability.conflict');
    const editorBusy = $derived(busy || (editorConflict && refreshing));
    // The editor's index and revision belong to the snapshot that opened it. A background
    // refresh may reorder this list, but must not silently move the write to another row.
    let editorBaseline: CapabilitySnapshot | undefined;
    let pluginsChanged = $state(false);
    $effect(() => {
        if (!pluginsChanged || !isCapabilityListTab || !pageLocation.active() || original || refreshing || busy) return;
        pluginsChanged = false;
        void load();
    });
    let githubQuery = $state(''), githubResults = $state<GithubSkillSearchResult[]>([]), githubSearched = $state(false), githubSearching = $state(false);
    let githubInstallingSource = $state<string | null>(null), githubSource = $state(''), githubSkillPath = $state(''), githubError = $state('');
    let githubSearchRead: AbortController | undefined, read: AbortController | undefined, reviewRead: AbortController | undefined, disposed = false;

    const isBuiltIn = (item: Capability) => builtin(item) || item.isBuiltIn === true || item.source === 'built-in';
    const displayName = (item: Capability) => item.localized?.display_name?.[$locale] || capabilityName(item, t($locale, 'capability.unnamed'));
    function skillTone(item: Capability): 'code' | 'research' | 'writing' | 'other' {
        const key = `${item.id || ''} ${item.name || ''} ${item.category_id || ''}`.toLowerCase();
        if (/(code|debug|review|tdd|dev|test|git|refactor|workspace|engineer|programming)/.test(key)) return 'code';
        if (/(research|data|analy|knowledge|search|sql|metric|chart|insight)/.test(key)) return 'research';
        if (/(writ|summar|doc|meeting|polish|comm|design|present|note|mail|report)/.test(key)) return 'writing';
        return 'other';
    }
    function displayDescription(item: Capability): string {
        return String(item.localized?.summary?.[$locale] || item.description || item.summary || t($locale, 'capability.noDescription'));
    }
    const items = $derived(settings ? mode === 'skills' ? settings.skills : settings.mcp_servers : []);
    const hasEntries = $derived(items.length > 0);
    const identity = (item: Capability) => mode === 'skills' ? item.id : item.server_id;
    const search = $derived(queries[mode].trim().toLocaleLowerCase());
    const matchesSource = (item: Capability) => mode === 'mcp' || source === 'all' || (source === 'builtin') === isBuiltIn(item);
    const matchesSearch = (item: Capability) => !search ||
        `${displayName(item)} ${capabilityName(item)} ${displayDescription(item)} ${item.description || item.summary || ''} ${item.category_name || ''}`.toLocaleLowerCase().includes(search);
    const filtered = $derived(items.map((item, index) => ({ item, index })).filter(({ item }) => matchesSource(item) && matchesSearch(item)));
    const originalDraft = $derived(original && capabilityDraft(original));
    const dirty = $derived(!!originalDraft && (draft.name !== originalDraft.name || draft.enabled !== originalDraft.enabled ||
        draft.description !== originalDraft.description || draft.primary !== originalDraft.primary));
    const editorTitle = $derived(!original || selected !== null
        ? (original ? displayName(original) : '')
        : t($locale, mode === 'skills' ? 'capability.addSkill' : stdioMcp(original) ? 'capability.addLocalMcp' : 'capability.addMcp'));
    const sections = $derived.by(() => {
        if (mode === 'mcp') return capabilitySections(filtered, mode);
        return ([...builtInCategories, 'builtin', 'custom'] as const).map(id => ({
            id, titleKey: `capability.category.${id}`,
            entries: filtered.filter(({ item }) => !isBuiltIn(item) ? id === 'custom' : (builtInCategories.some(k => k === item.category_id) ? item.category_id : 'builtin') === id)
                .sort((a, b) => Number(isBuiltIn(b.item)) - Number(isBuiltIn(a.item)) || capabilityName(a.item).localeCompare(capabilityName(b.item))),
        })).filter(g => g.entries.length > 0);
    });

    function showError(cause: unknown, inDialog = false) {
        if (disposed) return;
        const conflict = cause instanceof ApiError && (cause.code === 'skill_settings_conflict' || cause.code === 'mcp_settings_conflict');
        const nextError = conflict ? 'capability.conflict' : cause instanceof CapabilityValidationError ? cause.key : 'capability.requestFailed';
        const offline = cause instanceof TypeError && !navigator.onLine;
        const nextDetail = conflict || offline || cause instanceof CapabilityValidationError ? '' : errorMessage(cause);
        if (inDialog) { dialogError = nextError; dialogErrorDetail = nextDetail; } else { error = nextError; errorDetail = nextDetail; }
    }
    // A refresh nobody asked for keeps the message about the user's last action.
    let readFailed = false;
    async function load(quiet = false) {
        if (refreshing || busy) return;
        read?.abort(); const controller = new AbortController(); read = controller; refreshing = true;
        try {
            const result = capabilitySnapshot(await api<unknown>(capabilityEndpoint, { signal: controller.signal }));
            if (!controller.signal.aborted) {
                const restoreResultFocus = !!retryButton && document.activeElement === retryButton;
                settings = result;
                cachedCapabilities = { revision: relayTransportRevision(), snapshot: result };
                if (!quiet || readFailed) error = errorDetail = '';
                readFailed = false;
                await tick();
                if (restoreResultFocus && !controller.signal.aborted && document.activeElement === document.body) pageElements.element('capability-panel')?.focus({ preventScroll: true });
            }
        } catch (cause) {
            if (!controller.signal.aborted) {
                if (cause instanceof ApiError && cause.code === 'skill_settings_review_required') { error = errorDetail = ''; await openSkillReview(); }
                else { readFailed = true; showError(cause); if (error === 'capability.requestFailed') error = 'capability.loadFailed'; }
            }
        } finally { refreshing = false; }
    }
    onCoreChange(['capabilities'], () => { if (isCapabilityListTab) return load(true); }, () => !!original || refreshing || busy);
    onMount(() => {
        if (isCapabilityListTab) void load();
        const invalidate = () => { pluginsChanged = true; };
        window.addEventListener(desktopPluginsChanged, invalidate);
        return () => {
            disposed = true;
            window.removeEventListener(desktopPluginsChanged, invalidate);
            read?.abort(); reviewRead?.abort(); githubSearchRead?.abort();
        };
    });

    function openGithubInstall() { if (!busy && settings && mode === 'skills') { githubError = notice = ''; noticeParams = {}; githubDialog.showModal(); } }
    function closeGithubInstall(event?: Event) {
        event?.preventDefault();
        if (githubInstallingSource !== null) return;
        githubSearchRead?.abort(); githubSearching = githubSearched = false; githubQuery = githubError = githubSource = githubSkillPath = ''; githubResults = []; githubDialog.close();
    }
    async function searchGithubSkills(event: SubmitEvent) {
        event.preventDefault();
        if (disposed || githubSearching || githubInstallingSource !== null) return;
        const trimmed = githubQuery.trim();
        if (!trimmed) { githubError = t($locale, 'capability.githubQueryRequired'); return; }
        githubSearchRead?.abort(); const controller = new AbortController(); githubSearchRead = controller; githubSearching = true; githubError = '';
        try {
            const payload = await api<unknown>(`/api/skills/github/search?q=${encodeURIComponent(trimmed)}&limit=10`, { signal: controller.signal });
            if (!disposed && !controller.signal.aborted) { githubResults = parseGithubSkillSearchResponse(payload); githubSearched = true; }
        } catch (cause) { if (!disposed && !controller.signal.aborted) githubError = errorMessage(cause); }
        finally { if (!disposed && githubSearchRead === controller) githubSearching = false; }
    }
    async function installGithubSkill(sourceValue: string, skillPath?: string, ref?: string) {
        if (disposed || githubInstallingSource !== null) return;
        const trimmed = sourceValue.trim();
        if (!trimmed) { githubError = t($locale, 'capability.githubSourceRequired'); return; }
        githubInstallingSource = trimmed; githubError = '';
        try {
            const response = await api<unknown>('/api/skills/github/install', { method: 'POST', body: JSON.stringify(buildGithubSkillInstallPayload({ source: trimmed, skillPath, ref })) });
            if (disposed) return;
            const installed = parseGithubSkillInstallResponse(response, trimmed);
            githubDialog.close(); githubSource = githubSkillPath = ''; githubInstallingSource = null;
            await load();
            if (!disposed) { notice = 'capability.githubInstalled'; noticeParams = { name: installed.name }; }
        } catch (cause) { if (!disposed) githubError = errorMessage(cause); }
        finally { if (!disposed) githubInstallingSource = null; }
    }
    async function edit(item?: Capability, index: number | null = null) {
        if (busy) return;
        try {
            const next = item ?? { name: t($locale, mode === 'skills' ? 'capability.newSkill' : 'capability.newMcp'), enabled: mode === 'skills', ...(mode === 'skills' ? { id: randomId(), category_id: 'custom' } : { server_id: randomId() }) };
            selected = index;
            editorBaseline = settings;
            original = next;
            draft = capabilityDraft(next);
            dialogError = dialogErrorDetail = notice = '';
            if (!dialog.open) dialog.showModal();
            await tick();
            if (index === null && dialog.open && matchMedia('(pointer: fine) and (min-width: 761px)').matches) {
                nameInput?.focus({ preventScroll: true });
                nameInput?.select();
            }
        } catch (cause) { showError(cause); }
    }
    function addLocalMcp() { try { edit({ server_id: randomId(), name: t($locale, 'capability.newMcp'), command: '', enabled: false }); } catch (cause) { showError(cause); } }
    async function openSkillReview() {
        if (disposed || reviewLoading) return;
        const controller = new AbortController(); reviewRead = controller; reviewLoading = true;
        try {
            const result = await api<typeof skillReview>('/api/agent/skill-settings-review', { signal: controller.signal });
            if (disposed || controller.signal.aborted) return;
            skillReview = result; await tick();
            if (!disposed && !controller.signal.aborted) reviewDialog.showModal();
        } catch (cause) { if (!controller.signal.aborted) showError(cause); }
        finally { if (!disposed) reviewLoading = false; }
    }
    async function confirmSkillReview() {
        if (!skillReview?.pending || busy) return;
        if (!await confirmation.ask({ title: t($locale, 'capability.reviewTitle'), description: t($locale, 'capability.reviewHint'), confirmLabel: t($locale, 'capability.useCore'), cancelLabel: t($locale, 'capability.cancel') }) || disposed) return;
        busy = true;
        try {
            await api('/api/agent/skill-settings-review', { method: 'POST', body: JSON.stringify({ expected_revision: skillReview.expected_revision, use_core_settings: true }) });
            if (disposed) return;
            reviewDialog.close(); skillReview = undefined; error = errorDetail = '';
        } catch (cause) { showError(cause); return; }
        finally { busy = false; }
        await load();
    }
    async function close(event?: Event, reopen = false) {
        event?.preventDefault(); if (editorBusy) return;
        if (dirty && !await confirmation.ask({ title: t($locale, 'capability.discardTitle'), description: t($locale, 'capability.discardBody'), confirmLabel: t($locale, 'capability.discard'), cancelLabel: t($locale, 'capability.keepEditing'), destructive: true })) return;
        if (disposed) return;
        const conflict = editorConflict;
        if (conflict && reopen) {
            // Keep the original draft visible until the reload actually succeeds.
            const id = original && identity(original);
            const tab = activeTab;
            await load();
            if (disposed || error || activeTab !== tab || !dialog.open) return;
            const index = items.findIndex(item => identity(item) === id);
            if (id && index >= 0) {
                await edit(items[index], index);
                if (pageLocation.active() && matchMedia('(pointer: fine) and (min-width: 761px)').matches) nameInput?.focus();
                return;
            }
        }
        dialog.close(); original = undefined; editorBaseline = undefined; dialogError = dialogErrorDetail = '';
        if (conflict && !reopen) await load();
    }
    async function persist(replacement?: Capability, inlineIndex?: number) {
        const inDialog = inlineIndex === undefined;
        const baseline = inDialog ? editorBaseline : settings;
        if (disposed || busy || !baseline || (inDialog && editorConflict)) return;
        const tab = activeTab;
        const savedId = inDialog && replacement && identity(replacement);
        let revealIndex = -1;
        read?.abort();
        busy = true; error = dialogError = dialogErrorDetail = notice = '';
        try {
            const result = capabilitySnapshot(await api<unknown>(capabilityEndpoint, { method: 'POST', body: JSON.stringify(capabilityMutation(baseline, mode, inlineIndex ?? selected, replacement)) }));
            if (disposed) return;
            settings = result;
            cachedCapabilities = { revision: relayTransportRevision(), snapshot: result };
            if (!hasEntries) { queries[mode] = ''; if (mode === 'skills') source = 'all'; }
            if (savedId && activeTab === tab) {
                // Use the Host's final identity and order, preserving filters that still match.
                revealIndex = items.findIndex(item => identity(item) === savedId);
                const saved = items[revealIndex];
                if (saved && !matchesSource(saved)) source = 'all';
                if (saved && !matchesSearch(saved)) queries[mode] = '';
            }
            if (inDialog) { dialog.close(); original = undefined; editorBaseline = undefined; }
            notice = replacement ? 'capability.saved' : 'capability.deleted';
        } catch (cause) {
            showError(cause instanceof CapabilityValidationError && cause.key === 'capability.loadFailed' ? new CapabilityValidationError('capability.requestFailed') : cause, inDialog);
            return;
        } finally { busy = false; }
        if (!inDialog) return;
        await tick();
        if (disposed || activeTab !== tab || !pageLocation.active() || dialog.open) return;
        const target = pageElements.query<HTMLButtonElement>(`.capability-open[data-index="${revealIndex}"]`);
        if (target) {
            target.focus({ preventScroll: true });
            target.closest('.capability')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
        } else if (document.activeElement === document.body) {
            pageElements.element('capability-panel')?.focus({ preventScroll: true });
        }
    }
    async function save(event: SubmitEvent) { event.preventDefault(); if (original && !busy) { try { await persist(updatedCapability(original, draft, mode)); } catch (cause) { showError(cause, true); } } }
    async function remove() {
        if (busy || !original || (mode === 'skills' && isBuiltIn(original))) return;
        if (!await confirmation.ask({ title: t($locale, 'capability.deleteTitle'), description: t($locale, 'capability.deleteBody'), confirmLabel: t($locale, 'capability.delete'), destructive: true }) || disposed) return;
        if (selected === null) { dialog.close(); original = undefined; dialogError = dialogErrorDetail = ''; return; }
        await persist();
    }
    async function restore() {
        if (busy || !original || mode !== 'skills') return;
        if (!await confirmation.ask({ title: t($locale, 'capability.restoreTitle'), description: t($locale, 'capability.restoreBody'), confirmLabel: t($locale, 'capability.restore') }) || disposed || !original) return;
        try { await persist(restoredSkill(original)); } catch (cause) { showError(cause, true); }
    }
    function clearFilters() {
        queries[mode] = '';
        if (mode === 'skills') source = 'all';
        searchInput?.focus();
    }

    function switchTab(next: CapabilityTab) {
        if (activeTab === next) return;
        activeTab = next; visitedTabs[next] = true;
        if (next === 'skills' || next === 'mcp') { mode = next; notice = ''; if (settings) error = errorDetail = ''; else void load(); }
        const url = pageLocation.read(); url.searchParams.set('tab', next); pageLocation.replace(url);
    }
    const beforeUnload = workspaceBeforeUnload(() => Boolean(dirty || (busy && original)));
</script>

<svelte:window bind:innerWidth={viewportWidth} onbeforeunload={beforeUnload} />
<svelte:head>{#if pageLocation.active()}<title>{t($locale, plugins ? 'plugin.title' : experts ? 'rooms.experts' : toolsetsTab ? 'customTools.tabTitle' : 'shell.quickNav.expertsSkills')} — Nola</title>{/if}</svelte:head>
<ConfirmationDialog bind:this={confirmation} />
{#snippet addAction()}
    <PageAction primary labelled={!hasEntries} label={t($locale, mode === 'skills' ? 'capability.addSkill' : 'capability.addMcp')}
        data-testid="capability-add" disabled={busy || !settings} onclick={() => edit()} />
{/snippet}
{#snippet listActions()}
    {#if !hasEntries}{@render addAction()}{/if}
    {#if mode === 'skills'}
        <PageAction icon="download" labelled={!hasEntries} label={t($locale, 'capability.githubInstallButton')} disabled={busy || !settings} onclick={openGithubInstall} />
    {:else}
        <PageAction icon="host" labelled={!hasEntries} label={t($locale, 'capability.addLocalMcp')} disabled={busy || !settings} onclick={addLocalMcp} />
    {/if}
    {#if hasEntries}{@render addAction()}{/if}
{/snippet}
<!-- An empty list keeps its actions in the middle of the page. -->
{#snippet tabActions()}{#if isCapabilityListTab}{#if hasEntries}{@render listActions()}{/if}{:else}{@render (activeTab === 'experts' ? placed.experts : activeTab === 'plugins' ? placed.plugins : undefined)?.()}{/if}{/snippet}
{#snippet scopeInfo()}
    {@const separateApprovals = (settings?.execution_backends ?? []).filter(b => !b.capabilities.supports_permission_bridge)}
    <details class="scope-disclosure">
        <summary class="disclosure-toggle scope-disclosure-summary"><span>{t($locale, 'capability.executionScope')}</span></summary>
        <div class="scope-disclosure-body">
            <p>{t($locale, 'execution.scope.host')}</p>
            <p>{t($locale, 'execution.scope.child')}</p>
            {#if separateApprovals.length}
                <p>{t($locale, 'execution.scope.noApprovalBridge')}</p>
                <p><strong>{new Intl.ListFormat($locale).format(separateApprovals.map(b => b.display_name))}</strong></p>
            {/if}
        </div>
    </details>
{/snippet}
{#if !hostedInWorkspace}
<header class="page-header">
    <div><h1>{t($locale, 'shell.quickNav.expertsSkills')}</h1><p class="muted">{t($locale, 'capability.subtitle')}</p></div>
    {#if narrow}<div class="page-actions">{@render tabActions()}</div>{/if}
</header>
{/if}
<div class="content management-content" class:hosted-in-workspace={hostedInWorkspace}>
    <div class="capabilities-toolbar">
        <div class="tabs" use:slideTabs={activeTab} role="tablist" aria-label={t($locale, 'capability.type')}>
            {#each allTabs as value (value)}
                <button type="button" id="capability-{value}" role="tab" aria-selected={activeTab === value}
                    aria-controls={value === 'skills' || value === 'mcp' ? 'capability-panel' : `capability-panel-${value}`}
                    tabindex={activeTab === value ? 0 : -1} onkeydown={navigateTabs} onclick={() => switchTab(value)}>
                    {#if value === 'toolsets'}
                        <span class="tools-full">{t($locale, tabLabelKeys[value])}</span>
                        <span class="tools-compact">{t($locale, 'capability.compactTools')}</span>
                    {:else}{t($locale, tabLabelKeys[value])}{/if}
                </button>{' '}
            {/each}
        </div>
        {#if hostedInWorkspace || !narrow}<div class="page-actions">{@render tabActions()}</div>{/if}
    </div>
    <div class="capability-panel" role="tabpanel" id="capability-panel-plugins" aria-labelledby="capability-plugins" hidden={!plugins}>
        {#if visitedTabs.plugins}<HarnessPlugins place={actions => { placed.plugins = actions; }} />{/if}
    </div>
    <div class="capability-panel" role="tabpanel" id="capability-panel-experts" aria-labelledby="capability-experts" hidden={!experts}>
        {#if visitedTabs.experts}<ExpertRoomManager standalone place={actions => { placed.experts = actions; }} />{/if}
    </div>
    <div class="capability-panel" role="tabpanel" id="capability-panel-toolsets" aria-labelledby="capability-toolsets" hidden={!toolsetsTab}>
        {#if visitedTabs.toolsets}<CustomToolsAndToolsets />{/if}
    </div>
    <div class="capability-list-panel" hidden={!isCapabilityListTab}>
        {#if hasEntries}{@render scopeInfo()}{/if}
        <div class="retained-settings">{#if skillReview?.pending || settings?.skill_settings_backup_key}<button type="button" disabled={busy || reviewLoading} aria-busy={reviewLoading} onclick={openSkillReview}>{t($locale, 'capability.reviewTitle')}</button>{/if}</div>
        {#if skillReview?.pending}<p class="notice" role="status">{t($locale, 'capability.reviewHint')}</p>{/if}
        {#if hasEntries}
            <div class="capability-filters">
                <SearchField bind:input={searchInput} bind:value={queries[mode]} label={t($locale, 'capability.search')} placeholder={t($locale, 'capability.searchHint')} />
                {#if mode === 'skills'}<label><span class="sr-only">{t($locale, 'capability.source')}</span><select bind:value={source}><option value="all">{t($locale, 'capability.all')}</option><option value="builtin">{t($locale, 'capability.builtin')}</option><option value="custom">{t($locale, 'capability.custom')}</option></select></label>{/if}
            </div>
        {/if}
        {#if error}<div class="notice error" role="alert">{t($locale, error, { detail: errorDetail })} <button type="button" bind:this={retryButton} onclick={() => void load()} aria-disabled={refreshing || busy}>{t($locale, 'capability.reload')}</button></div>{/if}
        {#if notice}<p role="status">{t($locale, notice, noticeParams)}</p>{/if}
        <div id="capability-panel" role="tabpanel" tabindex="-1" aria-labelledby="capability-{mode}" aria-busy={refreshing || busy}>
            {#if !settings && refreshing}<p role="status">{t($locale, 'capability.loading')}</p>{:else if settings}
                {#each sections as section (section.id)}
                <section class="category" aria-label={t($locale, section.titleKey)}>
                    <h2>{t($locale, section.titleKey)} <span class="muted">{section.entries.length.toLocaleString($locale)}</span></h2>
                    <div class="gallery">{#each section.entries as { item, index } (identity(item) || item)}
                        <div class="card capability"><div class="capability-row">
                            <button type="button" class="capability-open" data-index={index} onclick={() => edit(item, index)} disabled={busy}>
                                <span class="capability-title-row">
                                    <span class="capability-icon" class:connection={mode === 'mcp'} data-tone={mode === 'skills' ? skillTone(item) : undefined}><PrototypeIcon name={mode === 'mcp' ? conceptIcons.mcp : conceptIcons.capabilities} size={17} /></span>
                                    <strong>{displayName(item)}</strong>
                                </span>
                                <span class="summary muted">{displayDescription(item)}</span>
                                {#if item.category_name}<span class="capability-category muted">{item.category_name}</span>{/if}
                            </button>
                            <div class="capability-footer">
                                {#if item.plugin_id || String(item.id ?? '').startsWith('plugin:') || String(item.server_id ?? '').startsWith('plugin:')}
                                    <PluginOrigin id={item.id ?? item.server_id} owner={item.plugin_id}/>
                                {:else}
                                <span class="capability-badge">
                                    <svg class="capability-badge-icon" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                        {#if isBuiltIn(item)}<path d="M12 2 3 7v10l9 5 9-5V7l-9-5Z" /><path d="M12 22V12M12 12 3 7M12 12l9-5" />{:else}<path d="M12 20h9" /><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" />{/if}
                                    </svg>
                                    <span>{t($locale, isBuiltIn(item) ? 'capability.builtin' : 'capability.custom')}</span>
                                </span>
                                <label class="capability-switch"><input type="checkbox" role="switch" aria-label={displayName(item)} checked={item.enabled !== false} disabled={busy} onchange={event => { const next = event.currentTarget.checked; event.currentTarget.checked = item.enabled !== false; void persist({ ...item, enabled: next }, index); }} /></label>
                                {/if}
                            </div>
                        </div></div>
                    {/each}</div>
                </section>
                {:else}
                    {#if hasEntries}
                        <div class="capability-empty">
                            <span class="nola-empty-icon" aria-hidden="true"><PrototypeIcon name="search" size={20} /></span>
                            <h2 aria-live="polite">{t($locale, 'capability.noMatches')}</h2>
                            {#if mode === 'skills'}<p>{t($locale, 'capability.noMatchesHint')}</p>{/if}
                            <button type="button" onclick={clearFilters}>{t($locale, 'activity.clear_filters')}</button>
                        </div>
                    {:else if !error}
                        <div class="capability-empty">
                            <span class="nola-empty-icon" aria-hidden="true">
                                <PrototypeIcon name={mode === 'mcp' ? conceptIcons.mcp : conceptIcons.capabilities} size={22} />
                            </span>
                            <h2>{t($locale, mode === 'mcp' ? 'capability.noMcp' : 'capability.noSkills')}</h2>
                            {#if mode === 'mcp'}<p>{t($locale, 'capability.mcpHelp')}</p>{/if}
                            <div class="actions">{@render listActions()}</div>
                        </div>
                    {/if}
                {/each}
            {/if}
        </div>
        {#if !hasEntries && settings}{@render scopeInfo()}{/if}
    </div>
</div>
{#if isCapabilityListTab}
<dialog class="capability-editor" use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void close(); }}
    bind:this={dialog} oncancel={close} aria-label={editorTitle}>
    {#if original}
        {@const pluginOwned = Boolean(original.plugin_id) || String(original.id ?? '').startsWith('plugin:') || String(original.server_id ?? '').startsWith('plugin:')}
        {@const locked = pluginOwned || (mode === 'skills' && isBuiltIn(original))}
        <form onsubmit={save} aria-busy={editorBusy}>
            <h2>{editorTitle}</h2>
            <div class="editor-fields">
                <fieldset disabled={editorBusy || pluginOwned}>
                    <label>
                        {t($locale, 'capability.name')}
                        <input bind:this={nameInput} bind:value={draft.name} readonly={locked} required />
                    </label>
                    {#if mode === 'mcp'}
                        {#if stdioMcp(original)}
                            <McpLaunchEditor bind:value={draft.primary} />
                        {:else}
                            <label>
                                {t($locale, 'capability.endpoint')}
                                <input type="url" bind:value={draft.primary} placeholder="https://example.com/mcp" spellcheck="false" required />
                            </label>
                        {/if}
                    {/if}
                    <label>
                        {t($locale, mode === 'skills' ? 'capability.description' : 'capability.optionalDescription')}
                        <textarea bind:value={draft.description} required={mode === 'skills'} rows="2" readonly={locked}></textarea>
                    </label>
                    {#if mode === 'skills'}
                        <label>
                            {t($locale, 'capability.content')}
                            <textarea class="instructions" required bind:value={draft.primary} rows="10"></textarea>
                        </label>
                        <small>{t($locale, 'capability.characterCount', { count: draft.primary.length.toLocaleString($locale) })}</small>
                    {/if}
                    <label class="enable-setting">
                        <span>{t($locale, 'capability.enable')}</span>
                        <input type="checkbox" role="switch" bind:checked={draft.enabled} />
                    </label>
                    <p class="enable-hint">{t($locale, mode === 'mcp' ? 'capability.discoveryHint' : 'capability.permissionHint')}</p>
                </fieldset>
                {#if mode === 'mcp' && selected !== null}
                    <section class="capability-catalog">
                        <h3>{t($locale, 'capability.catalogTitle')}</h3>
                        <p class="muted">{original.protocol_version ? 'MCP ' + original.protocol_version : t($locale, 'capability.notDiscovered')}</p>
                        {#each capabilityCatalog(original).filter(group => group.entries.length) as group (group.key)}
                            <details open={group.entries.length <= 6}>
                                <summary class="disclosure-toggle">{t($locale, group.titleKey)} · {group.entries.length.toLocaleString($locale)}</summary>
                                {#each group.entries as entry}<p title={entry.description}>{entry.name}</p>{/each}
                            </details>
                        {/each}
                    </section>
                {/if}
            </div>
            {#if editorConflict && error}
                <p class="error" role="alert">{t($locale, error, { detail: errorDetail })}</p>
            {:else if dialogError}
                <p class="error" role="alert">{t($locale, dialogError, { detail: dialogErrorDetail })}</p>
            {/if}
            <div class="actions">
                {#if editorConflict}
                    <button type="button" disabled={editorBusy} onclick={() => close()}>{t($locale, 'capability.cancel')}</button>
                    <button type="button" class="primary" disabled={editorBusy} onclick={() => close(undefined, true)}>{t($locale, refreshing ? 'capability.loading' : 'capability.reload')}</button>
                {:else}
                    {#if pluginOwned}
                        <button type="button" class="primary" onclick={() => close()}>{t($locale, 'capability.cancel')}</button>
                    {:else}
                        {#if locked && typeof original.default_content === 'string'}
                            <button type="button" class="alternative" disabled={busy || (!dirty && original.content === original.default_content)} onclick={restore}>{t($locale, 'capability.restore')}</button>
                        {:else if selected !== null && !locked}
                            <button type="button" class="alternative danger" disabled={busy} onclick={remove}>{t($locale, 'capability.delete')}</button>
                        {/if}
                        <button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'capability.cancel')}</button>
                        <button type="submit" class="primary" disabled={busy || (selected !== null && !dirty)}>{t($locale, busy ? 'capability.saving' : 'capability.save')}</button>
                    {/if}
                {/if}
            </div>
        </form>
    {/if}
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
            {#each Object.entries(skillReview.previous as Record<string, unknown>) as [key, value]}<p>{key}{#if typeof value === 'boolean'} · {t($locale, value ? 'capability.enabled' : 'capability.disabled')}{:else if value && typeof value === 'object' && 'enabled' in value} · {t($locale, (value as { enabled?: boolean }).enabled === false ? 'capability.disabled' : 'capability.enabled')}{/if}</p>{/each}
        {:else}<p class="muted">{t($locale, 'capability.empty')}</p>{/if}
        <details><summary class="disclosure-toggle">{t($locale, 'capability.coreSettings')}</summary>{#each skillReview.current as item}<p>{displayName(item)} · {t($locale, item.enabled === false ? 'capability.disabled' : 'capability.enabled')}</p>{/each}</details>
        <div class="actions"><button type="button" disabled={busy} onclick={() => reviewDialog.close()}>{t($locale, 'capability.cancel')}</button>{#if skillReview.pending}<button type="button" class="primary" disabled={busy} onclick={confirmSkillReview}>{t($locale, 'capability.useCore')}</button>{/if}</div>
    {/if}
</dialog>
<dialog class="github-dialog" use:ownDialog use:dialogBackdropDismiss={() => { if (githubInstallingSource === null) closeGithubInstall(); }} bind:this={githubDialog} oncancel={closeGithubInstall} aria-label={t($locale, 'capability.githubDialogTitle')}>
    <div class="github-modal" aria-busy={githubSearching || githubInstallingSource !== null}>
        <h2>{t($locale, 'capability.githubDialogTitle')}</h2>
        {#if githubError}<p class="error" role="alert">{githubError}</p>{/if}
        <form class="github-search-form" onsubmit={searchGithubSkills}>
            <label>{t($locale, 'capability.githubSearchLabel')}
                <div class="github-search-row">
                    <input type="search" bind:value={githubQuery} placeholder={t($locale, 'capability.githubSearchPlaceholder')} disabled={githubSearching || githubInstallingSource !== null} />
                    <button type="submit" disabled={githubSearching || githubInstallingSource !== null}>{t($locale, githubSearching ? 'capability.githubSearching' : 'capability.githubSearchAction')}</button>
                </div>
            </label>
        </form>
        {#if githubSearching}<p class="muted" role="status">{t($locale, 'capability.githubSearching')}</p>
        {:else if githubResults.length > 0}
            <ul class="github-results">
                {#each githubResults as item (item.repo)}
                    {@const safeUrl = safeExternalHttpUrl(item.url)}
                    <li class="github-result-item">
                        <div class="github-result-info">
                            <div class="github-result-head">
                                {#if safeUrl}<a href={safeUrl} target="_blank" rel="noopener noreferrer">{item.repo}</a>{:else}<strong>{item.repo}</strong>{/if}
                                <span class="github-stars muted"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2" /></svg>{item.stars.toLocaleString($locale)}</span>
                            </div>
                            {#if item.description}<p class="muted github-result-desc">{item.description}</p>{/if}
                        </div>
                        <button type="button" class="primary" disabled={githubInstallingSource !== null} onclick={() => void installGithubSkill(item.repo, undefined, item.default_branch || undefined)}>{t($locale, githubInstallingSource === item.repo ? 'capability.githubInstalling' : 'capability.githubInstallAction')}</button>
                    </li>
                {/each}
            </ul>
        {:else if githubSearched}<p class="muted">{t($locale, 'capability.githubNoResults')}</p>{/if}
        <form class="github-direct-form" onsubmit={e => { e.preventDefault(); void installGithubSkill(githubSource, githubSkillPath); }}>
            <h3>{t($locale, 'capability.githubDirectHeading')}</h3>
            <label>{t($locale, 'capability.githubSourceLabel')}<input type="text" bind:value={githubSource} placeholder={t($locale, 'capability.githubSourcePlaceholder')} disabled={githubInstallingSource !== null} required /></label>
            <label>{t($locale, 'capability.githubPathLabel')}<input type="text" bind:value={githubSkillPath} placeholder={t($locale, 'capability.githubPathPlaceholder')} disabled={githubInstallingSource !== null} /></label>
            <div class="actions">
                <button type="button" disabled={githubInstallingSource !== null} onclick={closeGithubInstall}>{t($locale, 'capability.githubClose')}</button>
                <button type="submit" class="primary" disabled={githubInstallingSource !== null || !githubSource.trim()}>{t($locale, githubInstallingSource !== null && githubInstallingSource === githubSource.trim() ? 'capability.githubInstalling' : 'capability.githubInstallAction')}</button>
            </div>
        </form>
    </div>
</dialog>
{/if}
<style>
    /* Tabs offer up to two actions. A constant space beside the title keeps
       the tabs in one place when a title wraps on a small phone. */
    @media (max-width: 760px) {
        .page-header > .page-actions { display: flex; min-width: 96px; min-height: 44px; }
        .page-header:has(+ .content > .capability-panel:not([hidden]) > :global(.mgr-standalone.showing-detail)),
        .content:has(> .capability-panel:not([hidden]) > :global(.mgr-standalone.showing-detail)) > .capabilities-toolbar { display: none; }
        .content:has(> .capability-panel:not([hidden]) > :global(.mgr-standalone.showing-detail)) { padding-top: calc(4px + env(safe-area-inset-top, 0px)); }
    }
    .retained-settings:empty, .capability-panel[hidden], .capability-list-panel[hidden] { display: none; }
    .notice button[aria-disabled="true"] { color: var(--muted); background: var(--panel); border-color: var(--border); cursor: progress; }
    .capability-panel :global(button.primary:not(:disabled)) { background: var(--btn-primary-fill); border-color: var(--btn-primary-border); color: var(--btn-primary-fg); font-weight: 600; box-shadow: var(--primary-inset-shadow); }
    @media (hover: hover) {
        .capability-panel :global(button.primary:not(:disabled):hover) { background: var(--primary-hover-bg); border-color: var(--btn-primary-hover-border); color: var(--btn-primary-fg); }
        .gallery .capability:has(.capability-open:hover:not(:disabled)) {
            background: color-mix(in srgb, var(--content) 4%, var(--surface));
        }
    }
    .capability-panel :global(button.primary:not(:disabled):active) { background: var(--btn-primary-pressed-fill); border-color: var(--btn-primary-hover-border); color: var(--btn-primary-fg); }
    .capability-filters { display: flex; gap: 10px; flex-wrap: wrap; align-items: center; }
    .capability-filters > label { flex: 0 1 176px; min-width: 0; } .capability-filters > :global(.search-field) { flex: 1 1 220px; width: auto; }
    .capability-filters select { border-radius: 8px; min-height: 34px; border: 1px solid var(--input-border); transition: border-color var(--motion-fast) ease, box-shadow var(--motion-fast) ease, background-color var(--motion-fast) ease; }
    .capability-filters select:focus-visible { border-color: var(--info); box-shadow: 0 0 0 3px var(--focus-ring); outline: none; }
    .capability-empty {
        display: grid;
        grid-template-columns: minmax(0, 1fr);
        justify-items: center;
        gap: 12px;
        padding: clamp(44px, 12vh, 128px) 8px;
        text-align: center;
        overflow-wrap: anywhere;
    }
    .capability-empty h2, .capability-empty p { margin: 0; max-width: 45ch; text-wrap: balance; }
    .capability-empty h2 { font-size: var(--text-dialog); font-weight: 600; }
    .capability-empty p { font-size: var(--text-panel); line-height: 1.55; }
    .capability-empty .actions { justify-content: center; margin-top: 4px; min-width: 0; max-width: 100%; }
    .capability-empty button { min-height: var(--control-hit-size); max-width: 100%; white-space: normal; }
    .category { display: grid; gap: 10px; margin-bottom: 24px; }
    .category h2 { margin: 0; font-size: var(--text-section); font-weight: 600; color: var(--content); }
    .category h2 .muted { font-size: var(--text-detail); margin-inline-start: 6px; font-weight: 500; font-variant-numeric: tabular-nums; }
    .gallery { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(306px, 100%), 1fr)); gap: 12px; }
    .hosted-in-workspace { padding-top: 16px; gap: 14px; }
    .gallery .capability {
        min-width: 0;
        scroll-margin-block: 8px var(--mobile-navigation-clearance, 8px);
        padding: 0;
        border: 0;
        border-radius: var(--panel-radius);
        background: var(--surface);
        box-shadow: none;
        backdrop-filter: none;
        -webkit-backdrop-filter: none;
        transition: background-color var(--motion-fast) ease, transform 160ms ease, box-shadow 160ms ease;
    }
    .gallery .capability:hover { transform: translateY(-1px); box-shadow: 0 4px 14px rgb(0 0 0 / 0.06); }
    .capability-panel:not([hidden]),
    .capability-list-panel:not([hidden]) { animation: capTabReveal 180ms cubic-bezier(0.22, 1, 0.36, 1); }
    @keyframes capTabReveal { from { opacity: 0; transform: translateY(4px); } to { opacity: 1; transform: translateY(0); } }
    @media (prefers-reduced-motion: reduce) {
        .gallery .capability:hover { transform: none; }
        .capability-panel:not([hidden]),
        .capability-list-panel:not([hidden]) { animation: none; }
    }
    .gallery .capability:has(.capability-open:focus-visible) { outline: 2px solid var(--info); outline-offset: 2px; }
    .capabilities-toolbar {
        container: capabilityToolbar / inline-size;
        display: flex;
        align-items: center;
        justify-content: space-between;
        flex-wrap: wrap;
        gap: 12px;
        min-width: 0;
        padding-bottom: 2px;
    }
    .capabilities-toolbar > .tabs button {
        text-wrap: balance;
        hyphens: auto;
        outline-offset: -2px;
    }
    .tools-compact { display: none; }
    @container capabilityToolbar (max-width: 35rem) {
        /* Balance whole controls across lines when translated labels exceed
           the available width. A wrapped fifth tab must not span a row alone. */
        .capabilities-toolbar > .tabs { display: block; width: 100%; text-align: justify; text-align-last: justify; text-wrap: balance; font-size: 0; line-height: 0; }
        .capabilities-toolbar > .tabs button {
            display: inline-flex;
            align-items: center;
            justify-content: center;
            vertical-align: middle;
            padding-inline: clamp(3px, 1.1cqi, 8px);
            font-weight: 600;
            font-size: clamp(.75rem, 3.7cqi, .875rem);
            min-width: min(100%, max(44px, 18%));
            line-height: 1.3;
        }
        .tools-compact { display: inline; }
        .tools-full { display: none; }
    }
    #capability-panel, .capability-panel { min-width: 0; } .capability-list-panel { display: contents; }
    .capability-open {
        display: grid;
        align-content: start;
        gap: 8px;
        white-space: normal;
        overflow-wrap: anywhere;
        min-width: 0;
        text-align: start;
        border: 0;
        border-radius: var(--panel-radius) var(--panel-radius) 0 0;
        background: transparent;
        color: var(--content);
        box-shadow: none;
        padding: 16px 16px 12px;
    }
    .capability-open:hover:not(:disabled), .capability-open:active:not(:disabled) { background: transparent; border-color: transparent; }
    .capability-open:focus-visible { outline: none; box-shadow: none; }
    .capability-title-row { display: flex; align-items: center; flex-wrap: nowrap; gap: 10px; }
    .capability-title-row strong { flex: 1; min-width: 0; font-size: var(--text-panel, 0.875rem); font-weight: 600; line-height: 1.35; letter-spacing: -0.008em; overflow-wrap: anywhere; }
    .capability-category { font-size: .8125rem; } .capability-switch { display: inline-flex; align-items: center; flex: none; padding: 0; min-height: 32px; }
    .capability .summary { font-size: var(--text-panel); font-weight: 400; line-height: 1.5; }
    .summary { display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
    .capability-editor { --editor-inset: clamp(16px, 4vw, 24px); padding: 0; overflow: hidden; }
    .capability-editor form { display: flex; flex-direction: column; gap: 0; max-height: calc(100dvh - 34px); }
    .capability-editor h2 { padding: 18px var(--editor-inset) 12px; max-height: 20dvh; overflow: auto; flex: none; }
    .editor-fields { min-height: 0; padding: 4px var(--editor-inset) 18px; overflow: auto; overscroll-behavior: contain; scroll-padding-block: 8px; }
    .editor-fields label { gap: 6px; font-weight: 550; }
    .editor-fields input, .editor-fields textarea { font-weight: 400; }
    .editor-fields input:not([type="checkbox"]) { min-height: var(--control-hit-size); }
    .enable-setting { display: flex; align-items: center; justify-content: space-between; min-height: var(--control-hit-size); padding: 10px 0 0; border-radius: 0; border-top: 1px solid var(--row-divider); cursor: pointer; }
    .enable-hint { font-size: var(--text-panel); line-height: 1.5; margin: -6px 0 0; }
    .capability-catalog { margin-top: 16px; padding-top: 16px; border-top: 1px solid var(--row-divider); }
    .capability-catalog h3 { font-size: var(--text-section); margin: 0; }
    .capability-editor .error { padding: 8px var(--editor-inset); max-height: 22dvh; overflow: auto; margin: 0; font-size: var(--text-panel); flex: none; }
    .capability-editor .actions { flex: none; border-top: 1px solid var(--row-divider); padding: 14px var(--editor-inset); }
    .capability-editor .actions button { min-width: 74px; min-height: var(--control-hit-size); }
    .capability-editor .alternative { margin-inline-end: auto; }
    fieldset { border: 0; padding: 0; margin: 0; min-width: 0; display: grid; gap: 12px; }
    textarea { width: 100%; resize: vertical; min-height: 72px; font: inherit; color: inherit; background: var(--input-bg); border: 1px solid var(--input-border); border-radius: var(--radius-control); padding: 12px; }
    .instructions { font-family: ui-monospace, monospace; }
    details { border-bottom: 1px solid var(--border); padding: 10px 0; overflow-wrap: anywhere; } summary { cursor: pointer; }
    .github-dialog { width: min(640px, calc(100vw - 32px)); } .github-modal { display: grid; gap: 16px; } .github-modal h2, .github-modal h3 { margin: 0; }
    .github-search-form, .github-direct-form { display: grid; gap: 10px; } .github-direct-form { border-top: 1px solid var(--border); padding-top: 14px; }
    .github-search-row { display: flex; gap: 8px; align-items: center; } .github-search-row input { flex: 1; min-width: 0; }
    .github-results { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; max-height: 260px; overflow-y: auto; }
    .github-result-item { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; padding: 14px 16px; border: 1px solid var(--glass-rim); border-radius: 14px; background: var(--panel); }
    .github-result-info { min-width: 0; flex: 1; display: grid; gap: 4px; } .github-result-head { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
    .github-result-head a { font-weight: 600; color: var(--content); text-decoration: none; overflow-wrap: anywhere; } .github-result-head a:hover { text-decoration: underline; }
    .github-stars { display: inline-flex; align-items: center; gap: 4px; font-size: .8125rem; white-space: nowrap; }
    .github-result-desc { margin: 0; font-size: .875rem; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .scope-disclosure { border: 0; border-radius: var(--field-radius); background: var(--group-bg); padding: 0 14px; font-size: var(--text-panel); }
    .scope-disclosure-summary { display: flex; align-items: center; width: 100%; color: var(--content); cursor: pointer; font-weight: 550; user-select: none; min-height: 44px; padding-block: 6px; }
    .scope-disclosure-body { padding: 10px 0 14px; border-top: 1px solid var(--row-divider); display: grid; gap: 6px; } .scope-disclosure-body p { margin: 0; font-size: var(--text-panel); line-height: 1.55; color: var(--content); }
    .capability-icon { display: grid; place-items: center; flex: none; width: 36px; height: 36px; color: var(--tone-other-fg); background: var(--tone-other-bg); border: 0; border-radius: 10px; }
    .capability-icon[data-tone='code'] { color: var(--tone-code-fg); background: var(--tone-code-bg); }
    .capability-icon[data-tone='research'] { color: var(--tone-research-fg); background: var(--tone-research-bg); }
    .capability-icon[data-tone='writing'] { color: var(--tone-writing-fg); background: var(--tone-writing-bg); }
    .capability-icon.connection { color: var(--success); background: color-mix(in srgb, var(--success) 12%, transparent); }
    .capability-footer { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-inline: 16px; padding-block: 4px 6px; border-top: 1px solid var(--row-divider); }
    .capability-footer .capability-badge { display: inline-flex; align-items: center; gap: 5px; padding: 0; border-radius: 0; background: transparent; border: 0; color: var(--muted); font-size: var(--text-caption); font-weight: 500; line-height: 1.4; }
    .capability-badge-icon { flex: none; opacity: 0.78; }
    .capability-row { display: grid; grid-template-rows: 1fr auto; min-width: 0; }
    @media (pointer: coarse), (max-width: 760px) {
        .capabilities-toolbar > .tabs button,
        .capability-filters select, .capability-switch { min-height: 44px; }
        .capability-editor { --control-hit-size: 44px; }
        .editor-fields textarea, .editor-fields input:not([type="checkbox"]) { font-size: 1rem; }
        .capability-editor .actions button { min-width: min(66px, 28%); padding-inline: 10px; }
    }
    @media (max-width: 760px) {
        .page-header p { display: none; }
        .capability-empty { gap: 10px; padding-block: clamp(12px, 35dvh - 230px, 68px); }
        .capability-filters > label { flex: 1 1 90px; } .capability-filters > :global(.search-field) { flex: 2 1 130px; }
        /* One grouped list with the switch at the end of each row. */
        .gallery { gap: 0; overflow: hidden; border-radius: var(--panel-radius); background: var(--surface); }
        .gallery .capability, .gallery .capability:hover { border-radius: 0; background: transparent; transform: none; box-shadow: none; }
        .gallery .capability + .capability { border-top: 1px solid var(--row-divider); }
        .capability-row { grid-template: auto / minmax(0, 1fr) auto; }
        .capability-open { gap: 2px; border-radius: 0; padding: 12px 8px 12px 14px; }
        .capability-open > :not(.capability-title-row) { padding-inline-start: 46px; }
        .capability-footer { align-self: center; margin-inline: 0 14px; padding: 0; border: 0; }
        .capability-footer .capability-badge { display: none; }
        .github-result-item { flex-wrap: wrap; }
        .github-result-info { flex: 1 1 min(192px, 100%); }
    }
    @media (max-width: 760px) and (max-height: 660px) {
        .capability-empty .nola-empty-icon { display: none; }
    }
</style>
