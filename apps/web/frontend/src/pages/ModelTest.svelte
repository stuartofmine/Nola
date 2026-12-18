<script module lang="ts">
    import type { LocalTestModel } from '../lib/modelTest';
    import type { RemoteProfile } from '../lib/modelProfiles';

    let cachedProfiles: RemoteProfile[] = [];
    let cachedLocalModels: LocalTestModel[] = [];
    let cachedLoaded = false;
</script>

<script lang="ts">
    import { onMount, untrack } from 'svelte';
    import { get } from 'svelte/store';
    import { api as unscopedApi, errorMessage } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { pushToast } from '../lib/toast';
    import { workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    import { locale, t } from '../lib/i18n';
    import { activeApiTestModel, activeLocalTestModel, modelTestParametersUrl } from '../lib/modelTest';
    import {
        cancelV2Turn,
        createV2Conversation,
        streamV2ChatMessage,
        type V2TokenUsage,
    } from '../lib/v2Chat';
    import { conversationUrl } from '../lib/chatConversations';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import ModelCapabilityProbe from '../components/ModelCapabilityProbe.svelte';
    import type { ConnectionInventory } from '../lib/modelConnections';
    import Markdown from '../components/Markdown.svelte';

    const api = workspacePageApi(unscopedApi);
    const pageLocation = workspacePageLocation();
    const componentId = $props.id();

    const initialParams = untrack(() => pageLocation.read().searchParams);
    const requestedProfileId = initialParams.get('profile')?.trim() ?? '';
    const requestedTarget = initialParams.get('target')?.trim() ?? '';
    const requestedModelId = initialParams.get('model')?.trim() ?? '';

    let target = $state<'local' | 'cloud'>(
        requestedTarget === 'local' || (!!requestedModelId && requestedTarget !== 'cloud') ? 'local' : 'cloud',
    );
    let compactPane = $state<'setup' | 'output'>('setup');
    let prompt = $state(t(get(locale), 'modelTest.defaultPrompt'));
    let output = $state('');
    let error = $state('');
    let loading = $state(!cachedLoaded);
    let busy = $state(false);
    let startingLocal = $state(false);
    let firstTokenMs = $state<number | null>(null);
    let totalMs = $state<number | null>(null);
    let lastUsage = $state<V2TokenUsage | null>(null);
    let profiles = $state<RemoteProfile[]>(cachedProfiles);
    let localModels = $state<LocalTestModel[]>(cachedLocalModels);
    let selectedLocalId = $state(requestedModelId);
    let selectedRemoteId = $state(requestedProfileId);
    let activeConversationId: string | null = null;
    let controller: AbortController | null = null;
    let lastCompositionEndMs = 0;
    let disposed = false;

    let lastAppliedSearch = untrack(() => pageLocation.read().search);
    $effect(() => {
        if (!pageLocation.active()) return;
        const currentUrl = pageLocation.read();
        if (currentUrl.search === lastAppliedSearch) return;
        lastAppliedSearch = currentUrl.search;
        const nextTarget = currentUrl.searchParams.get('target')?.trim() ?? '';
        const nextModel = currentUrl.searchParams.get('model')?.trim() ?? '';
        const nextProfile = currentUrl.searchParams.get('profile')?.trim() ?? '';
        untrack(() => {
            if (nextTarget === 'local' || (nextModel && nextTarget !== 'cloud')) {
                target = 'local';
                if (nextModel) selectedLocalId = nextModel;
            } else if (nextTarget === 'cloud' || nextProfile) {
                target = 'cloud';
                if (nextProfile) selectedRemoteId = nextProfile;
            }
            if (!busy && !startingLocal) void load();
        });
    });

    const installedLocalModels = $derived(localModels.filter(m => m.installed));
    const availableRemoteProfiles = $derived(
        profiles.filter(p => p.enabled !== false && p.endpoint?.enabled !== false && (!p.capabilities || p.capabilities.includes('chat'))),
    );
    const activeRemote = $derived(
        selectedRemoteId ? availableRemoteProfiles.find(p => p.id === selectedRemoteId) : activeApiTestModel(profiles) ?? availableRemoteProfiles[0],
    );
    const activeLocal = $derived(
        installedLocalModels.find(m => m.id === selectedLocalId) ?? activeLocalTestModel(localModels) ?? installedLocalModels[0],
    );
    const activeName = $derived(
        target === 'local'
            ? activeLocal?.displayName || activeLocal?.name || activeLocal?.id
            : activeRemote?.displayName || activeRemote?.modelName,
    );
    const contextWindowTokens = $derived.by(() => {
        if (target === 'cloud') {
            const raw = activeRemote as unknown as Record<string, unknown> | undefined;
            const params = raw?.parameters && typeof raw.parameters === 'object'
                ? (raw.parameters as Record<string, unknown>)
                : undefined;
            const win = Number(
                params?.maxContextLength ??
                    raw?.contextWindow ??
                    raw?.context_window ??
                    raw?.maxContextTokens ??
                    0,
            );
            return Number.isFinite(win) && win > 0 ? win : null;
        }
        const raw = activeLocal as unknown as Record<string, unknown> | undefined;
        const params = raw?.parameters && typeof raw.parameters === 'object'
            ? (raw.parameters as Record<string, unknown>)
            : undefined;
        const win = Number(
            params?.contextTokens ??
                raw?.contextWindowTokens ??
                raw?.contextWindow ??
                raw?.context_window ??
                0,
        );
        return Number.isFinite(win) && win > 0 ? win : null;
    });
    const usedTokens = $derived(lastUsage ? lastUsage.input_tokens + lastUsage.output_tokens : null);
    const contextFraction = $derived(
        usedTokens !== null && contextWindowTokens ? Math.min(1, usedTokens / contextWindowTokens) : null,
    );
    const localNeedsStart = $derived(target === 'local' && !!activeLocal && !activeLocal.running);
    const canRun = $derived(!loading && !!activeName && !!prompt.trim() && !busy && !startingLocal);
    const primaryRunLabel = $derived(
        startingLocal
            ? t($locale, 'modelTest.startingModel')
            : busy
              ? t($locale, 'modelTest.stop')
              : localNeedsStart
                ? t($locale, 'modelTest.startAndTest')
                : t($locale, 'modelTest.runTest'),
    );
    const backHref = $derived(target === 'local' ? '/models?tab=local' : '/models');

    function navigateTabs(event: KeyboardEvent) {
        const button = event.currentTarget as HTMLButtonElement;
        const tabs = Array.from(button.parentElement?.querySelectorAll<HTMLButtonElement>('button[role="tab"]:enabled') ?? []);
        const index = tabs.indexOf(button);
        if (index < 0 || !tabs.length) return;
        const next =
            event.key === 'Home'
                ? 0
                : event.key === 'End'
                  ? tabs.length - 1
                  : event.key === 'ArrowRight'
                    ? (index + 1) % tabs.length
                    : event.key === 'ArrowLeft'
                      ? (index + tabs.length - 1) % tabs.length
                      : -1;
        if (next < 0) return;
        event.preventDefault();
        tabs[next].focus();
        tabs[next].click();
    }

    function handlePromptKeydown(event: KeyboardEvent) {
        if ((event.metaKey || event.ctrlKey) && event.key === 'Enter' && !isImeComposingKeyEvent(event, lastCompositionEndMs)) {
            event.preventDefault();
            if (canRun) void run();
        }
    }

    let inventory = $state<ConnectionInventory>();
    const snapshot = $derived(inventory?.connections.find(item =>
        item.document.connection.id === (activeRemote?.connectionId || activeRemote?.endpoint.id)));
    const catalogModel = $derived(snapshot?.document.catalog?.models.find(item =>
        item.model_id === activeRemote?.modelName && item.protocol === activeRemote?.endpoint.wireProtocol));
    const accountRevision = $derived(inventory?.accounts.find(item =>
        item.account.id === snapshot?.document.connection.account_id)?.revision ?? null);

    async function refreshCapabilities() {
        try {
            const value = await api<ConnectionInventory>('/api/model-connections');
            if (!disposed) inventory = value;
        } catch {
            if (!disposed) error = t(get(locale), 'connections.loadFailed');
        }
    }

    async function load() {
        if (!profiles.length && !localModels.length && !cachedLoaded) {
            loading = true;
        }
        error = '';
        try {
            const [remote, local] = await Promise.all([
                api<{ profiles?: RemoteProfile[] }>('/api/model-profiles'),
                api<{ models?: LocalTestModel[] }>('/api/local-models'),
            ]);
            if (disposed) return;
            profiles = remote.profiles ?? [];
            if (profiles.length) void refreshCapabilities();
            localModels = local.models ?? [];
            cachedProfiles = profiles;
            cachedLocalModels = localModels;
            cachedLoaded = true;
            if (!selectedLocalId) selectedLocalId = activeLocalTestModel(localModels)?.id ?? installedLocalModels[0]?.id ?? '';
            if (!selectedRemoteId) selectedRemoteId = activeApiTestModel(profiles)?.id ?? availableRemoteProfiles[0]?.id ?? '';
            if (!requestedProfileId && !requestedTarget && !requestedModelId && !availableRemoteProfiles.length && installedLocalModels.length) target = 'local';
        } catch (cause) {
            if (!disposed) error = errorMessage(cause);
        } finally {
            if (!disposed) loading = false;
        }
    }

    async function run() {
        if (!canRun) return;
        const model = target === 'local' ? activeLocal : activeRemote;
        if (!model) return;
        error = '';
        if (target === 'local' && activeLocal && !activeLocal.running) {
            startingLocal = true;
            try {
                await api(`/api/local-models/${encodeURIComponent(activeLocal.id)}/start`, {
                    method: 'POST',
                    body: JSON.stringify({ stopOthers: true }),
                });
                await api(`/api/local-models/${encodeURIComponent(activeLocal.id)}/select`, {
                    method: 'POST',
                    body: JSON.stringify({ waitReady: true }),
                });
                if (disposed) return;
                window.dispatchEvent(new CustomEvent('nola:local-model-changed'));
                window.dispatchEvent(new CustomEvent('nola:models-updated'));
                const refreshed = await api<{ models?: LocalTestModel[] }>('/api/local-models');
                if (!disposed && refreshed.models) {
                    localModels = refreshed.models;
                    cachedLocalModels = localModels;
                }
            } catch (cause) {
                if (!disposed) error = errorMessage(cause);
                startingLocal = false;
                return;
            }
            startingLocal = false;
            if (disposed) return;
        }
        busy = true;
        compactPane = 'output';
        output = '';
        firstTokenMs = null;
        totalMs = null;
        lastUsage = null;
        const startedAt = Date.now();
        const runController = new AbortController();
        controller = runController;
        try {
            const modelSource = target === 'local' ? 'local' : activeRemote?.endpoint?.id || '';
            const conv = await createV2Conversation(
                {
                    title: t($locale, 'modelTest.title'),
                    selectedModelSource: modelSource,
                    selectedModelId: model.id,
                },
                runController.signal,
            );
            activeConversationId = conv.conversationId;
            const result = await streamV2ChatMessage(
                conv.conversationId,
                prompt,
                {
                    onStreamReset: () => {
                        output = '';
                        firstTokenMs = null;
                    },
                    onTextDelta: delta => {
                        if (firstTokenMs === null) firstTokenMs = Date.now() - startedAt;
                        output += delta;
                    },
                    onTurnCompleted: (finalText, usage) => {
                        if (!output && finalText) {
                            output = finalText;
                            firstTokenMs ??= Date.now() - startedAt;
                        }
                        if (usage) lastUsage = usage;
                    },
                    onError: msg => {
                        error = msg;
                    },
                },
                runController.signal,
                { modelId: model.id, modelSource },
            );
            if (!result.sawTerminalEvent && !runController.signal.aborted) {
                error = t($locale, 'chatPage.uncertain');
            }
            totalMs = Date.now() - startedAt;
        } catch (cause) {
            if (!runController.signal.aborted) error = errorMessage(cause);
        } finally {
            const toDelete = activeConversationId;
            activeConversationId = null;
            if (controller === runController) controller = null;
            busy = false;
            if (toDelete) {
                void unscopedApi(conversationUrl(toDelete), { method: 'DELETE' }).catch(() => {});
            }
        }
    }

    let stopping = $state(false);
    let copiedOutput = $state(false);
    let copyTimer: ReturnType<typeof setTimeout> | undefined;

    async function copyOutput() {
        if (!output) return;
        const ok = await copyTextToClipboard(output);
        if (!ok) {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        clearTimeout(copyTimer);
        copiedOutput = true;
        copyTimer = setTimeout(() => {
            copiedOutput = false;
        }, 1800);
    }

    async function stop() {
        if (stopping) return;
        const targetController = controller;
        const convId = activeConversationId;
        if (!convId) {
            targetController?.abort();
            return;
        }
        stopping = true;
        error = '';
        try {
            await cancelV2Turn(convId);
        } catch (cause) {
            if (!disposed) {
                const msg = errorMessage(cause);
                error = msg;
                pushToast(msg, 'error');
            }
        } finally {
            targetController?.abort();
            if (!disposed) stopping = false;
        }
    }

    function clear() {
        if (busy) return;
        output = '';
        error = '';
        firstTokenMs = null;
        totalMs = null;
        lastUsage = null;
    }

    onMount(() => {
        void load();
        return () => {
            disposed = true;
            clearTimeout(copyTimer);
            const convId = activeConversationId;
            activeConversationId = null;
            controller?.abort();
            if (convId) {
                void cancelV2Turn(convId)
                    .catch(() => {})
                    .finally(() => {
                        void unscopedApi(conversationUrl(convId), { method: 'DELETE', keepalive: true }).catch(() => {});
                    });
            }
        };
    });
</script>

<svelte:head>{#if pageLocation.active()}<title>{t($locale, 'modelTest.title')} — Nola</title>{/if}</svelte:head>
<div class="model-test-page">
    <header class="page-header">
        <div class="header-title-group">
            <a class="button back-btn" href={backHref} data-testid="model-test-back">
                <span aria-hidden="true">←</span>
                <span>{t($locale, 'modelTest.back')}</span>
            </a>
            <div>
                <h1>{t($locale, 'modelTest.title')}</h1>
                <p class="muted">{t($locale, 'modelTest.subtitle')}</p>
            </div>
        </div>
        <div class="actions">
            {#if target === 'local' ? activeLocal : activeRemote}
                <a class="button" href={modelTestParametersUrl(target, (target === 'local' ? activeLocal : activeRemote)!.id)}>
                    {t($locale, 'modelTest.parameters')}
                </a>
            {/if}
            <button type="button" class="primary" onclick={busy ? () => void stop() : () => void run()} disabled={loading || stopping || startingLocal || (!busy && !canRun)}>
                {primaryRunLabel}
            </button>
        </div>
    </header>
    {#if error}<p class="notice error" role="alert">{error}</p>{/if}

    <div class="tabs compact-panes" role="tablist" aria-label={t($locale, 'modelTest.pane')}>
        <button
            type="button"
            role="tab"
            aria-selected={compactPane === 'setup'}
            aria-controls="{componentId}-setup"
            tabindex={compactPane === 'setup' ? 0 : -1}
            onclick={() => (compactPane = 'setup')}
            onkeydown={navigateTabs}
        >
            {t($locale, 'modelTest.setup')}
        </button>
        <button
            type="button"
            role="tab"
            aria-selected={compactPane === 'output'}
            aria-controls="{componentId}-output"
            tabindex={compactPane === 'output' ? 0 : -1}
            onclick={() => (compactPane = 'output')}
            onkeydown={navigateTabs}
        >
            {t($locale, 'modelTest.output')}
        </button>
    </div>

    <div class="model-test-grid" data-active-pane={compactPane}>
        <section id="{componentId}-setup" aria-labelledby="{componentId}-setup-title" class="card setup">
            <h2 id="{componentId}-setup-title">{t($locale, 'modelTest.setup')}</h2>
            <div class="tabs" role="tablist" aria-label={t($locale, 'models.type')}>
                <button
                    type="button"
                    role="tab"
                    aria-selected={target === 'local'}
                    aria-controls="{componentId}-model-panel"
                    tabindex={target === 'local' ? 0 : -1}
                    onclick={() => (target = 'local')}
                    onkeydown={navigateTabs}
                    disabled={busy}
                >
                    {t($locale, 'models.local')}
                </button>
                <button
                    type="button"
                    role="tab"
                    aria-selected={target === 'cloud'}
                    aria-controls="{componentId}-model-panel"
                    tabindex={target === 'cloud' ? 0 : -1}
                    onclick={() => (target = 'cloud')}
                    onkeydown={navigateTabs}
                    disabled={busy}
                >
                    {t($locale, 'models.api')}
                </button>
            </div>
            <div id="{componentId}-model-panel" class="model-select" role="tabpanel">
                {#if target === 'local'}
                    {#if installedLocalModels.length}
                        <select aria-label={t($locale, 'models.local')} value={activeLocal?.id ?? ''} onchange={e => (selectedLocalId = e.currentTarget.value)} disabled={busy || startingLocal}>
                            {#each installedLocalModels as model (model.id)}
                                <option value={model.id}>
                                    {model.displayName || model.name || model.id} · {t($locale, model.running ? 'models.running' : 'modelTest.stopped')}
                                </option>
                            {/each}
                        </select>
                        {#if activeLocal}
                            <div class="local-status-row">
                                <span class="local-status-badge" data-running={activeLocal.running || undefined}>
                                    <span class="status-dot" aria-hidden="true"></span>
                                    {t($locale, activeLocal.running ? 'models.running' : 'modelTest.stopped')}
                                </span>
                            </div>
                            {#if !activeLocal.running}
                                <p class="stopped-hint" role="note">{t($locale, 'modelTest.stoppedHint')}</p>
                            {/if}
                        {/if}
                    {:else}
                        <div class="model-name muted">{t($locale, 'modelTest.notConfigured')}</div>
                    {/if}
                {:else if availableRemoteProfiles.length}
                    <select aria-label={t($locale, 'models.api')} value={activeRemote?.id ?? ''} onchange={e => (selectedRemoteId = e.currentTarget.value)} disabled={busy || startingLocal}>
                        {#if !activeRemote}<option value="" disabled>{t($locale, 'modelTest.notConfigured')}</option>{/if}
                        {#each availableRemoteProfiles as profile (profile.id)}
                            <option value={profile.id}>{profile.displayName || profile.modelName}</option>
                        {/each}
                    </select>
                {:else}
                    <div class="model-name muted">{t($locale, 'modelTest.notConfigured')}</div>
                {/if}
            </div>
            {#if target === 'cloud' && snapshot && catalogModel && activeRemote}
                {#key activeRemote.id}
                    <ModelCapabilityProbe {snapshot} model={catalogModel} {accountRevision} refresh={refreshCapabilities} />
                {/key}
            {/if}
            <label for="{componentId}-prompt">{t($locale, 'modelTest.prompt')}</label>
            <textarea
                id="{componentId}-prompt"
                bind:value={prompt}
                disabled={busy || startingLocal}
                rows="8"
                oncompositionend={() => (lastCompositionEndMs = Date.now())}
                onkeydown={handlePromptKeydown}
            ></textarea>
            <div class="setup-run-row">
                <button
                    type="button"
                    class="primary inline-run-btn"
                    data-testid="model-test-run-inline"
                    onclick={busy ? () => void stop() : () => void run()}
                    disabled={loading || stopping || startingLocal || (!busy && !canRun)}
                >
                    {primaryRunLabel}
                </button>
                <p class="muted shortcut-hint">{t($locale, 'modelTest.shortcutRunHint')}</p>
            </div>
            <div class="metrics">
                <h3>{t($locale, 'modelTest.metrics')}</h3>
                <p>{t($locale, 'modelTest.firstToken')} <strong>{firstTokenMs === null ? '—' : `${(firstTokenMs / 1000).toFixed(2)} s`}</strong></p>
                <p>{t($locale, 'modelTest.totalTime')} <strong>{totalMs === null ? '—' : `${(totalMs / 1000).toFixed(2)} s`}</strong></p>
                <p>{t($locale, 'modelTest.characters')} <strong>{[...output].length}</strong></p>
                <p>
                    {t($locale, 'chatOverview.context')}
                    <strong>
                        {#if usedTokens !== null}
                            {usedTokens.toLocaleString($locale)}{contextWindowTokens ? ` / ${contextWindowTokens.toLocaleString($locale)}` : ''}
                        {:else}
                            —
                        {/if}
                    </strong>
                </p>
                {#if lastUsage}
                    <p class="sub-metric">
                        <span>{t($locale, 'chatInspector.inputTokens')} / {t($locale, 'chatInspector.outputTokens')}</span>
                        <strong>{lastUsage.input_tokens.toLocaleString($locale)} / {lastUsage.output_tokens.toLocaleString($locale)}</strong>
                    </p>
                    {#if lastUsage.cache_read_tokens > 0}
                        <p class="sub-metric">
                            <span>{t($locale, 'chatInspector.cacheHitRate')}</span>
                            <strong>{lastUsage.cache_hit_rate.toFixed(1)}%</strong>
                        </p>
                    {/if}
                {/if}
                {#if contextFraction !== null}
                    <progress value={contextFraction} max="1" aria-label={t($locale, 'chatOverview.context')}></progress>
                {/if}
            </div>
        </section>
        <section id="{componentId}-output" aria-labelledby="{componentId}-output-title" class="card output">
            <header class="output-header">
                <h2 id="{componentId}-output-title">{t($locale, 'modelTest.output')}</h2>
                <div class="output-actions">
                    <button type="button" onclick={() => void copyOutput()} disabled={!output}>{t($locale, copiedOutput ? 'modelTest.copied' : 'modelTest.copyOutput')}</button>
                    <button type="button" onclick={clear} disabled={busy || (!output && !error)}>{t($locale, 'modelTest.clear')}</button>
                </div>
            </header>
            {#if busy}<p role="status" class="muted">{t($locale, 'modelTest.running')}</p>{/if}
            {#if output}
                <div class="rendered-output"><Markdown source={output} streaming={busy} /></div>
            {:else}
                <p class="muted">{t($locale, 'modelTest.empty')}</p>
            {/if}
        </section>
    </div>
</div>

<style>
    .model-test-page { min-height: 100%; container-type: inline-size; container-name: model-test; }
    .page-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 20px; }
    .header-title-group { display: flex; flex-wrap: wrap; align-items: center; gap: 14px; }
    .back-btn { display: inline-flex; align-items: center; gap: 6px; white-space: nowrap; }
    .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
    .model-test-page > .notice { max-width: 1120px; margin: 0 auto 16px; padding: 12px 16px; }
    .compact-panes { display: none; max-width: 1120px; margin: 0 auto 12px; padding-inline: 16px; }
    .model-test-grid { display: grid; align-items: start; grid-template-columns: minmax(280px, 360px) minmax(0, 1fr); gap: 16px; max-width: 1120px; margin-inline: auto; padding: 0 32px 32px; }
    .card { min-width: 0; padding: 20px; }
    .setup { display: flex; flex-direction: column; gap: 12px; }
    .model-select { display: flex; flex-direction: column; gap: 8px; }
    .model-select select { width: 100%; }
    .local-status-row { display: flex; align-items: center; gap: 8px; }
    .local-status-badge { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; font-weight: 550; padding: 2px 10px; border-radius: 999px; border: 1px solid var(--border); background: var(--panel); color: var(--muted); }
    .local-status-badge[data-running] { color: var(--content); border-color: color-mix(in srgb, var(--success, #22c55e) 40%, var(--border)); background: color-mix(in srgb, var(--success, #22c55e) 12%, transparent); }
    .local-status-badge .status-dot { width: 7px; height: 7px; border-radius: 999px; background: var(--muted); opacity: 0.65; }
    .local-status-badge[data-running] .status-dot { background: var(--success, #22c55e); opacity: 1; }
    .stopped-hint { margin: 0; font-size: 12px; line-height: 1.45; padding: 8px 10px; border-radius: 8px; background: var(--panel); border: 1px solid var(--border); color: var(--muted); }
    .setup-run-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .inline-run-btn { min-height: 38px; padding-inline: 18px; }
    .shortcut-hint { margin: 0; font-size: 12px; }
    .metrics p { display: flex; justify-content: space-between; gap: 8px; margin: 6px 0; font-size: 13px; }
    .metrics .sub-metric { font-size: 12px; color: var(--muted); }
    .metrics progress { width: 100%; height: 6px; }
    .output { display: flex; flex-direction: column; gap: 12px; align-items: stretch; }
    .output .rendered-output { min-width: 0; overflow-wrap: anywhere; }
    .output-header { display: flex; flex-wrap: wrap; padding-bottom: 12px; border-bottom: 1px solid var(--hairline); align-items: center; justify-content: space-between; gap: 8px; }
    .output-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    @container model-test (max-width: 820px) {
        .compact-panes { display: flex; gap: 4px; padding-inline: 4px; }
        .setup textarea { height: clamp(104px, 15dvh, 150px); min-height: 96px; resize: vertical; }
        .setup { gap: 10px; }
        .model-test-grid .card { padding: 16px; }
        .header-title-group { gap: 10px; }
        .model-test-page .page-header { gap: 12px; }
        .model-test-grid { grid-template-columns: minmax(0, 1fr); padding: 0 16px 24px; }
        .model-test-grid[data-active-pane='setup'] .output,
        .model-test-grid[data-active-pane='output'] .setup { display: none; }
    }
</style>
