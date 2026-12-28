<script module lang="ts">
    import { automationCapabilities, type Automation } from '../lib/automations';
    let cachedActions: Automation[] = [], cachedCapabilities = automationCapabilities(null), cachedLoaded = false;
</script>

<script lang="ts">
    import { onMount, tick } from 'svelte';
    import { api as unscopedApi, ApiError } from '../lib/api';
    import {
        automationEditDraft, automationEditRequest, automationCanEdit, isAbsoluteWorkspaceRoot, parseAutomationSkills,
        automationFormats, automationFrequencies, automationFrequencyNeedsTime, automationPermissionProfiles,
        automationCapabilityDomains, defaultApprovedCapabilitiesForFormat, automationFormatKnown, parseAutomations,
        newAutomationDraft, automationCreateRequest, automationScript, sameAutomationRevision, automationKnown,
        automationNeedsAuthorization, automationCanRun, automationHistoryLink, automationWeekday, automationRunIntent,
        parseStoredAutomationRunIntent, automationRunResponse, automationExecutionSpec, automationRunConversationLink,
        type AutomationCapabilityDomain, type AutomationRunIntent, type AutomationSkill,
    } from '../lib/automations';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { parseSources, type DataSource } from '../lib/dataSources';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, t } from '../lib/i18n';
    import { slideTabs } from '../lib/slideTabs';
    import { pushToast } from '../lib/toast';
    import { workspacePageApi, workspaceUnloadScope, workspacePageLocation, workspaceDialog } from '../lib/workspacePageLocation';
    import ActionDisclosure from '../components/ActionDisclosure.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';

    let { embedded = false }: { embedded?: boolean } = $props();
    const api = workspacePageApi(unscopedApi), acceptsWorkspaceUnload = workspaceUnloadScope(), pageLocation = workspacePageLocation(), ownDialog = workspaceDialog();
    const hostedInWorkspace = Boolean(pageLocation.key), workspaceHintId = $props.id(), filters = ['all', 'enabled', 'disabled', 'pending'] as const;

    let confirmation: ConfirmationHandle;
    let actions = $state<Automation[]>(cachedActions), capabilities = $state(cachedCapabilities), loaded = $state(cachedLoaded);
    let busy = $state(false), refreshing = $state(false), error = $state(''), loadFailed = $state(false), notice = $state('');
    let runConversationHref = $state<string>(), query = $state(''), filter = $state<(typeof filters)[number]>('all');
    let draft = $state(newAutomationDraft()), capabilitiesCustomized = $state(false), hostDefaultWorkspace = $state('');
    let workspaceInput = $state<HTMLInputElement>(), searchInput = $state<HTMLInputElement>(), workspaceInvalid = $state(false);
    let workspaceEdited = false;
    let draftBaseline = $state(''), creating = $state(false), editing = $state<Automation>(), revisionConflict = $state(false);
    let skills = $state<AutomationSkill[]>([]), skillsFailed = $state(false), skillsLoading = $state(false);
    let availableDataSources = $state<DataSource[]>([]), sourceRequest = 0, sourceStatus = $state<'loading' | 'ready' | 'failed'>('loading');
    let formElement = $state<HTMLFormElement>(), editorDialog = $state<HTMLDialogElement>(), authDialog = $state<HTMLDialogElement>();
    let editorOpener: HTMLElement | undefined, authorizing = $state<Automation>(), authCapabilities = $state<AutomationCapabilityDomain[]>([]), authError = $state('');
    let disposed = false, controller: AbortController | undefined;

    const selectableSources = $derived(availableDataSources.filter(source => source.accessPolicy !== 'blocked'));
    const missingSource = $derived(sourceStatus === 'ready' && !!draft.source && !selectableSources.some(ds => ds.id === draft.source));
    const sourcesByFormat = new Map<string, string>();
    const sourceName = (action: Automation) => action.format === 'data_source'
        ? availableDataSources.find(source => source.id === action.url)?.name ?? t($locale, 'automation.format.data_source')
        : action.url;
    const sourceBlocked = $derived(draft.format === 'data_source' && (sourceStatus !== 'ready' || missingSource || !draft.source));
    const toggleDomain = (list: AutomationCapabilityDomain[], cap: AutomationCapabilityDomain) => list.includes(cap) ? list.filter(i => i !== cap) : [...list, cap];
    const visible = $derived(actions.filter(a => (!query.trim() || `${a.name} ${a.url} ${a.format} ${t($locale, `automation.format.${a.format}`)}`.toLocaleLowerCase($locale).includes(query.trim().toLocaleLowerCase($locale))) && (filter === 'all' || (filter === 'pending' ? automationNeedsAuthorization(a) : a.enabled === (filter === 'enabled')))));

    // Management opens in another tab. Only that round trip warrants a fresh
    // read on return, and its mutations cannot invalidate this tab's cache.
    let awaitingSourceManager = false;
    function resumeSourceSelection() {
        if (!awaitingSourceManager || document.hidden) return;
        awaitingSourceManager = false;
        if (creating && draft.format === 'data_source' && pageLocation.active()) void loadDataSources();
    }
    async function loadDataSources() {
        const request = ++sourceRequest; sourceStatus = 'loading';
        try {
            const options = creating && draft.format === 'data_source' ? { cache: 'no-store' as const } : {};
            const next = parseSources(await api('/api/data-sources', options));
            if (!disposed && request === sourceRequest) { availableDataSources = next; sourceStatus = 'ready'; }
        }
        catch { if (!disposed && request === sourceRequest) { availableDataSources = []; sourceStatus = 'failed'; } }
    }
    async function refreshSkills() {
        if (skillsLoading) return;
        skillsLoading = true; skillsFailed = false;
        try { const next = parseAutomationSkills(await api('/api/automation-skills')); if (!disposed) skills = next; }
        catch { if (!disposed) { skillsFailed = true; skills = []; } }
        finally { if (!disposed) skillsLoading = false; }
    }
    function handleFormatChange(format: string) {
        if (draft.format === format) return;
        awaitingSourceManager = false;
        // A path, query, data source and outbound URL are distinct inputs.
        sourcesByFormat.set(draft.format, draft.source);
        draft.format = format;
        draft.source = sourcesByFormat.get(format) ?? '';
        sourcesByFormat.delete(format);
        if (format === 'data_source') void loadDataSources();
        if (!editing && !capabilitiesCustomized) draft.approvedCapabilities = defaultApprovedCapabilitiesForFormat(format);
    }

    function hasDraftEdits() {
        return JSON.stringify(draft) !== draftBaseline || Array.from(sourcesByFormat.values()).some(Boolean);
    }
    function toggleCapability(cap: AutomationCapabilityDomain) { capabilitiesCustomized = true; draft.approvedCapabilities = toggleDomain(draft.approvedCapabilities, cap); }
    async function openAuthorizeDialog(action: Automation) {
        if (disposed) return;
        authorizing = structuredClone($state.snapshot(action));
        authCapabilities = action.approvedCapabilities ? [...action.approvedCapabilities] : defaultApprovedCapabilitiesForFormat(action.format);
        authError = ''; await tick();
        if (!disposed && authDialog && !authDialog.open) authDialog.showModal();
    }
    async function closeAuthorizeDialog(event?: Event) {
        event?.preventDefault(); if (busy) return;
        if (authDialog?.open) authDialog.close();
        authorizing = undefined; authCapabilities = []; authError = ''; await tick();
        if (!disposed && pageLocation.active()) editorOpener?.focus();
    }
    async function confirmAuthorization() {
        if (!authorizing || busy) return;
        const target = authorizing, script = target.format === 'script';
        if (script && (!automationScript(target) || !authCapabilities.includes('shell'))) return;
        busy = true; authError = error = notice = ''; runConversationHref = undefined;
        try {
            const result = await api<{ success?: boolean }>(`/api/scheduled-actions/${encodeURIComponent(target.id)}/${script ? 'approve-script' : 'authorize'}`, {
                method: 'POST', body: JSON.stringify({ approvedCapabilities: [...authCapabilities], confirmSafety: script, enable: true, expectedRevision: target.revision }),
            });
            if (result.success !== true) throw new Error();
            if (!disposed) {
                if (authDialog?.open) authDialog.close();
                authorizing = undefined; authCapabilities = []; notice = 'automation.authorized'; pushToast(t($locale, notice), 'success');
            }
        } catch (cause) {
            if (!disposed) authError = cause instanceof ApiError && cause.code === 'automation_revision_conflict' ? 'automation.approvalChanged' : 'automation.requestFailed';
        } finally { if (!disposed) busy = false; }
        if (!disposed && !authorizing) { await refresh(); await tick(); if (!disposed && pageLocation.active()) editorOpener?.focus(); }
    }
    async function openEditor(action?: Automation, initialName?: string) {
        if (busy || creating) return;
        awaitingSourceManager = false;
        editorOpener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
        editing = action ? structuredClone($state.snapshot(action)) : undefined;
        draft = editing ? automationEditDraft(editing, hostDefaultWorkspace) : { ...newAutomationDraft(), ...(hostDefaultWorkspace ? { workspaceRoot: hostDefaultWorkspace } : {}), ...(initialName ? { name: initialName } : {}), permissionProfile: 'workspace_auto' };
        workspaceEdited = false;
        capabilitiesCustomized = !!editing; draftBaseline = JSON.stringify(draft); creating = true; error = ''; workspaceInvalid = revisionConflict = false;
        sourcesByFormat.clear();
        void refreshSkills();
        if (draft.format === 'data_source') void loadDataSources();
        await tick();
        if (!disposed && editorDialog && !editorDialog.open) editorDialog.showModal();
        if (!disposed && pageLocation.active()) formElement?.querySelector('input')?.focus();
    }
    async function closeEditor(event?: Event) {
        event?.preventDefault(); if (busy) return;
        if (hasDraftEdits() && !await confirmation.ask({ title: t($locale, 'automation.discard'), cancelLabel: t($locale, 'automation.keepEditing'), description: t($locale, 'automation.discardBody'), confirmLabel: t($locale, 'automation.discard'), destructive: true })) return;
        if (editorDialog?.open) editorDialog.close();
        sourcesByFormat.clear();
        error = ''; creating = capabilitiesCustomized = false; editing = undefined; draft = newAutomationDraft(); draftBaseline = '';
        await tick(); if (!disposed && pageLocation.active()) editorOpener?.focus();
    }
    function retireRefresh() {
        controller?.abort();
        controller = undefined;
        refreshing = false;
    }
    function publishActions(payload: unknown) {
        const next = parseAutomations(payload);
        const nextCapabilities = automationCapabilities(payload);
        actions = cachedActions = next;
        capabilities = cachedCapabilities = nextCapabilities;
        loaded = cachedLoaded = true;
        if (next.some(action => action.format === 'data_source')) void loadDataSources();
        loadFailed = false;
        return next;
    }
    async function refresh() {
        if (busy || disposed) return;
        retireRefresh();
        const request = controller = new AbortController();
        refreshing = true; error = ''; loadFailed = false;
        try {
            const payload = await api('/api/scheduled-actions', { signal: request.signal });
            if (!disposed && controller === request) publishActions(payload);
        } catch { if (!disposed && controller === request) loadFailed = true; }
        finally { if (controller === request) { controller = undefined; refreshing = false; } }
    }
    async function reloadEditing() {
        if (!editing || busy || !revisionConflict) return;
        if (!await confirmation.ask({ title: t($locale, 'automation.reloadTask'), description: t($locale, 'automation.reloadDraftBody'), confirmLabel: t($locale, 'automation.reloadTask'), cancelLabel: t($locale, 'automation.keepEditing'), destructive: true }) || disposed || !editing) return;
        busy = true;
        try {
            const payload = await api('/api/scheduled-actions');
            if (disposed) return;
            retireRefresh();
            const latest = publishActions(payload);
            const current = latest.find(i => i.id === editing?.id);
            if (!current || !automationCanEdit(current)) { error = 'automation.editUnavailable'; return; }
            sourcesByFormat.clear();
            const updated = automationEditDraft(current, hostDefaultWorkspace);
            editing = current; draft = updated; capabilitiesCustomized = true; draftBaseline = JSON.stringify(updated); revisionConflict = workspaceInvalid = false; error = '';
        } catch { if (!disposed) error = 'automation.loadFailed'; }
        finally { if (!disposed) busy = false; }
    }
    async function create() {
        if (busy || revisionConflict || sourceBlocked) return;
        if (!isAbsoluteWorkspaceRoot(draft.workspaceRoot)) { workspaceInvalid = true; await tick(); workspaceInput?.focus(); return; }
        const wasEditing = !!editing;
        let body;
        const submissionDraft = /^([01]\d|2[0-3]):[0-5]\d:[0-5]\d$/.test(draft.time) ? { ...draft, time: draft.time.slice(0, 5) } : draft;
        try { body = editing ? automationEditRequest(editing, submissionDraft) : automationCreateRequest(submissionDraft); } catch { error = 'automation.invalidDraft'; return; }
        busy = true; error = notice = ''; runConversationHref = undefined;
        let savedForAuth: Automation | undefined;
        try {
            const result = await api<{ success: boolean; action: unknown }>(editing ? `/api/scheduled-actions/${encodeURIComponent(editing.id)}` : '/api/scheduled-actions', { method: editing ? 'PATCH' : 'POST', body: JSON.stringify(body) });
            if (result.success !== true) throw new Error();
            const [saved] = parseAutomations({ actions: [result.action] });
            if (editing && (saved.id !== editing.id || !Number.isSafeInteger(saved.revision) || saved.revision! <= editing.revision!)) throw new Error();
            if (editing) sessionStorage.removeItem(`nola.automation.pending.${editing.id}`);
            if (!disposed) {
                if (editorDialog?.open) editorDialog.close();
                sourcesByFormat.clear();
                creating = capabilitiesCustomized = false; draft = newAutomationDraft();
                if (automationNeedsAuthorization(saved)) savedForAuth = saved;
                else { notice = wasEditing ? 'automation.updated' : 'automation.created'; pushToast(t($locale, notice), 'success'); }
                editing = undefined;
            }
        } catch (cause) {
            if (!disposed) {
                revisionConflict = !!editing && cause instanceof ApiError && cause.code === 'automation_revision_conflict';
                error = revisionConflict ? 'automation.editConflict' : editing ? 'automation.requestFailed' : 'automation.createFailed';
            }
        } finally { if (!disposed) busy = false; }
        if (!disposed && !creating) {
            await refresh();
            if (savedForAuth && !disposed) await openAuthorizeDialog(actions.find(i => i.id === savedForAuth!.id) ?? savedForAuth);
            else { await tick(); if (!disposed && pageLocation.active()) editorOpener?.focus(); }
        }
    }
    function runDescription(action: Automation) {
        if (action.format === 'script') return t($locale, 'automation.scriptRunHint');
        if (action.format === 'webhook') {
            let destination = '';
            try { destination = new URL(action.url).origin; } catch { /* server validates the URL */ }
            return [t($locale, 'automation.webhookHint'), destination].filter(Boolean).join(' ');
        }
        const summary = t($locale, 'automation.runConfirmBody', { name: action.name });
        return action.format === 'data_source' ? [summary, sourceName(action)].join(' · ') : summary;
    }
    async function mutate(action: Automation, operation: 'toggle' | 'run' | 'delete') {
        if (busy || (operation !== 'delete' && !automationKnown(action))) return;
        if (operation === 'run' && (!capabilities.manualRun || !automationCanRun(action))) return;
        if (operation === 'toggle' && (!Number.isSafeInteger(action.revision) || action.revision! <= 0)) return;
        const captured = { ...action };
        busy = true; error = notice = ''; runConversationHref = undefined;
        try {
            if (operation !== 'toggle') {
                const running = operation === 'run';
                if (!await confirmation.ask({
                    title: t($locale, running ? 'automation.runConfirmTitle' : 'automation.deleteTitle'),
                    description: running ? runDescription(captured) : t($locale, 'automation.deleteBody', { name: captured.name }),
                    confirmLabel: t($locale, running ? 'automation.runNow' : 'automation.delete'),
                    destructive: !running,
                }) || disposed) return;
            }
            const payload = await api('/api/scheduled-actions');
            if (disposed) return;
            retireRefresh();
            const current = publishActions(payload);
            if (operation === 'run' && !capabilities.manualRun) { error = 'automation.executionUnavailable'; return; }
            if (!sameAutomationRevision(captured, current.find(i => i.id === captured.id))) { error = 'automation.approvalChanged'; return; }
            const path = `/api/scheduled-actions/${encodeURIComponent(captured.id)}`, storageKey = `nola.automation.pending.${captured.id}`;
            let intent: AutomationRunIntent | undefined;
            if (operation === 'run') {
                const stored = parseStoredAutomationRunIntent(sessionStorage.getItem(storageKey), captured);
                if (stored.clear) sessionStorage.removeItem(storageKey);
                intent = automationRunIntent(captured, stored.previous);
                sessionStorage.setItem(storageKey, JSON.stringify(intent));
            }
            const options = operation === 'delete' ? { method: 'DELETE', body: JSON.stringify({ expectedRevision: captured.revision }) } : operation === 'toggle' ? { method: 'PATCH', body: JSON.stringify({ enabled: !captured.enabled, expectedRevision: captured.revision }) } : { method: 'POST', body: JSON.stringify({ occurrenceKey: intent!.occurrenceKey, expectedRevision: intent!.expectedRevision }) };
            const result = await api<{ success?: boolean }>(path + (operation === 'run' ? '/run-now' : ''), options);
            if (!disposed) {
                if (operation === 'run') {
                    const outcome = automationRunResponse(result, intent!.expectedRevision);
                    notice = outcome.message; runConversationHref = automationRunConversationLink(result, intent!.expectedRevision);
                    if (outcome.terminal) sessionStorage.removeItem(storageKey);
                } else if (result.success !== true) error = 'automation.requestFailed';
                else { sessionStorage.removeItem(storageKey); notice = operation === 'delete' ? 'automation.deleted' : 'automation.updated'; }
                const updated = await api('/api/scheduled-actions');
                if (!disposed) publishActions(updated);
            }
        } catch (cause) {
            if (disposed) return;
            const code = cause instanceof ApiError ? cause.code : '';
            error = code === 'automation_revision_conflict' || code === 'revision_conflict' ? 'automation.approvalChanged' : code === 'approval_required' || code === 'script_not_approved' ? 'automation.permissionRequired' : 'automation.requestFailed';
        } finally { if (!disposed) busy = false; }
    }
    async function loadHostDefaultWorkspace() {
        try {
            const res = await api<Record<string, unknown>>('/api/agent/settings?view=models');
            if (disposed) return;
            const candidate = typeof res.default_workspace_dir === 'string' ? res.default_workspace_dir.trim() : '';
            if (candidate && isAbsoluteWorkspaceRoot(candidate)) {
                hostDefaultWorkspace = candidate;
                if (creating && !editing && !workspaceEdited && !draft.workspaceRoot.trim()) {
                    const baseline = JSON.parse(draftBaseline);
                    draft.workspaceRoot = baseline.workspaceRoot = candidate;
                    draftBaseline = JSON.stringify(baseline);
                }
            }
        } catch {}
    }
    function formatScheduledTime(action: Automation, currentLocale: string): string {
        if (!action.enabled) return '';
        let date: Date | null = null;
        if (typeof action.runAtMs === 'number' && Number.isFinite(action.runAtMs) && action.runAtMs > 0) {
            date = new Date(action.runAtMs);
        } else if (action.nextScheduledAt) {
            const parsed = Date.parse(action.nextScheduledAt);
            if (Number.isFinite(parsed)) date = new Date(parsed);
        }
        if (!date || Number.isNaN(date.getTime())) return '';
        try {
            return new Intl.DateTimeFormat(currentLocale, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
        } catch {
            return date.toLocaleString();
        }
    }
    onMount(() => {
        const initialDraft = pageLocation.read().searchParams.get('draft');
        if (initialDraft) void openEditor(undefined, initialDraft);
        void loadHostDefaultWorkspace(); void refresh();
        return () => { disposed = true; controller?.abort(); };
    });
</script>

{#snippet capabilityFieldset(selected: AutomationCapabilityDomain[], onToggle: (cap: AutomationCapabilityDomain) => void, disabled = false)}
    <fieldset class="authorization-fields" {disabled}>
        <legend>{t($locale, 'automation.executionAuthorization')}</legend>
        <p class="muted authorization-hint">{t($locale, 'automation.approvedCapabilitiesHint')}</p>
        <div class="capability-chips">
            {#each automationCapabilityDomains as capability (capability)}
                <label class="capability-chip" class:selected={selected.includes(capability)} title={t($locale, `securityPolicy.domainDesc.${capability}`)}><input type="checkbox" checked={selected.includes(capability)} onchange={() => onToggle(capability)} /><span>{t($locale, `securityPolicy.domain.${capability}`)}</span></label>
            {/each}
        </div>
    </fieldset>
{/snippet}

<ConfirmationDialog bind:this={confirmation} />
<svelte:head>{#if !embedded && pageLocation.active()}<title>{t($locale, 'shell.nav.automation')} — Nola</title>{/if}</svelte:head>
<svelte:window onfocus={resumeSourceSelection} onbeforeunload={e => { if (acceptsWorkspaceUnload(e) && (busy || (creating && hasDraftEdits()))) e.preventDefault(); }} />
<svelte:document onvisibilitychange={resumeSourceSelection} />
<section>
    {#if !hostedInWorkspace && !embedded}
        <header class="page-header">
            <div><h1>{t($locale, 'shell.nav.automation')}</h1><p class="muted">{t($locale, 'automation.subtitle')}</p></div>
            <div class="actions"><a class="button" href="/workspace-review?verify=1" data-testid="automations-open-device-tasks">{t($locale, 'settings.connections.openDeviceTasks')}</a><button type="button" disabled={busy || refreshing} onclick={refresh}>{t($locale, 'automation.refresh')}</button>{#if actions.length > 0 || !loaded}<button type="button" class="primary" disabled={busy || creating} onclick={() => openEditor()}>{t($locale, 'automation.create')}</button>{/if}</div>
        </header>
    {:else if actions.length > 0 || loadFailed}
        <header class="page-header embedded-header"><div class="actions"><a class="button" href="/workspace-review?verify=1" data-testid="automations-open-device-tasks">{t($locale, 'settings.connections.openDeviceTasks')}</a><button type="button" disabled={busy || refreshing} onclick={refresh}>{t($locale, 'automation.refresh')}</button>{#if actions.length > 0}<button type="button" class="primary" disabled={busy || creating} onclick={() => openEditor()}>{t($locale, 'automation.create')}</button>{/if}</div></header>
    {/if}
    <div class="content management-content automation-content" class:embedded-content={embedded} class:hosted-empty={(hostedInWorkspace || embedded) && loaded && !loadFailed && actions.length === 0}>
    {#if loaded}<aside role="status">{t($locale, capabilities.scheduledDispatch ? 'automation.scheduledAvailable' : capabilities.manualRun ? 'automation.hostScheduleHint' : 'automation.executionUnavailable')}</aside>{/if}
    {#if loadFailed}<p role="alert" class="error">{t($locale, 'automation.loadFailed')}</p>{/if}
    {#if error && !creating}<p role="alert" class="error">{t($locale, error)}</p>{/if}
    {#if notice}<p role="status">{t($locale, notice)}</p>{/if}
    {#if runConversationHref}<a class="button" href={runConversationHref}>{t($locale, 'modelTest.openConversation')}</a>{/if}
    <dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void closeEditor(); }} bind:this={editorDialog} class="automation-dialog" oncancel={closeEditor} aria-label={t($locale, editing ? 'automation.edit' : 'automation.createTitle')}>
        {#if creating}<form bind:this={formElement} onsubmit={e => { e.preventDefault(); void create(); }}>
            <h2>{t($locale, editing ? 'automation.edit' : 'automation.createTitle')}</h2>
            <div class="editor-body">
                {#if editing && draft.format === 'script'}<p>{t($locale, 'automation.editScriptHint')}</p>{/if}
                <fieldset disabled={busy}>
                    <label>{t($locale, 'automation.name')}<input bind:value={draft.name} required /></label>
                    <label>{t($locale, 'automation.type')}<select class="automation-format" bind:value={() => draft.format, handleFormatChange}>{#each automationFormats as format}<option value={format}>{t($locale, `automation.format.${format}`)}</option>{/each}</select></label>
                    {#if draft.format === 'script'}
                        <label>{t($locale, 'automation.script')}<textarea bind:value={draft.script} rows="8" required spellcheck="false"></textarea></label>
                        <label>{t($locale, 'automation.cwd')}<input bind:value={draft.cwd} /></label>
                        <p>{t($locale, 'automation.policyHint')}</p>
                    {:else if draft.format === 'data_source'}
                        <label>{t($locale, 'automation.source')}
                            <select class="automation-source" bind:value={draft.source} required disabled={sourceStatus !== 'ready' || !selectableSources.length}>
                                <option value="" disabled>{t($locale, sourceStatus === 'loading' ? 'automation.loading' : 'automation.selectDataSource')}</option>
                                {#each selectableSources as ds (ds.id)}<option value={ds.id}>{ds.name}</option>{/each}
                                {#if draft.source && !selectableSources.some(ds => ds.id === draft.source)}
                                    <option value={draft.source} disabled>{t($locale, sourceStatus === 'loading' ? 'automation.loading' : 'automation.sourceUnavailable')}</option>
                                {/if}
                            </select>
                        </label>
                        {#if sourceStatus === 'failed' || missingSource || (sourceStatus === 'ready' && !selectableSources.length)}
                            <p role="alert">{t($locale, sourceStatus === 'failed' ? 'automation.loadFailed' : 'automation.sourceUnavailable')}</p>
                            <div class="source-actions">
                                <a href="/data-sources?tab=sources" target="_blank" rel="noopener noreferrer" onclick={() => { awaitingSourceManager = true; }}>{t($locale, 'automation.manageSources')} ↗</a>
                                <button type="button" onclick={loadDataSources}>{t($locale, 'automation.refresh')}</button>
                            </div>
                        {/if}
                    {:else if draft.format !== 'agent'}<label>{t($locale, draft.format === 'webhook' ? 'automation.webhookURL' : draft.format === 'search' ? 'automation.query' : ['file', 'folder'].includes(draft.format) ? 'automation.path' : 'automation.url')}<input class="automation-source" bind:value={draft.source} required /></label>{/if}
                    {#if draft.format === 'webhook'}
                        <p class="execution-hint">{t($locale, 'automation.webhookHint')}</p>
                    {:else if draft.format === 'data_source'}
                        {#if !sourceBlocked}<p class="execution-hint">{t($locale, 'automation.sourceRunHint')}</p>{/if}
                    {:else if draft.format !== 'agent' && draft.format !== 'script'}
                        <p class="execution-hint">{t($locale, 'automation.executionContractHint')}</p>
                    {/if}
                    <label>{t($locale, draft.format === 'webhook' ? 'automation.webhookMessage' : 'automation.prompt')}<textarea bind:value={draft.prompt} rows="3" required></textarea></label>
                    <label>{t($locale, 'automation.workspaceRoot')}<input class="automation-workspace" bind:this={workspaceInput} bind:value={draft.workspaceRoot} oninput={() => { workspaceEdited = true; workspaceInvalid = false; }} aria-invalid={workspaceInvalid || undefined} aria-describedby={workspaceInvalid ? workspaceHintId : undefined} required /></label>
                    {#if workspaceInvalid || !draft.workspaceRoot.trim()}
                        <p id={workspaceHintId} role={workspaceInvalid ? 'alert' : undefined} class:error={workspaceInvalid} class="execution-hint">{t($locale, 'automation.workspacePathHint')}</p>
                    {/if}
                    <label>{t($locale, 'automation.permissionProfile')}<select bind:value={draft.permissionProfile} required><option value="" disabled>{t($locale, 'automation.selectPermission')}</option>{#each automationPermissionProfiles as profile}<option value={profile}>{t($locale, `automation.permission.${profile}`)}</option>{/each}</select></label>
                    {@render capabilityFieldset(draft.approvedCapabilities, toggleCapability)}
                    <div class="readonly-field"><span class="field-label">{t($locale, 'automation.modelSelection')}</span><span class="readonly-value">{t($locale, 'automation.currentDefault')}</span></div>
                    <details class="skill-picker" open={skillsFailed || undefined}>
                        <summary class="disclosure-toggle">{t($locale, 'automation.skills')}{#if draft.skillIds.length} · {draft.skillIds.length}{/if}</summary>
                        <div class="skill-options">
                            {#if skillsLoading}<p role="status">{t($locale, 'automation.loading')}</p>{/if}
                            {#if skillsFailed}<p role="alert" class="error">{t($locale, 'automation.skillsFailed')}</p><button type="button" onclick={refreshSkills}>{t($locale, 'automation.refresh')}</button>{/if}
                            {#each skills as skill (skill.id)}<label class="skill-option"><input type="checkbox" value={skill.id} bind:group={draft.skillIds} /> <span>{skill.name}</span></label>{/each}
                            {#each draft.skillIds.filter(id => !skills.some(s => s.id === id)) as id (id)}<label class="skill-option"><input type="checkbox" value={id} bind:group={draft.skillIds} /> <span>{id} — {t($locale, 'automation.skillUnavailable')}</span></label>{/each}
                            <p class="muted">{t($locale, 'automation.skillsHint')}</p>
                        </div>
                    </details>
                    <fieldset class="schedule-fields" disabled={!capabilities.scheduledDispatch}><legend>{t($locale, 'automation.schedule')}</legend>
                        {#if !capabilities.scheduledDispatch}<p class="execution-hint">{t($locale, 'automation.hostScheduleHint')}</p>{/if}
                        <div class="grid"><label>{t($locale, 'automation.frequency')}<select bind:value={draft.frequency}>{#each automationFrequencies as freq}<option value={freq}>{t($locale, `automation.${freq}`)}</option>{/each}</select></label>{#if automationFrequencyNeedsTime(draft.frequency)}<label>{t($locale, 'automation.time')}<input type="time" bind:value={draft.time} required /></label>{/if}
                        {#if draft.frequency === 'weekly'}<label>{t($locale, 'automation.weekday')}<select bind:value={draft.weekday}>{#each [1, 2, 3, 4, 5, 6, 7] as day}<option value={day}>{automationWeekday(day, $locale)}</option>{/each}</select></label>{/if}
                        {#if draft.frequency === 'custom_cron'}<label>{t($locale, 'automation.cron')}<input bind:value={draft.cron} placeholder="0 */2 * * 1-5" spellcheck="false" required /></label>{/if}</div>
                        <p class="muted">{t($locale, 'automation.localTimezone')}</p>
                    </fieldset>
                </fieldset>
            </div>
            <footer>
                {#if error}<p role="alert" class="error">{t($locale, error)}</p>{/if}
                <div class="buttons actions">
                    <button type="button" disabled={busy} onclick={() => closeEditor()}>{t($locale, 'automation.cancel')}</button>
                    {#if revisionConflict}<button type="button" class="primary" disabled={busy} onclick={reloadEditing}>{t($locale, 'automation.reloadTask')}</button>
                    {:else}<button class="primary" type="submit" disabled={busy || sourceBlocked}>{t($locale, busy ? 'models.saving' : 'automation.save')}</button>{/if}
                </div>
            </footer>
        </form>{/if}
    </dialog>
    <dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void closeAuthorizeDialog(); }} bind:this={authDialog} class="automation-dialog auth-dialog" oncancel={closeAuthorizeDialog} aria-label={t($locale, 'automation.authorizeDialogTitle')}>
        {#if authorizing}
        {@const authSpec = automationExecutionSpec(authorizing)}
        {@const script = automationScript(authorizing)}
        <form onsubmit={e => { e.preventDefault(); void confirmAuthorization(); }}>
            <h2>{t($locale, 'automation.authorizeDialogTitle')}</h2>
            <div class="editor-body auth-dialog-body">
                <dl class="auth-summary">
                    <div><dt>{t($locale, 'automation.name')}</dt><dd>{authorizing.name}</dd></div>
                    <div><dt>{t($locale, 'automation.workspaceRoot')}</dt><dd>{authSpec?.root || hostDefaultWorkspace || t($locale, 'automation.unspecified')}</dd></div>
                    {#if script}<div><dt>{t($locale, 'automation.cwd')}</dt><dd>{script.cwd || '.'}</dd></div>{/if}
                    {#if authorizing.url}<div><dt>{t($locale, 'automation.source')}</dt><dd>{sourceName(authorizing)}</dd></div>{/if}
                    <div><dt>{t($locale, script ? 'automation.script' : 'automation.prompt')}</dt><dd class="auth-content">{authorizing.format === 'script' ? script?.script || t($locale, 'automation.scriptUnavailable') : authSpec?.prompt ?? authorizing.userPrompt}</dd></div>
                </dl>
                {@render capabilityFieldset(authCapabilities, cap => (authCapabilities = toggleDomain(authCapabilities, cap)), busy)}
                {#if authorizing.format === 'script'}
                    {#if !authCapabilities.includes('shell')}<p class="muted">{t($locale, 'automation.scriptPermission')}</p>{/if}
                    <label class="script-consent"><input type="checkbox" required /> {t($locale, 'automation.authorizationConsent')}</label>
                {/if}
                <p class="muted auth-note">{t($locale, 'automation.authorizeNote')}</p>
            </div>
            <footer>
                {#if authError}<p role="alert" class="error">{t($locale, authError)}</p>{/if}
                <div class="buttons actions">
                    <button type="button" disabled={busy} onclick={() => closeAuthorizeDialog()}>{t($locale, 'automation.authorizeLater')}</button>
                    <button class="primary" type="submit" disabled={busy || (authorizing.format === 'script' && (!script || !authCapabilities.includes('shell')))}>{t($locale, busy ? 'models.saving' : 'automation.authorizeAndEnable')}</button>
                </div>
            </footer>
        </form>{/if}
    </dialog>
    {#if actions.length > 0}
    <div class="filters mac-filter-bar">
        <div class="mac-search-pill">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></svg>
            <input type="search" bind:this={searchInput} bind:value={query} aria-label={t($locale, 'automation.search')} placeholder={t($locale, 'automation.searchPlaceholder')} />
        </div>
        <div class="mac-filter-tabs" use:slideTabs={filter} role="tablist" aria-label={t($locale, 'automation.filter')}>
            {#each filters as value}<button type="button" role="tab" aria-selected={filter === value} class:active={filter === value} onclick={() => (filter = value)}>{t($locale, `automation.${value}`)}</button>{/each}
        </div>
    </div>
    {/if}
    {#if !loaded && refreshing}<p role="status">{t($locale, 'automation.loading')}</p>{:else if loaded && !loadFailed && !visible.length}
        <div class="mac-empty-card">
            <div class="nola-empty-icon mac-empty-icon" aria-hidden="true"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9" /><path d="M12 7v5l3 2" /></svg></div>
            {#if filter !== 'all' || query.trim()}
                <p role="status" class="mac-empty-title">{t($locale, 'automation.noMatches')}</p>
                <button type="button" onclick={() => { query = ''; filter = 'all'; searchInput?.focus(); }}>{t($locale, 'activity.clear_filters')}</button>
            {:else}
                <p class="mac-empty-title">{t($locale, 'automation.empty')}</p>
                <button type="button" class="primary" disabled={busy || creating} onclick={() => openEditor()}>{t($locale, 'automation.create')}</button>
            {/if}
        </div>
    {/if}
    {#each visible as action (action.id)}
        {@const executionSpec = automationExecutionSpec(action)}
        {@const script = automationScript(action)}
        {@const statusKind = automationNeedsAuthorization(action) ? 'pending' : action.enabled ? 'enabled' : 'disabled'}
        {@const scheduledDisplay = formatScheduledTime(action, $locale)}
        {@const latestConvId = action.latestResult?.conversationId?.trim()}
        {@const latestRunId = action.latestResult?.runId?.trim()}
        {@const latestSessionHref = latestConvId ? `/automation-session?${new URLSearchParams({ conversation: latestConvId, ...(latestRunId ? { run: latestRunId } : {}) })}` : ''}
        <article class="automation-row">
            <div class="heading"><div class="action-identity"><span class="task-icon"><PrototypeIcon name="automation" size={18} /></span><h2>{action.name}</h2><span class="badge" data-status={statusKind}>{t($locale, `automation.${statusKind}`)}</span></div><button type="button" disabled={busy || creating || !automationCanEdit(action)} onclick={() => openEditor(action)}>{t($locale, 'automation.edit')}</button></div>
            {#if action.url && action.url !== executionSpec?.root}<p class="source">{sourceName(action)}</p>{/if}
            {#if executionSpec}<p class="task-prompt">{executionSpec.prompt}</p><dl class="execution-context"><div><dt>{t($locale, 'automation.workspaceRoot')}</dt><dd>{executionSpec.root}</dd></div><div><dt>{t($locale, 'automation.permissionProfile')}</dt><dd>{t($locale, `automation.permission.${executionSpec.permission}`)}</dd></div></dl>{:else if action.userPrompt && action.format !== 'script'}<p class="task-prompt">{action.userPrompt}</p>{/if}
            {#if action.approvedCapabilities?.length}<div class="capability-pills" aria-label={t($locale, 'automation.executionAuthorization')}>{#each action.approvedCapabilities as capability (capability)}<span class="nola-pill">{(automationCapabilityDomains as readonly string[]).includes(capability) ? t($locale, `securityPolicy.domain.${capability}`) : capability}</span>{/each}</div>{/if}
            <p class="muted">{automationFormatKnown(action.format) ? t($locale, `automation.format.${action.format}`) : `${t($locale, 'automation.unknown')}: ${action.format}`} · {t($locale, 'automation.schedule')}: {(automationFrequencies as readonly string[]).includes(action.frequency) ? t($locale, `automation.${action.frequency}`) : action.frequency}{#if action.frequency === 'custom_cron' && action.cron} ({action.cron}){:else if automationFrequencyNeedsTime(action.frequency)} {action.time}{/if} {action.frequency === 'weekly' && action.weekday ? automationWeekday(action.weekday, $locale) : ''} · {action.timezone === 'local' ? t($locale, 'modelDisplay.localTimezone') : action.timezone}{#if scheduledDisplay} · {t($locale, action.frequency === 'once' || action.oneShot ? 'automation.scheduledAt' : 'automation.nextRun')}: <time class="scheduled-at">{scheduledDisplay}</time>{/if}</p>
            {#if action.format === 'script'}<details open={action.scriptApproved !== true}><summary class="disclosure-toggle">{t($locale, 'automation.scriptPreview')}</summary>{#if script}<pre>{script.script}</pre><p>{t($locale, 'automation.cwd')}: {script.cwd || action.scriptCwd || t($locale, 'automation.unspecified')}</p><p class="muted">{t($locale, 'automation.policyHint')}</p>{:else}<p role="alert" class="error">{t($locale, 'automation.scriptUnavailable')}</p>{/if}</details>{/if}
            <div class="buttons">{#if automationNeedsAuthorization(action)}<button type="button" class="primary" disabled={busy || creating} onclick={() => openAuthorizeDialog(action)}>{t($locale, 'automation.authorize')}</button>{/if}<button type="button" disabled={busy || !capabilities.manualRun || !automationCanRun(action)} onclick={() => mutate(action, 'run')}>{t($locale, 'automation.runNow')}</button><button type="button" disabled={busy || !Number.isSafeInteger(action.revision) || action.revision! <= 0 || !automationKnown(action) || (!action.enabled && !automationCanRun(action))} onclick={() => mutate(action, 'toggle')}>{t($locale, action.enabled ? 'automation.pause' : 'automation.enable')}</button>{#if latestSessionHref}<a href={latestSessionHref} data-testid={`automation-latest-session-${action.id}`}>{t($locale, 'modelTest.openConversation')}</a>{/if}<a href={automationHistoryLink(action)}>{t($locale, 'automation.history')}</a><ActionDisclosure label={t($locale, 'remote.more_actions')}><button type="button" class="danger" aria-label={`${t($locale, 'automation.delete')}: ${action.name}`} disabled={busy} onclick={() => mutate(action, 'delete')}>{t($locale, 'automation.delete')}</button></ActionDisclosure></div>
        </article>
    {/each}
    </div>
</section>

<style>
    .automation-dialog { padding: 0; overflow: hidden; }
    .automation-dialog form { display: flex; flex-direction: column; gap: 0; max-height: calc(100dvh - 40px); }
    .automation-dialog h2 { margin: 0; padding: 16px 20px; border-bottom: 1px solid var(--border); }
    .automation-dialog footer { flex: none; padding: 12px 20px; border-top: 1px solid var(--border); }
    .automation-dialog footer p { margin: 0 0 8px; }
    .source-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 8px 16px; }
    .source-actions a, .source-actions button { min-height: 44px; display: inline-flex; align-items: center; }
    .source-actions a { color: var(--accent); font-weight: 550; text-underline-offset: 3px; }
    .execution-hint, .editor-body p[role="alert"] { margin: 0; line-height: 1.5; font-size: 14px; }
    .editor-body { min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: 16px 20px; }
    .schedule-fields { margin: 0; } .schedule-fields legend { margin: 12px 0 6px; padding: 0; font-weight: 600; font-size: 0.9375rem; }
    .authorization-fields { margin: 0; padding: 12px 14px; border: 1px solid var(--border); border-radius: var(--radius-control); background: var(--panel); gap: 10px; }
    .authorization-fields legend { padding: 0 4px; font-weight: 600; font-size: 0.875rem; color: var(--content); }
    .authorization-hint, .auth-note { margin: 0; font-size: .875rem; line-height: 1.5; color: var(--content); }
    .capability-chips { display: flex; flex-wrap: wrap; gap: 8px; }
    .capability-chip { display: inline-flex; align-items: center; gap: 6px; flex: 0 0 auto; min-width: 0; padding: 6px 12px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--surface); color: var(--content); font-size: 0.8125rem; font-weight: 500; cursor: pointer; user-select: none; }
    .capability-chip input { width: auto; flex: none; margin: 0; accent-color: var(--accent); }
    .capability-chip.selected { border-color: color-mix(in srgb, var(--accent) 45%, var(--glass-rim)); background: color-mix(in srgb, var(--accent) 12%, var(--surface)); }
    .auth-dialog { max-width: 520px; width: min(520px, calc(100vw - 32px)); } .auth-dialog-body { display: grid; gap: 14px; }
    .auth-summary { display: grid; gap: 10px; margin: 0; padding: 12px 14px; border: 1px solid var(--border); border-radius: var(--radius-control); background: var(--panel); font-size: 0.875rem; }
    .auth-summary > div { display: grid; gap: 2px; min-width: 0; } .auth-content { white-space: pre-wrap; max-height: 10rem; overflow: auto; }
    .auth-summary dt { font-size: 0.75rem; color: var(--muted); } .auth-summary dd { margin: 0; font-weight: 500; color: var(--content); overflow-wrap: anywhere; }
    .auth-dialog .script-consent { display: flex; gap: 8px; align-items: flex-start; line-height: 1.5; cursor: pointer; }
    .script-consent input[type="checkbox"] { flex: none; width: 1em; height: 1em; margin: 0.25em 0 0; }
    .capability-pills { display: flex; flex-wrap: wrap; gap: 6px; }
    .automation-dialog :is(input:not([type='checkbox']), select, textarea):focus-visible { outline: 2px solid var(--accent); outline-offset: 0; border-color: var(--input-border); }
    .skill-picker { border: 1px solid var(--hairline); border-radius: var(--radius-control); background: var(--panel); padding-inline: 12px; } .skill-picker summary { padding-block: 10px; font-weight: 500; font-variant-numeric: tabular-nums; }
    .skill-options { display: grid; gap: 4px; padding-bottom: 8px; } .skill-picker .skill-option { min-height: 40px; cursor: pointer; }
    .page-header .actions button, .embedded-header .actions button { border-radius: 8px; min-height: 32px; padding: 0 13px; font-size: 13px; }
    .embedded-header { padding: 0 0 12px; justify-content: flex-end; } .embedded-content { padding: 0; max-width: none; }
    .automation-content:not(.embedded-content) { max-width: 1080px; }
    .automation-content > aside { display: flex; align-items: center; gap: 9px; padding: 9px 14px; border: 1px solid var(--hairline); border-radius: 10px; background: color-mix(in srgb, var(--content) 3.5%, var(--surface)); color: var(--muted); font-size: 13px; line-height: 1.5; }
    .automation-content > aside::before { content: ''; flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--info); box-shadow: 0 0 0 3px color-mix(in srgb, var(--info) 16%, transparent); }
    .hosted-empty { padding-top: 16px; } .hosted-empty .mac-empty-card { background: transparent; border: 0; padding-block: clamp(56px, 16vh, 148px); gap: 14px; }
    .task-prompt { margin: 0; }
    .execution-context { display: flex; flex-wrap: wrap; gap: 8px 24px; margin: 0; font-size: var(--text-detail); }
    .execution-context > div { display: flex; flex-wrap: wrap; gap: 4px 8px; min-width: 0; } .execution-context dt { color: var(--muted); } .execution-context dd { margin: 0; overflow-wrap: anywhere; }
    .action-identity { display: flex; align-items: center; flex: 1; flex-wrap: wrap; gap: 8px; min-width: 0; } .action-identity h2 { overflow-wrap: anywhere; }
    .action-identity .badge { border: 0; background: transparent; padding: 0; color: var(--muted); }
    .action-identity [data-status=enabled] { color: var(--success); } .action-identity [data-status=pending] { color: var(--warning); }
    .heading > button { background: transparent; border-color: transparent; flex-shrink: 0; } .heading > button:hover:not(:disabled) { border-color: transparent; }
    .buttons > a { display: inline-flex; align-items: center; min-height: var(--control-hit-size); padding: 8px; text-decoration: underline; text-underline-offset: 3px; }
    .buttons > button:not(.primary):not(.danger) { border-color: transparent; background: transparent; }
    .filters { padding-block: 4px 12px; } .mac-filter-bar { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .mac-search-pill { display: flex; align-items: center; gap: 8px; flex: 1 1 260px; max-width: 360px; min-height: max(38px, var(--control-hit-size)); padding: 0 12px; border-radius: 999px; border: 1px solid var(--input-border); background: var(--input-bg); color: var(--muted); }
    .mac-search-pill input { flex: 1; min-width: 0; border: 0; background: transparent; color: var(--content); font-size: 13px; padding: 0; outline: none; box-shadow: none; }
    .mac-search-pill:focus-within { border-color: var(--info); box-shadow: 0 0 0 3px var(--focus-ring); }
    .mac-filter-tabs { display: inline-flex; flex-wrap: wrap; align-items: center; gap: 2px; padding: 3px; border-radius: 999px; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); }
    .mac-filter-tabs button { min-height: var(--control-hit-size); padding: 4px 12px; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--muted); font-size: 12.5px; font-weight: 500; box-shadow: none; }
    .mac-filter-tabs button:not(.active):hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .mac-filter-tabs button.active { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); color: var(--content); font-weight: 600; }
    .mac-empty-card { display: grid; justify-items: center; gap: 14px; padding: 52px 24px; border-radius: 16px; border: 1px solid var(--hairline); background: var(--surface); text-align: center; }
    .mac-empty-icon { border-radius: 50%; }
    .mac-empty-title { margin: 0; font-size: 14.5px; font-weight: 550; color: var(--content); max-width: 42ch; text-wrap: balance; }
    .mac-empty-card button { border-radius: var(--field-radius); min-height: var(--control-hit-size); padding-inline: 16px; font-size: 13px; }
    .mac-empty-card button.primary { margin-top: 4px; min-height: var(--control-hit-size); padding-inline: 18px; border-radius: 8px; background: var(--btn-primary-fill); border-color: var(--btn-primary-border); color: var(--btn-primary-fg); font-weight: 600; box-shadow: var(--primary-inset-shadow); }
    @media (hover: hover) {
        .mac-empty-card button.primary:not(:disabled):hover { background: var(--primary-hover-bg); border-color: var(--btn-primary-hover-border); color: var(--btn-primary-fg); }
        .automation-row:hover { border-color: color-mix(in srgb, var(--content) 16%, transparent); }
    }
    .skill-option { display: flex; align-items: center; gap: 8px; min-width: 0; overflow-wrap: anywhere; } .skill-option input { width: auto; flex: none; margin: 0; } .skill-option span { min-width: 0; }
    .heading, .buttons, .filters { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; } .heading { justify-content: space-between; }
    aside { color: var(--muted); line-height: 1.5; } fieldset { border: 0; padding: 0; display: grid; gap: 14px; min-width: 0; }
    label { font-size: .875rem; flex: 1; min-width: min(180px, 100%); } .readonly-field { display: grid; gap: 4px; font-size: .875rem; }
    .field-label { color: var(--content); } .readonly-value { padding: 8px 12px; border-radius: var(--radius-control); background: var(--panel); border: 1px solid var(--glass-rim); color: var(--content); font-size: .875rem; }
    textarea { box-sizing: border-box; width: 100%; padding: 10px 12px; border: 1px solid var(--input-border); border-radius: var(--radius-control); background: var(--input-bg); color: inherit; resize: vertical; }
    a { color: var(--accent); } .source { overflow-wrap: anywhere; font-size: 13px; }
    .badge { display: inline-flex; align-items: center; padding: 2px 10px; border: 1px solid var(--glass-rim); border-radius: 999px; font-size: 12px; font-weight: 500; background: var(--panel); color: var(--muted); }
    .badge[data-status="enabled"] { color: var(--success); background: color-mix(in srgb, var(--success) 12%, transparent); border-color: color-mix(in srgb, var(--success) 24%, transparent); }
    .badge[data-status="pending"] { color: var(--warning); background: color-mix(in srgb, var(--warning) 14%, transparent); border-color: color-mix(in srgb, var(--warning) 28%, transparent); font-weight: 600; }
    .grid { display: flex; gap: 12px; flex-wrap: wrap; } pre { white-space: pre-wrap; overflow-wrap: anywhere; font-size: 12px; padding: 14px; background: var(--panel); border: 1px solid var(--glass-rim); border-radius: 14px; max-height: 360px; overflow: auto; } summary { cursor: pointer; font-size: 13px; }
    .automation-row { min-width: 0; display: grid; gap: 10px; background: var(--surface); box-shadow: var(--dark-card-rim, var(--surface-shadow)); border: 1px solid var(--hairline); border-radius: 14px; padding: 16px 18px 12px; overflow-wrap: anywhere; transition: border-color var(--motion-fast) ease, background-color var(--motion-fast) ease; }
    .task-icon { display: grid; place-items: center; width: 32px; height: 32px; background: var(--surface-subtle); color: var(--muted); border-radius: 10px; }
    .automation-row > p.muted { font-variant-numeric: tabular-nums; }
    .automation-row > .buttons { padding-top: 4px; justify-content: flex-end; gap: 6px; }
    .automation-row .buttons > :is(button:not(.primary):not(.danger), a) { background: var(--control-bg); border-radius: 8px; color: var(--content); padding: 6px 10px; text-decoration: none; font-size: 13px; }
    .automation-row .buttons > button.primary { border-radius: 8px; } .automation-row .buttons > :is(button:not(.primary):not(.danger), a):hover:not(:disabled) { background: var(--composer-pill-hover-bg); }
    @media (max-width: 760px) {
        .mac-filter-tabs { max-width: 100%; flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; }
        .mac-filter-tabs button { flex: none; }
        .mac-search-pill { max-width: none; }
        .mac-search-pill input { font-size: 1rem; }
        .page-header .actions button, .embedded-header .actions button { min-height: 44px; }
    }
    @media (max-width: 520px) { .automation-row { padding: 12px; } .automation-row > .buttons { justify-content: flex-start; } }
</style>
