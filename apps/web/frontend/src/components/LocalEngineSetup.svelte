<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import {
        api as unscopedApi,
        ApiError,
        errorMessage,
        fetchLocalEngineStatus,
        removeLocalEngineRuntime,
    } from '../lib/api';
    import { t, locale } from '../lib/i18n';
    import { latestRequest } from '../lib/latestRequest';
    import {
        engineName,
        engineGuideUrl,
        engineSetupActive,
        modelByteSize,
        normalizeEngineStatus,
        type EngineSetupState,
        type EngineStatus,
        type EngineVariant,
        type LocalEngine,
    } from '../lib/modelAcquisition';
    import { workspacePageApi } from '../lib/workspacePageLocation';

    let {
        engine = $bindable(),
        alternative,
        runningName,
        nativeRuntime,
        initialEngineSetup = null,
        onStatus,
        openConnections,
    }: {
        engine: LocalEngine;
        alternative?: LocalEngine;
        runningName?: string;
        nativeRuntime: string;
        initialEngineSetup?: EngineSetupState | null;
        onStatus: (status: EngineStatus) => void;
        openConnections: () => void;
    } = $props();
    const api = workspacePageApi(unscopedApi);
    const reads = latestRequest<{engineStatus?: EngineStatus}>();
    let status = $state<EngineStatus>();
    let setupState = $state<EngineSetupState | null>(null);
    let checking = $state(false);
    let installing = $state<LocalEngine>();
    let cancelling = $state(false);
    let removing = $state<LocalEngine>();
    let confirmingRemove = $state(false);
    let selectedVariant = $state('');
    let error = $state('');
    let alive = true;
    let checkVersion = 0;
    let pollTimer: ReturnType<typeof setTimeout> | undefined;
    let panel = $state<HTMLElement>();

    export function reveal() {
        panel?.scrollIntoView({block:'center'});
        panel?.focus({preventScroll:true});
    }

    const current = $derived(status?.engine === engine ? status : undefined);
    const guide = $derived(engineGuideUrl(current?.guideUrl));
    const variants = $derived<EngineVariant[]>(current?.availableVariants ?? []);
    const activeSetup = $derived(setupState && setupState.engine === engine ? setupState : null);
    const setupInProgress = $derived(installing === engine || engineSetupActive(activeSetup));
    const isBusy = $derived(checking || setupInProgress || removing === engine);
    const setupPercent = $derived.by(() => {
        if (!activeSetup) return null;
        if (activeSetup.totalBytes && activeSetup.totalBytes > 0) {
            return Math.max(0, Math.min(100, Math.round((activeSetup.downloadedBytes / activeSetup.totalBytes) * 100)));
        }
        if (Number.isFinite(activeSetup.percent) && activeSetup.percent > 0) {
            return Math.max(0, Math.min(100, Math.round(activeSetup.percent)));
        }
        return null;
    });
    const setupPhaseLabel = $derived.by(() => {
        const phase = activeSetup?.phase || activeSetup?.status || 'downloading';
        switch (phase) {
            case 'queued':
                return t($locale, 'local.setup.phaseQueued');
            case 'verifying':
                return t($locale, 'local.setup.phaseVerifying');
            case 'extracting':
                return t($locale, 'local.setup.phaseExtracting');
            case 'cancelling':
                return t($locale, 'local.setup.phaseCancelling');
            default:
                return t($locale, 'local.setup.phaseDownloading');
        }
    });
    const displayError = $derived(
        error ||
            (activeSetup?.status === 'failed' ? activeSetup.error || activeSetup.message || '' : ''),
    );
    const isSwitchingVariant = $derived(
        Boolean(
            engine === 'llama.cpp' &&
            current?.ready &&
            selectedVariant &&
            selectedVariant !== (current.installedVariant ?? '')
        )
    );
    const activeVariantLabel = $derived.by(() => {
        if (!current) return '';
        const installedId = current.installedVariant?.trim();
        const matched = installedId ? variants.find(v => v.id === installedId) : undefined;
        const variantDisplay = matched?.label || installedId || '';
        const parts = [variantDisplay, current.releaseTag?.trim() || ''].filter(Boolean);
        return parts.join(' · ');
    });
    const reasonKey = $derived.by(() => {
        const reason = current?.reason || 'manual';
        if (reason === 'manual' && nativeRuntime) return engine === 'vllm' ? 'local.setup.windowsVllm' : 'local.setup.windowsLlama';
        if (engine === 'vllm' && reason === 'unsupported') return 'local.setup.unsupportedVllm';
        return 'local.setup.' + (['installable','homebrew_missing','unsupported','manual','install_on_host','invalid_override'].includes(reason) ? reason : 'manual');
    });

    $effect(() => {
        const selected = engine;
        untrack(() => {
            clearTimeout(pollTimer);
            status = undefined;
            selectedVariant = '';
            confirmingRemove = false;
            error = '';
            void check(selected);
        });
    });

    $effect(() => {
        const incoming = initialEngineSetup;
        if (!incoming || incoming.engine !== engine) return;
        untrack(() => {
            if (engineSetupActive(incoming)) {
                setupState = incoming;
                installing = engine;
                scheduleSetupPoll(engine);
            } else if (!setupState && incoming.status === 'failed' && incoming.error) {
                setupState = incoming;
            }
        });
    });

    onDestroy(() => {
        alive = false;
        clearTimeout(pollTimer);
        reads.cancel();
    });

    function scheduleSetupPoll(selected: LocalEngine) {
        clearTimeout(pollTimer);
        if (!alive) return;
        pollTimer = setTimeout(() => {
            void pollSetupStatus(selected);
        }, 800);
    }

    async function pollSetupStatus(selected: LocalEngine) {
        if (!alive || selected !== engine) return;
        try {
            const payload = await api<{
                ok?: boolean;
                engineSetup?: EngineSetupState | null;
                engineStatus?: unknown;
                engine_status?: unknown;
            }>('/api/local-models/setup-engine/status?engine=' + encodeURIComponent(selected));
            if (!alive || selected !== engine) return;
            const nextSetup = payload.engineSetup ?? null;
            if (nextSetup) {
                setupState = nextSetup;
            }
            const nextStatus = normalizeEngineStatus(payload.engineStatus ?? payload.engine_status);
            if (nextStatus) {
                receive(nextStatus, selected, !engineSetupActive(nextSetup));
            }
            if (engineSetupActive(nextSetup)) {
                installing = selected;
                scheduleSetupPoll(selected);
            } else {
                installing = undefined;
                cancelling = false;
                if (nextSetup?.status === 'failed') {
                    error = nextSetup.error || nextSetup.message || t($locale, 'local.setup.checkFailed');
                } else if (nextSetup?.status === 'completed') {
                    error = '';
                }
            }
        } catch (cause) {
            if (!alive || selected !== engine) return;
            error = errorMessage(cause);
            installing = undefined;
            cancelling = false;
        }
    }

    function syncSelectedVariant(next: EngineStatus, forceDefault = false) {
        const list = next.availableVariants ?? [];
        if (!list.length) {
            selectedVariant = '';
            return;
        }
        const preferred = next.installedVariant || next.recommendedVariant || list[0].id;
        if (forceDefault || !selectedVariant || !list.some(item => item.id === selectedVariant)) {
            selectedVariant = list.some(item => item.id === preferred) ? preferred : list[0].id;
        }
    }

    async function check(selected: LocalEngine) {
        const version = ++checkVersion;
        checking = true; error = ''; confirmingRemove = false;
        try {
            const value = await reads.run(signal => fetchLocalEngineStatus(selected, { signal, client: api }));
            if (value && alive && selected === engine) {
                receive(value.engineStatus, selected, false);
                if (selected === 'llama.cpp') {
                    void api<{ engineSetup?: EngineSetupState | null }>(
                        '/api/local-models/setup-engine/status?engine=' + encodeURIComponent(selected),
                    ).then(res => {
                        if (!alive || selected !== engine || !res?.engineSetup) return;
                        if (engineSetupActive(res.engineSetup)) {
                            setupState = res.engineSetup;
                            installing = selected;
                            scheduleSetupPoll(selected);
                        } else if (res.engineSetup.status === 'failed' && res.engineSetup.error) {
                            setupState = res.engineSetup;
                        }
                    }).catch(() => {});
                }
            }
        } catch (cause) {
            if (alive && selected === engine) error = errorMessage(cause);
        } finally {
            if (alive && version === checkVersion && selected === engine) checking = false;
        }
    }

    function receive(next: EngineStatus | undefined, selected: LocalEngine, forceDefault = false) {
        if (!next || next.engine !== selected || typeof next.ready !== 'boolean' || typeof next.canInstall !== 'boolean') {
            throw Error(t($locale, 'local.setup.checkFailed'));
        }
        if (selected === engine) {
            status = next;
            syncSelectedVariant(next, forceDefault);
        }
        onStatus(next);
    }

    async function install() {
        if (!current?.canInstall || setupInProgress || removing || checking) return;
        const canSwitch = engine === 'llama.cpp' && current.ready && Boolean(selectedVariant) && selectedVariant !== (current.installedVariant ?? '');
        if (current.ready && !canSwitch) return;
        const selected = engine;
        const chosenVariant = selected === 'llama.cpp' && selectedVariant ? selectedVariant : undefined;
        installing = selected;
        cancelling = false;
        confirmingRemove = false;
        error = '';
        clearTimeout(pollTimer);
        try {
            const body: Record<string, unknown> = {
                engine: selected,
                opt_in_install: true,
                async: true,
            };
            if (chosenVariant) body.variant = chosenVariant;
            const value = await api<{
                ok?: boolean;
                async?: boolean;
                error?: string | null;
                message?: string | null;
                engineSetup?: EngineSetupState | null;
                engineStatus?: unknown;
                engine_status?: unknown;
            }>('/api/local-models/setup-engine', {
                method: 'POST',
                body: JSON.stringify(body),
            });
            if (!alive) return;
            if (selected === engine) {
                ++checkVersion;
                reads.cancel();
                checking = false;
            }
            const nextStatus = normalizeEngineStatus(value.engineStatus ?? value.engine_status);
            if (nextStatus) {
                receive(nextStatus, selected, !engineSetupActive(value.engineSetup));
            }
            if (value.engineSetup) {
                setupState = value.engineSetup;
                if (engineSetupActive(value.engineSetup)) {
                    scheduleSetupPoll(selected);
                    return;
                }
                if (value.engineSetup.status === 'failed') {
                    error = value.engineSetup.error || value.engineSetup.message || value.error || t($locale, 'local.setup.checkFailed');
                }
            } else if (value.ok === false || value.error) {
                error = value.error || value.message || t($locale, 'local.setup.checkFailed');
            }
            installing = undefined;
        } catch (cause) {
            if (alive && selected === engine) {
                if (cause instanceof ApiError && cause.status === 403 && cause.code === 'install_on_host' && current) {
                    receive({...current, canInstall: false, reason: 'install_on_host'}, selected, false);
                } else {
                    error = errorMessage(cause);
                }
            }
            if (alive) installing = undefined;
        }
    }

    async function cancelInstall() {
        if (cancelling || !setupInProgress) return;
        cancelling = true;
        try {
            const res = await api<{ ok?: boolean; engineSetup?: EngineSetupState | null }>(
                '/api/local-models/setup-engine/cancel',
                { method: 'POST' },
            );
            if (!alive) return;
            if (res?.engineSetup) {
                setupState = res.engineSetup;
                if (!engineSetupActive(res.engineSetup)) {
                    clearTimeout(pollTimer);
                    installing = undefined;
                    cancelling = false;
                }
            }
        } catch (cause) {
            if (alive) {
                error = errorMessage(cause);
                cancelling = false;
            }
        }
    }

    async function removeRuntime() {
        if (engine !== 'llama.cpp' || !current?.managed || installing || removing || checking) return;
        const selected = engine;
        removing = selected; confirmingRemove = false; error = '';
        try {
            const value = await removeLocalEngineRuntime(selected, { client: api });
            if (alive) {
                if (selected === engine) { ++checkVersion; reads.cancel(); checking = false; }
                if (value.engineStatus) {
                    receive(value.engineStatus, selected, true);
                } else {
                    await check(selected);
                }
            }
        } catch (cause) {
            if (alive && selected === engine) {
                error = errorMessage(cause);
            }
        } finally {
            if (alive) removing = undefined;
        }
    }

    function variantOptionLabel(variant: EngineVariant): string {
        const isRecommended = Boolean(variant.recommended || (current?.recommendedVariant && variant.id === current.recommendedVariant));
        return isRecommended
            ? `${variant.label} (${t($locale, 'local.setup.recommendedTag')})`
            : variant.label;
    }
</script>

{#if engine === 'llama.cpp'}
    <section
        bind:this={panel}
        tabindex="-1"
        class="engine-setup runtime-card"
        aria-label={t($locale, 'local.engine_status')}
        aria-busy={isBusy}
    >
        <div class="runtime-header">
            <div class="status" data-local-runtime-host>
                <strong class="runtime-title">{t($locale, 'local.setup.runtimeTitle', { engine: engineName(engine) })}</strong>
                <span
                    class="status-pill"
                    data-state={setupInProgress || removing === engine ? 'busy' : !current ? 'pending' : current.ready ? 'ready' : 'missing'}
                    role="status"
                >
                    {#if setupInProgress}
                        {setupPhaseLabel}
                    {:else if removing === engine}
                        {t($locale, 'local.setup.removingRuntime', { engine: engineName(engine) })}
                    {:else if !current}
                        {t($locale, displayError ? 'local.setup.checkFailed' : 'local.setup.checking', { engine: engineName(engine) })}
                    {:else if current.ready}
                        {t($locale, 'local.setup.statusReady')}
                    {:else}
                        {t($locale, 'local.setup.statusNotInstalled')}
                    {/if}
                </span>
                {#if activeVariantLabel}
                    <span class="runtime-badge">{activeVariantLabel}</span>
                {/if}
                {#if nativeRuntime}
                    <small class="desktop-native-runtime">{nativeRuntime}</small>
                {/if}
                {#if runningName}
                    <span class="running-badge">{t($locale, 'local.running_model', { name: runningName })}</span>
                {/if}
            </div>
        </div>

        {#if setupInProgress}
            <div class="runtime-progress" role="status" aria-live="polite" data-testid="engine-setup-progress">
                <div class="runtime-progress-meta">
                    <span class="progress-phase">
                        {setupPhaseLabel}{#if setupPercent !== null} · <strong class="tabular">{setupPercent}%</strong>{/if}
                    </span>
                    <div class="runtime-progress-right">
                        <span class="progress-stats tabular">
                            {#if activeSetup && activeSetup.totalBytes && activeSetup.totalBytes > 0}
                                {modelByteSize(activeSetup.downloadedBytes, $locale)} / {modelByteSize(activeSetup.totalBytes, $locale)}
                            {:else if activeSetup && activeSetup.downloadedBytes > 0}
                                {modelByteSize(activeSetup.downloadedBytes, $locale)}
                            {/if}
                            {#if activeSetup && activeSetup.speedBytesPerSec > 0}
                                {' · '}{modelByteSize(activeSetup.speedBytesPerSec, $locale)}/s
                            {/if}
                        </span>
                        <button
                            type="button"
                            class="cancel-setup-btn"
                            disabled={cancelling || activeSetup?.status === 'cancelling'}
                            onclick={() => void cancelInstall()}
                        >
                            {t($locale, 'models.cancel')}
                        </button>
                    </div>
                </div>
                {#if setupPercent !== null}
                    <div class="determinate-track" role="progressbar" aria-valuenow={setupPercent} aria-valuemin="0" aria-valuemax="100" aria-label={setupPhaseLabel}>
                        <span class="determinate-fill" style:width={`${setupPercent}%`}></span>
                    </div>
                {:else}
                    <span class="progress-bar full-width" aria-hidden="true"></span>
                {/if}
            </div>
        {:else if removing === engine}
            <div class="progress-row" role="status" aria-live="polite">
                <span class="progress-bar" aria-hidden="true"></span>
                <span class="progress-text">
                    {t($locale, 'local.setup.removingRuntime', { engine: engineName(engine) })}
                </span>
            </div>
        {/if}

        {#if current && !current.ready && !setupInProgress && removing !== engine && variants.length === 0}
            <p>{t($locale, reasonKey)}</p>
        {/if}
        {#if displayError}
            <div class="setup-error-banner" role="alert">
                <p class="error">{displayError}</p>
                {#if current?.canInstall && !setupInProgress}
                    <button type="button" class="retry-setup-btn" onclick={install}>
                        {t($locale, 'models.retry')}
                    </button>
                {/if}
            </div>
        {/if}
        {#if confirmingRemove}
            <p class="remove-confirm-prompt" role="alert">
                {t($locale, 'local.setup.removeConfirmPrompt', { engine: engineName(engine) })}
            </p>
        {/if}

        <div class="runtime-controls">
            {#if variants.length > 0}
                <label class="variant-field">
                    <span class="sr-only">{t($locale, 'local.setup.variantLabel')}</span>
                    <select
                        bind:value={selectedVariant}
                        disabled={isBusy}
                        aria-label={t($locale, 'local.setup.variantLabel')}
                    >
                        {#each variants as variant (variant.id)}
                            <option value={variant.id}>{variantOptionLabel(variant)}</option>
                        {/each}
                    </select>
                </label>
            {/if}

            <div class="setup-actions">
                {#if current?.canInstall && (!current.ready || isSwitchingVariant)}
                    <button
                        type="button"
                        class="primary-action"
                        disabled={isBusy}
                        onclick={install}
                    >
                        {t($locale, isSwitchingVariant ? 'local.setup.switchVariant' : 'local.setup.downloadInstall')}
                    </button>
                {/if}

                {#if current?.managed}
                    {#if confirmingRemove}
                        <button
                            type="button"
                            class="danger-action"
                            disabled={isBusy}
                            onclick={removeRuntime}
                        >
                            {t($locale, 'local.setup.confirmRemove')}
                        </button>
                        <button
                            type="button"
                            class="text-action"
                            disabled={isBusy}
                            onclick={() => { confirmingRemove = false; }}
                        >
                            {t($locale, 'local.setup.cancelRemove')}
                        </button>
                    {:else}
                        <button
                            type="button"
                            class="text-action danger-text"
                            disabled={isBusy}
                            onclick={() => { confirmingRemove = true; }}
                        >
                            {t($locale, 'local.setup.remove')}
                        </button>
                    {/if}
                {/if}

                {#if current && !current.ready && guide && variants.length === 0}
                    <a href={guide} target="_blank" rel="noopener noreferrer">
                        {t($locale, current.reason === 'homebrew_missing' ? 'local.setup.getBrew' : 'local.setup.guide')}
                    </a>
                {/if}

                {#if current && !current.ready && alternative}
                    <button
                        class="text-action"
                        type="button"
                        disabled={isBusy}
                        onclick={() => { if (alternative) engine = alternative; }}
                    >
                        {t($locale, 'local.setup.switch', { engine: engineName(alternative) })}
                    </button>
                {/if}

                <button
                    type="button"
                    class="text-action"
                    disabled={isBusy}
                    onclick={() => check(engine)}
                >
                    {t($locale, 'local.setup.recheck')}
                </button>
            </div>
        </div>
    </section>
{:else}
    <section bind:this={panel} tabindex="-1" class="engine-setup" aria-label={t($locale, 'local.engine_status')} aria-busy={checking || installing === engine}>
        <div class="status" data-local-runtime-host>
            <strong role="status">{runningName ? t($locale, 'local.running_model', {name:runningName})
                : t($locale, installing === engine ? 'local.setup.installing' : !current ? (error ? 'local.setup.checkFailed' : 'local.setup.checking')
                : current.ready ? 'local.engineReady' : 'local.engineMissing', {engine:engineName(engine)})}</strong>
        </div>
        {#if current && !current.ready && installing !== engine}<p>{t($locale, reasonKey)}</p>{/if}
        {#if error}<p class="error" role="alert">{error}</p>{/if}
        <div class="setup-actions">
            {#if current && !current.ready}
                {#if current.canInstall}<button type="button" disabled={!!installing || checking} onclick={install}>{t($locale, 'local.setup.install', {engine:engineName(engine)})}</button>{/if}
                {#if guide}<a href={guide} target="_blank" rel="noopener noreferrer">{t($locale, current.reason === 'homebrew_missing' ? 'local.setup.getBrew' : 'local.setup.guide')}</a>{/if}
                {#if alternative}<button class="text-action" type="button" onclick={() => { if (alternative) engine = alternative; }}>{t($locale, 'local.setup.switch', {engine:engineName(alternative)})}</button>{/if}
                {#if engine === 'vllm' && (current.reason === 'unsupported' || current.reason === 'manual')}<button class="text-action" type="button" onclick={openConnections}>{t($locale, 'local.setup.connect')}</button>{/if}
            {/if}
            <button type="button" class="text-action" disabled={checking || installing === engine} onclick={() => check(engine)}>{t($locale, 'local.setup.recheck')}</button>
        </div>
    </section>
{/if}

<style>
    .engine-setup { display: flex; align-items: center; flex-wrap: wrap; gap: 4px 14px; border-block-end: 1px solid var(--border); padding: 12px 0; }
    .runtime-card { display: grid; gap: 10px; padding: 14px 16px; border: 1px solid var(--glass-rim, var(--border)); border-radius: var(--radius-card, 12px); background: var(--surface, transparent); margin-block-end: 4px; }
    .runtime-header { display: flex; align-items: center; justify-content: space-between; gap: 8px 12px; flex-wrap: wrap; }
    .status { display: inline-flex; flex-wrap: wrap; gap: 6px 8px; align-items: center; font-size: .875rem; }
    .runtime-title { font-size: .875rem; font-weight: 600; color: var(--content, inherit); }
    .status-pill { display: inline-flex; align-items: center; padding: 2px 9px; border-radius: 999px; font-size: .75rem; font-weight: 600; border: 1px solid var(--border); background: var(--panel, transparent); color: var(--muted); }
    .status-pill[data-state='ready'] { background: var(--accent-subtle, var(--panel)); border-color: var(--glass-rim, var(--border)); color: var(--content, inherit); }
    .status-pill[data-state='busy'] { background: var(--accent-subtle, var(--panel)); color: var(--content, inherit); }
    .runtime-badge, .running-badge { display: inline-flex; align-items: center; padding: 2px 8px; border-radius: 999px; font-size: .75rem; background: var(--panel, transparent); border: 1px solid var(--border); color: var(--muted); }
    .status small, p { color: var(--muted); font-size: .8125rem; }
    p { margin: 0; overflow-wrap: anywhere; }
    p.error { color: var(--danger); }
    .runtime-controls { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; }
    .variant-field { display: inline-flex; align-items: center; flex: 1 1 220px; max-width: 360px; }
    .variant-field select { width: 100%; min-height: 34px; font-size: .8125rem; }
    .setup-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; }
    .setup-actions button, .setup-actions a { display: inline-flex; align-items: center; min-height: 34px; font-size: .8125rem; }
    .primary-action { font-weight: 550; }
    .danger-action { border-color: var(--danger); color: var(--danger-button-text, var(--danger)); }
    .danger-action:hover:not(:disabled) { background: var(--danger-hover-bg); }
    .danger-text { color: var(--danger-button-text, var(--danger)); }
    .text-action { border: 0; background: transparent; padding: 4px 6px; }
    .text-action:hover:enabled { background: var(--hover); }
    .setup-actions a:hover, .setup-actions a:focus-visible { text-decoration: underline; }
    .tabular { font-variant-numeric: tabular-nums; }
    .runtime-progress { display: grid; gap: 8px; padding: 10px 12px; border-radius: 10px; background: var(--panel, transparent); border: 1px solid var(--border); }
    .runtime-progress-meta { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; font-size: .8125rem; }
    .progress-phase { color: var(--content, inherit); font-weight: 500; }
    .runtime-progress-right { display: inline-flex; align-items: center; gap: 10px; flex-wrap: wrap; }
    .progress-stats { color: var(--muted); font-size: .75rem; }
    .cancel-setup-btn { min-height: 28px; padding: 2px 10px; font-size: .75rem; }
    .determinate-track { position: relative; width: 100%; height: 6px; border-radius: 999px; background: var(--border); overflow: hidden; }
    .determinate-fill { display: block; height: 100%; border-radius: 999px; background: var(--accent, currentColor); transition: width 200ms ease; }
    .progress-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
    .progress-bar { position: relative; width: 120px; height: 5px; border-radius: 999px; background: var(--border); overflow: hidden; flex: none; }
    .progress-bar.full-width { width: 100%; height: 6px; }
    .progress-bar::after { content: ''; position: absolute; inset: 0; width: 45%; border-radius: 999px; background: var(--accent, currentColor); animation: runtime-indeterminate 1.2s ease-in-out infinite; }
    .progress-text { font-size: .8125rem; color: var(--muted); }
    .setup-error-banner { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; padding: 8px 12px; border-radius: 8px; border: 1px solid color-mix(in srgb, var(--danger) 40%, var(--border)); background: color-mix(in srgb, var(--danger) 8%, transparent); }
    .retry-setup-btn { min-height: 30px; padding: 3px 12px; font-size: .75rem; flex: none; }
    .remove-confirm-prompt { color: var(--danger); font-weight: 500; }
    .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
    @keyframes runtime-indeterminate {
        0% { transform: translateX(-100%); }
        100% { transform: translateX(260%); }
    }
    @media (pointer: coarse) { .setup-actions button, .setup-actions a, .variant-field select { min-height: 44px; } }
</style>
