<script lang="ts">
    import type { LocalTestModel } from '../lib/modelTest';
    import type { RemoteProfile } from '../lib/modelProfiles';
    import { navigateTabs, slideTabs } from '../lib/slideTabs';
    import { onMount, untrack } from 'svelte';
    import { get } from 'svelte/store';
    import { api as unscopedApi, errorMessage } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { pushToast } from '../lib/toast';
    import { workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    import { locale, t } from '../lib/i18n';
    import { activeApiTestModel, activeLocalTestModel, modelTestParametersUrl, modelTestParent, requestedModelTarget } from '../lib/modelTest';
    import { cancelV2Turn, createV2Conversation, streamV2ChatMessage, type V2TokenUsage } from '../lib/v2Chat';
    import { conversationUrl } from '../lib/chatConversations';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { streamFrames } from '../lib/streamingText';
    import ModelCapabilityProbe from '../components/ModelCapabilityProbe.svelte';
    import type { ConnectionInventory } from '../lib/modelConnections';
    import Markdown from '../components/Markdown.svelte';

    const api = workspacePageApi(unscopedApi), pageLocation = workspacePageLocation(), componentId = $props.id();
    const initialParams = untrack(() => pageLocation.read().searchParams);
    const requestedProfileId = initialParams.get('profile')?.trim() ?? '', requestedModelId = initialParams.get('model')?.trim() ?? '';

    let target = $state(requestedModelTarget(initialParams));
    let compactPane = $state<'setup' | 'output'>('setup');
    let prompt = $state(t(get(locale), 'modelTest.defaultPrompt'));
    let output = $state(''), outputLength = $state(0), error = $state(''), loading = $state(true), busy = $state(false), startingLocal = $state(false);
    let catalogError = $state('');
    let catalogRequest: AbortController | undefined;
    let firstTokenMs = $state<number | null>(null), totalMs = $state<number | null>(null), lastUsage = $state<V2TokenUsage | null>(null);
    let profiles = $state<RemoteProfile[]>([]), localModels = $state<LocalTestModel[]>([]);
    let selectedLocalId = $state(requestedModelId), selectedRemoteId = $state(requestedProfileId);
    let inventory = $state<ConnectionInventory>(), stopping = $state(false), copiedOutput = $state(false);
    let activeConversationId: string | null = null, controller: AbortController | null = null, copyTimer: ReturnType<typeof setTimeout> | undefined;
    let lastCompositionEndMs = 0, disposed = false, lastAppliedSearch = untrack(() => pageLocation.read().search);

    $effect(() => {
        if (!pageLocation.active() || busy || startingLocal) return;
        const currentUrl = pageLocation.read();
        if (currentUrl.search === lastAppliedSearch) return;
        lastAppliedSearch = currentUrl.search;
        const nextModel = currentUrl.searchParams.get('model')?.trim() ?? '', nextProfile = currentUrl.searchParams.get('profile')?.trim() ?? '';
        untrack(() => {
            target = requestedModelTarget(currentUrl.searchParams);
            if (target === 'local' && nextModel) selectedLocalId = nextModel;
            if (target === 'cloud' && nextProfile) selectedRemoteId = nextProfile;
            void load();
        });
    });

    const installedLocalModels = $derived(localModels.filter(m => m.installed));
    const availableRemoteProfiles = $derived(profiles.filter(p => p.enabled !== false && p.endpoint?.enabled !== false && (!p.capabilities || p.capabilities.includes('chat'))));
    const activeRemote = $derived(selectedRemoteId ? availableRemoteProfiles.find(p => p.id === selectedRemoteId) : activeApiTestModel(profiles) ?? availableRemoteProfiles[0]);
    const activeLocal = $derived(selectedLocalId ? installedLocalModels.find(m => m.id === selectedLocalId) : activeLocalTestModel(localModels) ?? installedLocalModels[0]);
    const activeName = $derived(target === 'local' ? activeLocal?.displayName || activeLocal?.name || activeLocal?.id : activeRemote?.displayName || activeRemote?.modelName);
    const contextWindowTokens = $derived.by(() => {
        const raw = (target === 'cloud' ? activeRemote : activeLocal) as unknown as Record<string, unknown> | undefined;
        const params = raw?.parameters && typeof raw.parameters === 'object' ? (raw.parameters as Record<string, unknown>) : undefined;
        const win = Number(target === 'cloud'
            ? (params?.maxContextLength ?? raw?.contextWindow ?? raw?.context_window ?? raw?.maxContextTokens ?? 0)
            : (params?.contextTokens ?? raw?.contextWindowTokens ?? raw?.contextWindow ?? raw?.context_window ?? 0));
        return Number.isFinite(win) && win > 0 ? win : null;
    });
    // Keep the last result attributable when the user prepares a different model.
    let testedModel = $state(''), testedContext = $state<number | null>(null);
    const usedTokens = $derived(lastUsage ? lastUsage.input_tokens + lastUsage.output_tokens : null);
    const contextFraction = $derived(usedTokens !== null && testedContext ? Math.min(1, usedTokens / testedContext) : null);
    const localNeedsStart = $derived(target === 'local' && !!activeLocal && !activeLocal.running);
    const canRun = $derived(!loading && !catalogError && !!activeName && !!prompt.trim() && !busy && !stopping && !startingLocal);
    const primaryRunLabel = $derived(t($locale, startingLocal ? 'modelTest.startingModel' : busy ? 'modelTest.stop' : localNeedsStart ? 'modelTest.startAndTest' : 'modelTest.runTest'));
    const backHref = $derived(modelTestParent(target));
    const emptyCatalog = $derived(!loading && (target === 'local' ? !installedLocalModels.length : !availableRemoteProfiles.length));
    const snapshot = $derived(inventory?.connections.find(item => item.document.connection.id === (activeRemote?.connectionId || activeRemote?.endpoint.id)));
    const catalogModel = $derived(snapshot?.document.catalog?.models.find(item => item.model_id === activeRemote?.modelName && item.protocol === activeRemote?.endpoint.wireProtocol));
    const accountRevision = $derived(inventory?.accounts.find(item => item.account.id === snapshot?.document.connection.account_id)?.revision ?? null);

    function handlePromptKeydown(event: KeyboardEvent) {
        if ((event.metaKey || event.ctrlKey) && event.key === 'Enter' && !isImeComposingKeyEvent(event, lastCompositionEndMs)) { event.preventDefault(); if (canRun) void run(); }
    }
    async function refreshCapabilities() {
        const signal = catalogRequest?.signal;
        try { const value = await api<ConnectionInventory>('/api/model-connections', { signal }); if (!disposed && !signal?.aborted) inventory = value; }
        catch { if (!disposed && !signal?.aborted) error = t(get(locale), 'connections.loadFailed'); }
    }
    function selectTarget(next: 'local' | 'cloud') {
        if (target === next || busy || startingLocal) return;
        target = next;
        const url = pageLocation.read();
        url.searchParams.set('target', next);
        url.searchParams.delete('model');
        url.searchParams.delete('profile');
        lastAppliedSearch = url.search;
        pageLocation.replace(url);
        void load();
    }
    async function load() {
        catalogRequest?.abort();
        catalogRequest = new AbortController();
        const { signal } = catalogRequest;
        loading = true;
        catalogError = '';
        error = '';
        inventory = undefined;
        try {
            if (target === 'cloud') {
                const remote = await api<{ profiles?: RemoteProfile[] }>('/api/model-profiles', { signal });
                if (signal.aborted) return;
                profiles = remote.profiles ?? [];
                if (availableRemoteProfiles.length) void refreshCapabilities();
                if (!selectedRemoteId) selectedRemoteId = activeRemote?.id ?? '';
                const params = pageLocation.read().searchParams;
                if (availableRemoteProfiles.length || params.has('target') || params.has('profile')) return;
            }
            const local = await api<{ models?: LocalTestModel[] }>('/api/local-models', { signal });
            if (signal.aborted) return;
            localModels = local.models ?? [];
            if (!selectedLocalId) selectedLocalId = activeLocal?.id ?? '';
            if (installedLocalModels.length) target = 'local';
        } catch (cause) { if (!signal.aborted) catalogError = errorMessage(cause); }
        finally { if (!signal.aborted) loading = false; }
    }
    async function run() {
        if (!canRun) return;
        const model = target === 'local' ? activeLocal : activeRemote;
        if (!model) return;
        error = '';
        if (target === 'local' && activeLocal && !activeLocal.running) {
            startingLocal = true;
            try {
                await api(`/api/local-models/${encodeURIComponent(activeLocal.id)}/start`, { method: 'POST', body: JSON.stringify({ stopOthers: true }) });
                await api(`/api/local-models/${encodeURIComponent(activeLocal.id)}/select`, { method: 'POST', body: JSON.stringify({ waitReady: true }) });
                if (disposed) return;
                window.dispatchEvent(new CustomEvent('nola:local-model-changed'));
                window.dispatchEvent(new CustomEvent('nola:models-updated'));
                const refreshed = await api<{ models?: LocalTestModel[] }>('/api/local-models');
                if (!disposed && refreshed.models) localModels = refreshed.models;
            } catch (cause) { if (!disposed) error = errorMessage(cause); startingLocal = false; return; }
            startingLocal = false;
            if (disposed) return;
        }
        clearTimeout(copyTimer);
        copiedOutput = false;
        testedModel = activeName || model.id;
        testedContext = contextWindowTokens;
        busy = true; compactPane = 'output'; output = ''; outputLength = 0; firstTokenMs = totalMs = lastUsage = null;
        const startedAt = Date.now(), runController = new AbortController();
        let pending = '';
        const frames = streamFrames(() => {
            if (!pending || disposed) return;
            // Keep the same Unicode scalar count as Array.from(output).length
            // without walking the entire transcript on each token.
            const joinedPair = /[\uD800-\uDBFF]$/.test(output) && /^[\uDC00-\uDFFF]/.test(pending);
            outputLength += Array.from(pending).length - Number(joinedPair);
            output += pending;
            pending = '';
        });
        controller = runController;
        try {
            const modelSource = target === 'local' ? 'local' : activeRemote?.endpoint?.id || '';
            const conv = await createV2Conversation({ title: t($locale, 'modelTest.title'), selectedModelSource: modelSource, selectedModelId: model.id }, runController.signal);
            activeConversationId = conv.conversationId;
            const result = await streamV2ChatMessage(conv.conversationId, prompt, {
                onStreamReset: () => {
                    frames.cancel();
                    pending = output = '';
                    outputLength = 0;
                    firstTokenMs = null;
                },
                onTextDelta: delta => {
                    if (!delta) return;
                    firstTokenMs ??= Date.now() - startedAt;
                    pending += delta;
                    frames.schedule();
                },
                onTurnCompleted: (finalText, usage) => {
                    if (finalText && output + pending !== finalText) {
                        // A terminal projection may correct or complete the deltas.
                        output = '';
                        outputLength = 0;
                        pending = finalText;
                        firstTokenMs ??= Date.now() - startedAt;
                    }
                    frames.flush();
                    if (usage) lastUsage = usage;
                },
                onError: msg => { error = msg; },
            }, runController.signal, { modelId: model.id, modelSource });
            if (!result.sawTerminalEvent && !runController.signal.aborted) error = t($locale, 'chatPage.uncertain');
            totalMs = Date.now() - startedAt;
        } catch (cause) { if (!runController.signal.aborted) error = errorMessage(cause); }
        finally {
            frames.flush();
            const toDelete = activeConversationId; activeConversationId = null;
            if (controller === runController) controller = null;
            busy = false;
            if (toDelete) void unscopedApi(conversationUrl(toDelete), { method: 'DELETE' }).catch(() => {});
        }
    }
    async function copyOutput() {
        if (!output) return;
        if (!(await copyTextToClipboard(output))) { pushToast(t($locale, 'chatPage.copyFailed'), 'error'); return; }
        clearTimeout(copyTimer); copiedOutput = true; copyTimer = setTimeout(() => { copiedOutput = false; }, 1800);
    }
    async function stop() {
        if (stopping) return;
        const targetController = controller, convId = activeConversationId;
        if (!convId) { targetController?.abort(); return; }
        stopping = true; error = '';
        try { await cancelV2Turn(convId); }
        catch (cause) { if (!disposed) { const msg = errorMessage(cause); error = msg; pushToast(msg, 'error'); } }
        finally { targetController?.abort(); if (!disposed) stopping = false; }
    }
    function clear() { if (!busy) { copiedOutput = false; output = error = testedModel = ''; outputLength = 0; firstTokenMs = totalMs = lastUsage = null; } }
    onMount(() => {
        void load();
        return () => {
            disposed = true; clearTimeout(copyTimer);
            catalogRequest?.abort();
            const convId = activeConversationId; activeConversationId = null; controller?.abort();
            if (convId) void cancelV2Turn(convId).catch(() => {}).finally(() => { void unscopedApi(conversationUrl(convId), { method: 'DELETE', keepalive: true }).catch(() => {}); });
        };
    });
</script>

{#snippet tabButton(selected: boolean, controls: string, label: string, onclick: () => void, disabled = false)}
    <button type="button" role="tab" aria-selected={selected} aria-controls={controls} tabindex={selected ? 0 : -1} {onclick} onkeydown={navigateTabs} {disabled}>{label}</button>
{/snippet}
{#snippet runButton(extraClass = '', testId?: string)}
    <button type="button" class="primary {extraClass}" data-testid={testId} onclick={busy ? () => void stop() : () => void run()} disabled={loading || stopping || startingLocal || (!busy && !canRun)}>{primaryRunLabel}</button>
{/snippet}

<svelte:head>{#if pageLocation.active()}<title>{t($locale, 'modelTest.title')} — Nola</title>{/if}</svelte:head>
<div class="model-test-page">
    <header class="page-header">
        <div class="header-title-group">
            <a class="button back-btn" href={backHref} data-testid="model-test-back"><svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6" /></svg><span>{t($locale, 'modelTest.back')}</span></a>
            <div><h1>{t($locale, 'modelTest.title')}</h1><p class="muted">{t($locale, 'modelTest.subtitle')}</p></div>
        </div>
        {#if !catalogError && !loading && (target === 'local' ? activeLocal : activeRemote)}
            <a class="button" href={modelTestParametersUrl(target, (target === 'local' ? activeLocal : activeRemote)!.id)}>{t($locale, 'modelTest.parameters')}</a>
        {/if}
    </header>
    {#if error}<p class="notice error" role="alert">{error}</p>{/if}

    <div class="tabs compact-panes" use:slideTabs={compactPane} role="tablist" aria-label={t($locale, 'modelTest.pane')}>
        {@render tabButton(compactPane === 'setup', `${componentId}-setup`, t($locale, 'modelTest.setup'), () => (compactPane = 'setup'))}
        {@render tabButton(compactPane === 'output', `${componentId}-output`, t($locale, 'modelTest.output'), () => (compactPane = 'output'))}
    </div>

    <div class="model-test-grid" data-active-pane={compactPane}>
        <section id="{componentId}-setup" aria-labelledby="{componentId}-setup-title" class="card setup">
            <h2 id="{componentId}-setup-title">{t($locale, 'modelTest.setup')}</h2>
            <div class="tabs" use:slideTabs={target} role="tablist" aria-label={t($locale, 'models.type')}>
                {@render tabButton(target === 'local', `${componentId}-model-panel`, t($locale, 'models.local'), () => selectTarget('local'), busy || startingLocal)}
                {@render tabButton(target === 'cloud', `${componentId}-model-panel`, t($locale, 'models.api'), () => selectTarget('cloud'), busy || startingLocal)}
            </div>
            <div id="{componentId}-model-panel" class="model-select" role="tabpanel">
                {#if loading}
                    <p role="status">{t($locale, 'activity.refreshing')}</p>
                {:else if catalogError}
                    <div class="no-model"><span role="alert">{catalogError}</span>
                        <button type="button" onclick={() => void load()}>{t($locale, 'models.reload')}</button>
                    </div>
                {:else if emptyCatalog}
                    <div class="no-model">
                        <span>{t($locale, 'modelTest.notConfigured')}</span>
                        <a class="button primary" href={backHref} data-testid="model-test-setup">
                            {t($locale, target === 'local' ? 'models.local' : 'chatSession.configureModel')}
                        </a>
                    </div>
                {:else if target === 'local'}
                    <select aria-label={t($locale, 'models.local')} value={activeLocal?.id ?? ''} onchange={e => (selectedLocalId = e.currentTarget.value)} disabled={busy || startingLocal}>
                        {#if !activeLocal}<option value="" disabled>{t($locale, 'modelTest.notConfigured')}</option>{/if}
                        {#each installedLocalModels as model (model.id)}<option value={model.id}>{model.displayName || model.name || model.id} · {t($locale, model.running ? 'models.running' : 'modelTest.stopped')}</option>{/each}
                    </select>
                    {#if activeLocal}
                        <div class="local-status-row"><span class="local-status-badge" data-running={activeLocal.running || undefined}><span class="status-dot" aria-hidden="true"></span>{t($locale, activeLocal.running ? 'models.running' : 'modelTest.stopped')}</span></div>
                        {#if !activeLocal.running}<p class="stopped-hint" role="note">{t($locale, 'modelTest.stoppedHint')}</p>{/if}
                    {/if}
                {:else}
                    <select aria-label={t($locale, 'models.api')} value={activeRemote?.id ?? ''} onchange={e => (selectedRemoteId = e.currentTarget.value)} disabled={busy || startingLocal}>
                        {#if !activeRemote}<option value="" disabled>{t($locale, 'modelTest.notConfigured')}</option>{/if}
                        {#each availableRemoteProfiles as profile (profile.id)}<option value={profile.id}>{profile.displayName || profile.modelName}</option>{/each}
                    </select>
                {/if}
            </div>
            {#if target === 'cloud' && snapshot && catalogModel && activeRemote}{#key activeRemote.id}<ModelCapabilityProbe {snapshot} model={catalogModel} {accountRevision} refresh={refreshCapabilities} />{/key}{/if}
            <label for="{componentId}-prompt">{t($locale, 'modelTest.prompt')}</label>
            <textarea id="{componentId}-prompt" bind:value={prompt} disabled={busy || startingLocal} rows="8" oncompositionend={() => (lastCompositionEndMs = Date.now())} onkeydown={handlePromptKeydown}></textarea>
            {#if !emptyCatalog && !loading && !catalogError}
                <div class="setup-run-row">
                    {@render runButton('inline-run-btn', 'model-test-run-inline')}
                    <p class="muted shortcut-hint">{t($locale, 'modelTest.shortcutRunHint')}</p>
                </div>
            {/if}
        </section>
        <section id="{componentId}-output" aria-labelledby="{componentId}-output-title" class="card output" aria-busy={busy}>
            <header class="output-header">
                <h2 id="{componentId}-output-title">{t($locale, 'modelTest.output')}</h2>
                <div class="output-actions">
                    {#if busy}{@render runButton('compact-stop')}{/if}
                    <button type="button" class="output-icon-btn" class:copied={copiedOutput} aria-label={t($locale, copiedOutput ? 'modelTest.copied' : 'modelTest.copyOutput')} title={t($locale, copiedOutput ? 'modelTest.copied' : 'modelTest.copyOutput')} onclick={() => void copyOutput()} disabled={!output}>
                        <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width={copiedOutput ? '2.1' : '1.85'} stroke-linecap="round" stroke-linejoin="round">{#if copiedOutput}<path d="M20 6 9 17l-5-5" />{:else}<rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />{/if}</svg>
                    </button>
                    <button type="button" onclick={clear} disabled={busy || (!output && !error)}>{t($locale, 'modelTest.clear')}</button>
                </div>
            </header>
            {#if output}
                <div class="rendered-output"><Markdown source={output} streaming={busy} /></div>
            {:else if busy}
                <p role="status" class="muted">{t($locale, 'modelTest.running')}</p>
            {:else if !error}
                <p class="muted">{t($locale, 'modelTest.empty')}</p>
            {/if}
            {#if !busy && (firstTokenMs !== null || totalMs !== null)}
                <div class="metrics">
                    <h3>{t($locale, 'modelTest.metrics')} <span>{testedModel}</span></h3>
                    <p>{t($locale, 'modelTest.firstToken')} <strong>{firstTokenMs === null ? '—' : `${(firstTokenMs / 1000).toFixed(2)} s`}</strong></p>
                    <p>{t($locale, 'modelTest.totalTime')} <strong>{totalMs === null ? '—' : `${(totalMs / 1000).toFixed(2)} s`}</strong></p>
                    <p>{t($locale, 'modelTest.characters')} <strong>{outputLength.toLocaleString($locale)}</strong></p>
                    <p>{t($locale, 'chatOverview.context')} <strong>{usedTokens !== null ? `${usedTokens.toLocaleString($locale)}${testedContext ? ` / ${testedContext.toLocaleString($locale)}` : ''}` : '—'}</strong></p>
                    {#if lastUsage}
                        <p class="sub-metric"><span>{t($locale, 'chatInspector.inputTokens')} / {t($locale, 'chatInspector.outputTokens')}</span><strong>{lastUsage.input_tokens.toLocaleString($locale)} / {lastUsage.output_tokens.toLocaleString($locale)}</strong></p>
                        {#if lastUsage.cache_read_tokens > 0}<p class="sub-metric"><span>{t($locale, 'chatInspector.cacheHitRate')}</span><strong>{lastUsage.cache_hit_rate.toFixed(1)}%</strong></p>{/if}
                    {/if}
                    {#if contextFraction !== null}<progress value={contextFraction} max="1" aria-label={t($locale, 'chatOverview.context')}></progress>{/if}
                </div>
            {/if}
        </section>
    </div>
</div>

<style>
    .model-test-page { min-height: 100%; container-type: inline-size; container-name: model-test; }
    .page-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 20px; }
    .header-title-group { min-width: 0; flex: 1 1 12ch; display: flex; flex-wrap: wrap; align-items: center; gap: 14px; }
    .back-btn { display: inline-flex; align-items: center; gap: 6px; white-space: nowrap; }
    .compact-stop { display: none; }
    .no-model { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; color: var(--content); }
    .model-test-page > .notice { max-width: 1120px; margin: 0 auto 16px; padding: 12px 16px; }
    .compact-panes { display: none; max-width: 1120px; margin: 0 auto 12px; padding-inline: 16px; }
    .model-test-grid { display: grid; align-items: start; grid-template-columns: minmax(280px, 360px) minmax(0, 1fr); gap: 16px; max-width: 1120px; margin-inline: auto; padding: 0 32px 32px; }
    .card {
        min-width: 0; padding: 18px; background: var(--group-bg);
        border: 0; border-radius: var(--panel-radius); box-shadow: none;
    }
    .setup { display: flex; flex-direction: column; gap: 12px; }
    .setup label { font-size: var(--text-panel); font-weight: 550; }
    .model-select { display: flex; flex-direction: column; gap: 8px; }
    .model-select select, .setup textarea {
        width: 100%; border-radius: var(--field-radius); min-height: 38px; text-overflow: ellipsis;
    }
    .output > p.muted { margin: 0; color: var(--content); font-size: var(--text-panel); line-height: 1.5; }
    .output > p.muted { padding: 20px 12px; text-align: center; }
    .local-status-row { display: flex; align-items: center; gap: 8px; }
    .local-status-badge { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; font-weight: 550; padding: 2px 10px; border-radius: 999px; border: 1px solid var(--border); background: var(--panel); color: var(--muted); }
    .local-status-badge[data-running] { color: var(--content); border-color: color-mix(in srgb, var(--success, #22c55e) 40%, var(--border)); background: color-mix(in srgb, var(--success, #22c55e) 12%, transparent); }
    .local-status-badge .status-dot { width: 7px; height: 7px; border-radius: 999px; background: var(--muted); opacity: 0.65; }
    .local-status-badge[data-running] .status-dot { background: var(--success, #22c55e); opacity: 1; }
    .stopped-hint {
        margin: 0; font-size: var(--text-panel); line-height: 1.5; padding: 10px 12px;
        border-radius: var(--field-radius); background: var(--row-selected); color: var(--content);
    }
    .setup-run-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .inline-run-btn { min-height: 38px; padding-inline: 18px; } .shortcut-hint { margin: 0; font-size: 12px; }
    .metrics h3 { display: flex; flex-wrap: wrap; gap: 6px 12px; align-items: baseline; justify-content: space-between; margin: 0 0 10px; }
    .metrics h3 span { color: var(--muted); font-weight: 500; font-size: var(--text-panel); overflow-wrap: anywhere; }
    .metrics { padding-top: 12px; border-top: 1px solid var(--row-divider); }
    .metrics p { display: flex; justify-content: space-between; gap: 8px; margin: 6px 0; font-size: 13px; }
    .metrics strong { font-variant-numeric: tabular-nums; text-align: end; overflow-wrap: anywhere; }
    .metrics .sub-metric { font-size: 12px; color: var(--muted); } .metrics progress { width: 100%; height: 6px; }
    .output { display: flex; flex-direction: column; gap: 12px; align-items: stretch; } .output .rendered-output { min-width: 0; overflow-wrap: anywhere; }
    .output-header { display: flex; flex-wrap: wrap; padding-bottom: 12px; border-bottom: 1px solid var(--row-divider); align-items: center; justify-content: space-between; gap: 8px; }
    .output-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .output-icon-btn { display: inline-grid; place-items: center; width: 32px; min-width: 32px; min-height: 32px; padding: 0; border-radius: 7px; border: 1px solid transparent; background: transparent; box-shadow: none; color: var(--muted); cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    .output-icon-btn:hover:not(:disabled), .output-icon-btn:focus-visible:not(:disabled) { color: var(--content); background: var(--composer-pill-hover-bg); }
    .output-icon-btn.copied { color: var(--success); }
    @media (pointer: coarse), (max-width: 760px) {
        .shortcut-hint { display: none; }
        .setup-run-row .inline-run-btn { flex: 1; }
        .output-icon-btn { width: 44px; min-width: 44px; min-height: 44px; }
        .model-select select, .inline-run-btn { min-height: 44px; }
    }
    @container model-test (max-width: 820px) {
        .compact-stop { display: inline-flex; }
        .setup h2 { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
        .header-title-group .back-btn, .header-title-group p { display: none; }
        .header-title-group h1 { margin: 0; text-wrap: balance; }
        .model-test-page .page-header > a { min-height: var(--control-hit-size); }
        .compact-panes > button { flex: 1; }
        .model-test-grid > .card { animation: section-arrive var(--motion-base) ease-out; }
        .compact-panes { display: flex; gap: 4px; margin-inline: 16px; padding-inline: 4px; border-radius: 999px; }
        .setup textarea { height: clamp(104px, 15dvh, 150px); min-height: 96px; resize: vertical; }
        .setup { gap: 10px; } .model-test-grid .card { padding: 16px; } .header-title-group { gap: 10px; }
        .model-test-page .page-header { gap: 12px; } .model-test-grid { grid-template-columns: minmax(0, 1fr); padding: 0 16px 24px; }
        .model-test-grid[data-active-pane='setup'] .output, .model-test-grid[data-active-pane='output'] .setup { display: none; }
    }
</style>
