<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { api, ApiError, errorMessage } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { locale, t } from '../lib/i18n';
    import { pushToast } from '../lib/toast';

    let commandCompositionEndMs = 0;
    let feedbackCompositionEndMs = 0;

    interface VerifyNode {
        node_id: string;
        os: string;
        capabilities: string[];
        task_scope?: 'all' | 'commands' | 'models';
        max_slots: number;
        busy_slots: number;
        online: boolean;
        invoked?: boolean;
        active_job_count?: number;
        last_heartbeat_ms: number;
    }

    interface VerifyHost {
        os: string;
        invoked: boolean;
        active_runs: number;
        active_jobs: number;
        online_nodes: number;
        busy_nodes: number;
        total_nodes: number;
    }

    interface VerifyArtifact {
        name: string;
        rel_path: string;
        sha256: string;
        bytes: number;
        content_type: string;
    }

    interface VerifyJob {
        job_id: string;
        run_id: string;
        epoch: number;
        subtask_id: string;
        mode: 'deterministic_job' | 'agent_loop';
        access: 'read_only' | 'read_write';
        target_os: string;
        target_cap: string;
        status: string;
        slot_id?: number | null;
        exit_code?: number | null;
        summary: string;
        artifacts: VerifyArtifact[];
        updated_at_ms: number;
    }

    interface VerifyApproval {
        approval_key: string;
        epoch: number;
        expected_oid: string;
        action: string;
        feedback: string;
        verified_ref?: string | null;
        decided_at_ms: number;
    }

    interface VerifyRun {
        run_id: string;
        conversation_id: string;
        epoch: number;
        snapshot_oid: string;
        phase: string;
        repo_root: string;
        updated_at_ms: number;
    }

    interface VerifyRunEntry {
        run: VerifyRun;
        jobs: VerifyJob[];
        approvals: VerifyApproval[];
    }

    let {
        conversationId = '',
        repoRoot = '',
    }: {
        conversationId?: string;
        repoRoot?: string;
    } = $props();

    let loading = $state(false);
    let errorBanner = $state('');
    let hostInfo = $state<VerifyHost | null>(null);
    let nodes = $state<VerifyNode[]>([]);
    let runs = $state<VerifyRunEntry[]>([]);
    let selectedRunId = $state('');

    // Pairing drawer state
    let showPair = $state(false);
    let pairNodeId = $state('mac-verify-1');
    let pairOs = $state<'windows' | 'linux' | 'macos'>('macos');
    let pairCap = $state('headless');
    let modelSource = $state<'host' | 'worker' | 'delegated'>('host');
    let minting = $state(false);
    type Pairing = {token_id: string; node_id: string; os: string; source: 'host' | 'worker' | 'delegated'; bound: boolean};
    let pairings = $state<Pairing[]>([]);
    let confirming = $state('');
    let pairCode = $state('');
    let paired = $state<{id: string; host: string; scope: string} | null>(null);
    const scope = $derived(JSON.stringify([pairNodeId.trim(), pairOs, pairCap, modelSource]));
    let copiedCmd = $state(false);

    // Launch run state
    let selectedTargets = $state<string[]>([]);
    let verifyCommand = $state('cargo check');
    let startingRun = $state(false);

    // Approval & log viewer state
    let feedbackText = $state('');
    let actionBusy = $state(false);
    let expandedLogs = $state<Record<string, string>>({});
    let loadingLogId = $state('');
    let lightboxUrl = $state<string | null>(null);
    let lightboxTitle = $state('');

    let pollTimer: ReturnType<typeof setInterval> | undefined;

    const selectedEntry = $derived.by(() => {
        if (!runs.length) return null;
        return runs.find(r => r.run.run_id === selectedRunId) ?? runs[0];
    });

    const onlineTargets = $derived.by(() => {
        const list: { key: string; os: string; cap: string; nodeId: string }[] = [];
        const seen = new Set<string>();
        for (const n of nodes) {
            if (!n.online || n.task_scope === 'models' || (!n.task_scope && n.os === 'windows')) continue;
            for (const cap of n.capabilities) {
                const key = `${n.os}:${cap}`;
                if (!seen.has(key)) {
                    seen.add(key);
                    list.push({ key, os: n.os, cap, nodeId: n.node_id });
                }
            }
        }
        return list;
    });

    const pairCommand = $derived.by(() => {
        if (!pairCode || !paired || paired.scope !== scope) return '';
        return `nola worker --pair ${paired.host} --model-source ${modelSource}`;
    });

    function phaseLabel(phase: string): string {
        const key = `verifyRuntime.phase.${phase}`;
        const translated = t($locale, key);
        return translated === key ? phase : translated;
    }

    function phaseTone(phase: string): string {
        switch (phase) {
            case 'APPROVED': return 'tone-success';
            case 'AWAITING_APPROVAL': return 'tone-warning';
            case 'VERIFYING': return 'tone-accent';
            case 'FAILED': return 'tone-danger';
            default: return 'tone-neutral';
        }
    }

    function jobStatusLabel(status: string): string {
        const key = `chatInspector.orchestrationStatus.${status}`;
        const translated = t($locale, key);
        return translated === key ? status : translated;
    }

    function jobTone(status: string): string {
        switch (status) {
            case 'completed': return 'tone-success';
            case 'running': return 'tone-accent';
            case 'failed': return 'tone-danger';
            default: return 'tone-neutral';
        }
    }

    function osDisplay(os: string): string {
        switch (os.toLowerCase()) {
            case 'macos': return 'macOS';
            case 'windows': return 'Windows';
            case 'linux': return 'Linux';
            default: return os;
        }
    }

    function isImageArtifact(art: VerifyArtifact): boolean {
        const n = art.name.toLowerCase();
        return art.content_type.startsWith('image/') || n.endsWith('.png') || n.endsWith('.jpg') || n.endsWith('.jpeg') || n.endsWith('.webp');
    }

    function isPatchArtifact(art: VerifyArtifact): boolean {
        const n = art.name.toLowerCase();
        return n.endsWith('.patch') || n.endsWith('.diff');
    }

    function blobUrl(runId: string, jobId: string, name: string): string {
        return `/api/verify/runs/${encodeURIComponent(runId)}/blobs/${encodeURIComponent(jobId)}/${encodeURIComponent(name)}`;
    }

    async function refresh(silent = false) {
        if (!silent) loading = true;
        try {
            const [nodesRes, runsRes] = await Promise.all([
                api<{ ok: boolean; host?: VerifyHost; nodes: VerifyNode[] }>('/api/verify/nodes'),
                api<{ ok: boolean; runs: VerifyRunEntry[] }>(
                    conversationId
                        ? `/api/verify/runs?conversation_id=${encodeURIComponent(conversationId)}`
                        : '/api/verify/runs',
                ),
            ]);
            hostInfo = nodesRes.host ?? null;
            nodes = nodesRes.nodes ?? [];
            runs = runsRes.runs ?? [];
            if (!selectedRunId && runs.length) {
                selectedRunId = runs[0].run.run_id;
            }
            selectedTargets = selectedTargets.filter(key => onlineTargets.some(target => target.key === key));
            if (!selectedTargets.length && onlineTargets.length) {
                selectedTargets = onlineTargets.map(x => x.key);
            }
            if (!silent) errorBanner = '';
        } catch (err) {
            if (!silent) errorBanner = verificationError(err);
        } finally {
            if (!silent) loading = false;
        }
    }

    function toggleTarget(key: string) {
        if (selectedTargets.includes(key)) {
            selectedTargets = selectedTargets.filter(k => k !== key);
        } else {
            selectedTargets = [...selectedTargets, key];
        }
    }

    let pairRevision = 0;
    async function loadPairings() {
        const revision = ++pairRevision;
        try {
            const data = await api<{pairings: Pairing[]}>('/api/verify/tokens');
            if (revision === pairRevision) {
                pairings = data.pairings;
                if (paired && pairings.some(p => p.token_id === paired?.id && p.bound)) { paired = null; pairCode = ''; }
            }
        } catch (err) {
            if (revision === pairRevision) errorBanner = verificationError(err);
        }
    }

    function togglePairing() {
        showPair = !showPair;
        confirming = '';
        if (showPair) void loadPairings();
        else { pairCode = ''; paired = null; }
    }

    async function revoke(id: string) {
        if (confirming !== id) {
            confirming = id;
            return;
        }
        minting = true;
        try {
            await api(`/api/verify/tokens/${encodeURIComponent(id)}/revoke`, {method: 'POST', body: '{}'});
            pairRevision++;
            pairings = pairings.filter(p => p.token_id !== id);
            if (paired?.id === id) {
                pairCode = '';
                paired = null;
            }
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            confirming = '';
            minting = false;
        }
    }

    async function mintWorkerToken() {
        if (!pairNodeId.trim() || minting) return;
        minting = true;
        errorBanner = '';
        try {
            const requestedScope = scope;
            const res = await api<{ ok: boolean; code: string; record: {token_id: string}; tls: {host?: string; port: number} }>('/api/verify/tokens', {
                method: 'POST',
                body: JSON.stringify({
                    pairing_method: 'code_v1',
                    runner_protocol: modelSource === 'delegated' ? 3 : 2,
                    model_source: modelSource,
                    node_id: pairNodeId.trim(),
                    os: pairOs,
                    allowed_caps: [pairCap.trim() || 'default'],
                }),
            });
            const hostname = res.tls.host || window.location.hostname;
            const ip = hostname === 'localhost' ? '127.0.0.1' : hostname;
            const host = `${ip.includes(':') && !ip.startsWith('[') ? '['+ip+']' : ip}:${res.tls.port}`;
            if (!/^[0-9]{8}$/.test(res.code)) throw new Error('pairing_unavailable');
            paired = {id: res.record.token_id, host, scope: requestedScope};
            pairCode = res.code;
            confirming = '';
            copiedCmd = false;
            await loadPairings();
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            minting = false;
        }
    }

    $effect(() => {
        const id = paired?.id;
        if (!id) return;
        const timer = setTimeout(() => {
            if (paired?.id === id) { pairCode = ''; paired = null; void loadPairings(); }
        }, 300000);
        const poll = setInterval(() => { if (!document.hidden) void loadPairings(); }, 5000);
        return () => { clearTimeout(timer); clearInterval(poll); };
    });

    async function copyPairCommand() {
        if (!pairCommand) return;
        const ok = await copyTextToClipboard(pairCommand);
        if (ok) {
            copiedCmd = true;
            setTimeout(() => { copiedCmd = false; }, 1800);
        }
    }

    function verificationError(err: unknown): string {
        if (err instanceof ApiError) {
            if (err.code === 'dirty_workspace') return t($locale, 'verifyRuntime.dirty');
            if (err.status === 409) return t($locale, 'verifyRuntime.stale');
        }
        return errorMessage(err);
    }

    async function startVerifyRun(retryId?: string) {
        if (startingRun || !selectedTargets.length || !verifyCommand.trim()) return;
        startingRun = true;
        errorBanner = '';
        try {
            const specs = selectedTargets.map((key, idx) => {
                const [target_os, target_cap] = key.split(':');
                return {
                    subtask_id: `${target_os}-${target_cap}-${idx + 1}`,
                    mode: 'deterministic_job',
                    access: 'read_only',
                    target_os,
                    target_cap: target_cap || 'default',
                    command: verifyCommand.trim(),
                };
            });
            const payload: Record<string, unknown> = {
                conversation_id: conversationId || 'default',
                specs,
            };
            if (repoRoot) payload.repo_root = repoRoot;
            const path = retryId ? `/api/verify/runs/${encodeURIComponent(retryId)}/dispatch` : '/api/verify/runs';
            const res = await api<{ ok: boolean; run: VerifyRun }>(path, {
                method: 'POST',
                body: JSON.stringify(payload),
            });
            selectedRunId = res.run.run_id;
            await refresh(true);
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            startingRun = false;
        }
    }

    async function submitDecision(action: 'APPROVE' | 'REQUEST_CHANGES') {
        const entry = selectedEntry;
        if (!entry || actionBusy) return;
        actionBusy = true;
        errorBanner = '';
        try {
            await api(`/api/verify/runs/${encodeURIComponent(entry.run.run_id)}/approve`, {
                method: 'POST',
                body: JSON.stringify({
                    epoch: entry.run.epoch,
                    oid: entry.run.snapshot_oid,
                    action,
                    feedback: action === 'REQUEST_CHANGES' ? feedbackText.trim() : '',
                    actor: 'web-client',
                }),
            });
            if (action === 'REQUEST_CHANGES') feedbackText = '';
            await refresh(true);
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            actionBusy = false;
        }
    }

    async function cancelActiveRun() {
        const entry = selectedEntry;
        if (!entry || actionBusy) return;
        actionBusy = true;
        errorBanner = '';
        try {
            await api(`/api/verify/runs/${encodeURIComponent(entry.run.run_id)}/cancel`, {
                method: 'POST',
                body: JSON.stringify({}),
            });
            await refresh(true);
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            actionBusy = false;
        }
    }

    async function toggleArtifactLog(runId: string, jobId: string, name: string) {
        const key = `${jobId}:${name}`;
        if (expandedLogs[key] !== undefined) {
            const next = { ...expandedLogs };
            delete next[key];
            expandedLogs = next;
            return;
        }
        loadingLogId = key;
        try {
            const res = await fetch(blobUrl(runId, jobId, name), { credentials: 'same-origin' });
            const text = await res.text();
            expandedLogs = { ...expandedLogs, [key]: text };
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            loadingLogId = '';
        }
    }

    async function applyPatch(runId: string, jobId: string, blobName: string) {
        if (actionBusy) return;
        actionBusy = true;
        errorBanner = '';
        try {
            const res = await api<{ ok: boolean; touched_paths: string[] }>(
                `/api/verify/runs/${encodeURIComponent(runId)}/jobs/${encodeURIComponent(jobId)}/apply-patch`,
                { method: 'POST', body: JSON.stringify({ blob_name: blobName }) },
            );
            pushToast(t($locale, 'verifyRuntime.patchApplied', { count: res.touched_paths.length }), 'info');
            await refresh(true);
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            actionBusy = false;
        }
    }

    onMount(() => {
        void refresh();
        pollTimer = setInterval(() => {
            if (runs.some(r => r.run.phase === 'VERIFYING') || nodes.length === 0) {
                void refresh(true);
            }
        }, 3000);
    });

    onDestroy(() => {
        clearInterval(pollTimer);
    });
</script>

<section class="verify-workbench" aria-label={t($locale, 'verifyRuntime.title')}>
    <!-- Header -->
    <header class="verify-header">
        <div class="verify-title-group">
            <div class="verify-title-row">
                <span class="verify-icon" aria-hidden="true">
                    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                        <rect x="2" y="3" width="20" height="14" rx="2"/>
                        <path d="M8 21h8M12 17v4M7 10l3 3 7-7"/>
                    </svg>
                </span>
                <h3>{t($locale, 'verifyRuntime.title')}</h3>
                {#if hostInfo}
                    <span class="host-state-pill" class:invoked={hostInfo.invoked}>
                        {#if hostInfo.invoked}
                            <svg width="11" height="11" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
                                <path d="M9.5 1.2 3.2 9h4.3l-1 5.8L12.8 7H8.5l1-5.8Z"/>
                            </svg>
                            {t($locale, 'verifyRuntime.currentHost')} · {t($locale, 'verifyRuntime.hostInvoked')}
                        {:else}
                            <span class="dot dot-online"></span>
                            {t($locale, 'verifyRuntime.currentHost')} · {t($locale, 'verifyRuntime.hostIdle')}
                        {/if}
                    </span>
                {/if}
            </div>
            <p class="verify-subtitle">{t($locale, 'verifyRuntime.subtitle')}</p>
        </div>
        <div class="verify-header-actions">
            <button type="button" class="v-btn v-btn-ghost" onclick={togglePairing}>
                {showPair ? t($locale, 'verifyRuntime.closePair') : t($locale, 'verifyRuntime.pairWorker')}
            </button>
            <button type="button" class="v-btn v-btn-ghost" disabled={loading} onclick={() => void refresh()}>
                {t($locale, 'verifyRuntime.refresh')}
            </button>
        </div>
    </header>

    {#if errorBanner}
        <div class="verify-alert" role="alert">{errorBanner}</div>
    {/if}

    <!-- Pair Worker Drawer -->
    {#if showPair}
        <div class="pair-card">
            <div class="pair-form">
                <label class="pair-field">
                    <span>{t($locale, 'verifyRuntime.nodeIdLabel')}</span>
                    <input type="text" bind:value={pairNodeId} placeholder="mac-verify-1" />
                </label>
                <label class="pair-field">
                    <span>{t($locale, 'verifyRuntime.osLabel')}</span>
                    <select bind:value={pairOs}>
                        <option value="windows">Windows</option>
                        <option value="linux">Linux</option>
                        <option value="macos">macOS</option>
                    </select>
                </label>
                <label class="pair-field">
                    <span>{t($locale, 'verifyRuntime.capLabel')}</span>
                    <select bind:value={pairCap}>
                        <option value="gui">gui</option>
                        <option value="headless">headless</option>
                        <option value="default">default</option>
                    </select>
                </label>
                <label class="pair-field">
                    <span>{t($locale, 'verifyRuntime.modelSource')}</span>
                    <select class="model-source" bind:value={modelSource}>
                        <option value="host">{t($locale, 'verifyRuntime.hostModel')}</option>
                        <option value="worker">{t($locale, 'verifyRuntime.workerModel')}</option>
                        <option value="delegated">{t($locale, 'verifyRuntime.delegatedModel')}</option>
                    </select>
                </label>
                <button type="button" class="v-btn v-btn-primary" disabled={minting} onclick={() => void mintWorkerToken()}>
                    {t($locale, 'verifyRuntime.mintToken')}
                </button>
            </div>
            {#if modelSource === 'delegated'}
                <p class="pair-note">{t($locale, 'verifyRuntime.delegatedNote')}</p>
            {:else}
                <p class="pair-note">{modelSource === 'worker' ? t($locale, 'verifyRuntime.workerNote') : t($locale, 'verifyRuntime.hostNote')}</p>
            {/if}
            {#if pairOs === 'windows'}<p class="pair-note">{t($locale,'verifyRuntime.sandboxNote')}</p>{/if}
            {#if pairCommand && paired}
                <div class="worker-invite">
                    <span>{t($locale,'verifyRuntime.workerHost')} <b class="pair-address">{paired.host}</b></span>
                    <span>{t($locale,'verifyRuntime.codeLabel')} <strong class="worker-code">{pairCode}</strong></span>
                    <span class="pair-note">{t($locale, 'verifyRuntime.tokenScopeNote')}</span>
                </div>
                <div class="pair-output">
                    <code>{pairCommand}</code>
                    <button type="button" class="v-btn v-btn-ghost" onclick={() => void copyPairCommand()}>
                        {copiedCmd ? t($locale, 'verifyRuntime.copied') : t($locale, 'verifyRuntime.copyCmd')}
                    </button>
                </div>
            {/if}
            {#each pairings as pairing (pairing.token_id)}
                <div class="pair-access">
                    <span>{pairing.node_id} · {pairing.os} · {t($locale, `verifyRuntime.${pairing.source}Model`)} · {pairing.token_id.slice(-8)}</span>
                    {#if !pairing.bound}<span class="pair-note">{t($locale, 'verifyRuntime.awaitingPair')}</span>{/if}
                    {#if confirming === pairing.token_id}
                        <button type="button" class="v-btn v-btn-ghost" onclick={() => confirming = ''}>{t($locale, 'verifyRuntime.keepPair')}</button>
                    {/if}
                    <button type="button" class="v-btn v-btn-danger-ghost revoke-pair" disabled={minting} onclick={() => void revoke(pairing.token_id)}>
                        {t($locale, confirming === pairing.token_id ? 'verifyRuntime.confirmRevoke' : 'verifyRuntime.revokePair')}
                    </button>
                </div>
                {#if confirming === pairing.token_id && pairing.source === 'delegated'}
                    <p class="pair-note">{t($locale, 'verifyRuntime.revokeNotice')}</p>
                {/if}
            {/each}
        </div>
    {/if}

    <!-- Online Nodes & Quick Launch Strip -->
    <div class="nodes-launch-bar">
        <div class="nodes-strip">
            <span class="strip-label">{t($locale, 'verifyRuntime.onlineNodes')}</span>
            {#if nodes.length === 0}
                <span class="empty-inline">{t($locale, 'verifyRuntime.noNodes')}</span>
            {:else}
                <div class="node-pills">
                    {#each nodes as node (node.node_id)}
                        {#each node.capabilities as cap (`${node.node_id}:${cap}`)}
                            {@const targetKey = `${node.os}:${cap}`}
                             {@const modelsOnly = node.task_scope === 'models' || (!node.task_scope && node.os === 'windows')}
                            {@const selected = !modelsOnly && selectedTargets.includes(targetKey)}
                            <button
                                type="button"
                                class="node-chip"
                                class:selected={selected && node.online}
                                class:invoked={node.invoked}
                                class:offline={!node.online}
                                disabled={!node.online || modelsOnly}
                                onclick={() => toggleTarget(targetKey)}
                            >
                                {#if node.invoked}
                                    <span class="node-invoke-icon" title={t($locale, 'verifyRuntime.nodeInvoked')}>
                                        <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
                                            <path d="M9.5 1.2 3.2 9h4.3l-1 5.8L12.8 7H8.5l1-5.8Z"/>
                                        </svg>
                                    </span>
                                {:else}
                                    <span class="dot" class:dot-online={node.online}></span>
                                {/if}
                                <span class="node-os-icon os-{node.os.toLowerCase()}" aria-hidden="true">
                                    {#if node.os.toLowerCase() === 'windows'}
                                        <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor"><rect x="1.5" y="1.5" width="5.7" height="5.7" rx="1"/><rect x="8.8" y="1.5" width="5.7" height="5.7" rx="1"/><rect x="1.5" y="8.8" width="5.7" height="5.7" rx="1"/><rect x="8.8" y="8.8" width="5.7" height="5.7" rx="1"/></svg>
                                    {:else if node.os.toLowerCase() === 'linux'}
                                        <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="1.75" y="2.5" width="12.5" height="11" rx="2"/><path d="M4.75 6.25 7.25 8.25 4.75 10.25M8.5 10.25h2.75"/></svg>
                                    {:else}
                                        <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="2.25" y="2.75" width="11.5" height="8.25" rx="1.5"/><path d="M1.25 13h13.5"/></svg>
                                    {/if}
                                </span>
                                <span class="node-os">{osDisplay(node.os)}</span>
                                <span class="node-cap">{cap}{modelsOnly ? ' · ' + t($locale, 'verifyRuntime.modelsOnly') : ''}</span>
                                <span class="node-slots">{t($locale, 'verifyRuntime.slots', { busy: node.busy_slots, max: node.max_slots })}</span>
                            </button>
                        {/each}
                    {/each}
                </div>
            {/if}
        </div>

        <div class="launch-row">
            <input
                type="text"
                class="command-input"
                bind:value={verifyCommand}
                placeholder={t($locale, 'verifyRuntime.commandPlaceholder')}
                oncompositionend={() => { commandCompositionEndMs = Date.now(); }}
                onkeydown={(e) => {
                    if (e.key === 'Enter' && !isImeComposingKeyEvent(e, commandCompositionEndMs)) {
                        e.preventDefault();
                        void startVerifyRun();
                    }
                }}
            />
            <button
                type="button"
                class="v-btn v-btn-primary"
                disabled={startingRun || !verifyCommand.trim() || selectedTargets.length === 0}
                onclick={() => void startVerifyRun()}
            >
                {startingRun ? t($locale, 'verifyRuntime.startingRun') : t($locale, 'verifyRuntime.startRun')}
            </button>
        </div>
    </div>

    <!-- Runs Selector + Active Run Workbench -->
    {#if runs.length === 0}
        <div class="verify-empty">{t($locale, 'verifyRuntime.noRuns')}</div>
    {:else if selectedEntry}
        {@const activeRun = selectedEntry.run}
        {@const approvedRecord = selectedEntry.approvals.find(a => a.action === 'APPROVE' && a.verified_ref)}
        <div class="runs-tabs" role="tablist">
            {#each runs as entry (entry.run.run_id)}
                <button
                    type="button"
                    role="tab"
                    aria-selected={entry.run.run_id === activeRun.run_id}
                    class="run-tab"
                    class:active={entry.run.run_id === activeRun.run_id}
                    onclick={() => (selectedRunId = entry.run.run_id)}
                >
                    <code class="run-id-short">{entry.run.run_id.slice(0, 11)}</code>
                    <span class="phase-pill {phaseTone(entry.run.phase)}">{phaseLabel(entry.run.phase)}</span>
                </button>
            {/each}
        </div>

        <div class="run-detail-card">
            <div class="run-meta-bar">
                <div class="run-meta-pills">
                    <span class="phase-pill {phaseTone(activeRun.phase)}">{phaseLabel(activeRun.phase)}</span>
                    <span class="meta-chip">{t($locale, 'verifyRuntime.epoch', { epoch: activeRun.epoch })}</span>
                    <code class="meta-chip">{t($locale, 'verifyRuntime.snapshot', { oid: activeRun.snapshot_oid.slice(0, 8) })}</code>
                </div>
                {#if activeRun.phase === 'FAILED' || activeRun.phase === 'CODING'}
                    <button type="button" class="v-btn v-btn-primary verify-retry"
                        disabled={actionBusy || startingRun || !verifyCommand.trim() || !selectedTargets.length}
                        onclick={() => void startVerifyRun(activeRun.run_id)}>
                        {t($locale, 'verifyRuntime.recheck')}
                    </button>
                {:else if activeRun.phase === 'VERIFYING'}
                    <button type="button" class="v-btn v-btn-danger-ghost" disabled={actionBusy} onclick={() => void cancelActiveRun()}>
                        {t($locale, 'verifyRuntime.cancelRun')}
                    </button>
                {/if}
            </div>

            <!-- Per-Node Job Grid -->
            <div class="jobs-grid">
                {#each selectedEntry.jobs.filter(j => j.epoch === activeRun.epoch) as job (job.job_id)}
                    <article class="job-card">
                        <div class="job-head">
                            <div class="job-title">
                                <span class="job-os os-{job.target_os.toLowerCase()}">{osDisplay(job.target_os)}</span>
                                <span class="job-cap">{job.target_cap}</span>
                                <span class="job-mode" class:mode-fixer={job.mode === 'agent_loop'}>
                                    {job.mode === 'agent_loop'
                                        ? t($locale, 'verifyRuntime.modeFixer')
                                        : t($locale, 'verifyRuntime.modeDeterministic')}
                                </span>
                            </div>
                            <div class="job-status-group">
                                {#if job.exit_code !== null && job.exit_code !== undefined}
                                    <span class="meta-chip">{t($locale, 'verifyRuntime.exitCode', { code: job.exit_code })}</span>
                                {/if}
                                <span class="phase-pill {jobTone(job.status)}">{jobStatusLabel(job.status)}</span>
                            </div>
                        </div>

                        {#if job.summary}
                            <p class="job-summary">{job.summary}</p>
                        {/if}

                        <!-- Screenshots -->
                        {#if job.artifacts.some(isImageArtifact)}
                            <div class="job-screenshots">
                                {#each job.artifacts.filter(isImageArtifact) as img (img.name)}
                                    {@const url = blobUrl(activeRun.run_id, job.job_id, img.name)}
                                    <button
                                        type="button"
                                        class="screenshot-thumb"
                                        onclick={() => { lightboxUrl = url; lightboxTitle = `${osDisplay(job.target_os)} · ${img.name}`; }}
                                    >
                                        <img src={url} alt={img.name} loading="lazy" />
                                        <span class="thumb-caption">{img.name}</span>
                                    </button>
                                {/each}
                            </div>
                        {/if}

                        <!-- Logs & Patches -->
                        {#if job.artifacts.some(a => !isImageArtifact(a))}
                            <div class="job-artifact-actions">
                                {#each job.artifacts.filter(a => !isImageArtifact(a)) as art (art.name)}
                                    {@const logKey = `${job.job_id}:${art.name}`}
                                    <button
                                        type="button"
                                        class="v-btn v-btn-ghost v-btn-sm"
                                        disabled={loadingLogId === logKey}
                                        onclick={() => void toggleArtifactLog(activeRun.run_id, job.job_id, art.name)}
                                    >
                                        {expandedLogs[logKey] !== undefined
                                            ? t($locale, 'verifyRuntime.hideLog')
                                            : `${t($locale, 'verifyRuntime.viewLog')} (${art.name})`}
                                    </button>
                                    {#if isPatchArtifact(art) && activeRun.phase === 'FAILED' && job.status === 'completed' && job.access === 'read_write'}
                                        <button
                                            type="button"
                                            class="v-btn v-btn-primary v-btn-sm"
                                            disabled={actionBusy}
                                            onclick={() => void applyPatch(activeRun.run_id, job.job_id, art.name)}
                                        >
                                            {t($locale, 'verifyRuntime.auditApplyPatch')}
                                        </button>
                                    {/if}
                                {/each}
                            </div>
                            {#each job.artifacts.filter(a => !isImageArtifact(a)) as art (art.name)}
                                {@const logKey = `${job.job_id}:${art.name}`}
                                {#if expandedLogs[logKey] !== undefined}
                                    <pre class="job-log-pre">{expandedLogs[logKey]}</pre>
                                {/if}
                            {/each}
                        {/if}
                    </article>
                {/each}
            </div>

            <!-- Epoch-Bound Approval Footer -->
            {#if approvedRecord?.verified_ref}
                <div class="verified-banner">
                    <span class="verified-check" aria-hidden="true">✓</span>
                    <span>{t($locale, 'verifyRuntime.verifiedBranchReady', { ref: approvedRecord.verified_ref })}</span>
                </div>
            {:else if activeRun.phase === 'AWAITING_APPROVAL'}
                <div class="approval-bar">
                    <input
                        type="text"
                        class="feedback-input"
                        bind:value={feedbackText}
                        placeholder={t($locale, 'verifyRuntime.feedbackPlaceholder')}
                        oncompositionend={() => { feedbackCompositionEndMs = Date.now(); }}
                        onkeydown={(e) => {
                            if (e.key === 'Enter' && isImeComposingKeyEvent(e, feedbackCompositionEndMs)) {
                                e.preventDefault();
                            }
                        }}
                    />
                    <div class="approval-buttons">
                        <button
                            type="button"
                            class="v-btn v-btn-ghost"
                            disabled={actionBusy}
                            onclick={() => void submitDecision('REQUEST_CHANGES')}
                        >
                            {t($locale, 'verifyRuntime.requestChangesBtn')}
                        </button>
                        <button
                            type="button"
                            class="v-btn v-btn-approve"
                            disabled={actionBusy}
                            onclick={() => void submitDecision('APPROVE')}
                        >
                            {t($locale, 'verifyRuntime.approveBtn')}
                        </button>
                    </div>
                </div>
            {/if}
        </div>
    {/if}
</section>

{#if lightboxUrl}
    <div
        class="verify-lightbox"
        role="dialog"
        aria-modal="true"
        aria-label={lightboxTitle}
        tabindex="-1"
        onclick={() => (lightboxUrl = null)}
        onkeydown={(e) => { if (e.key === 'Escape') lightboxUrl = null; }}
    >
        <div
            class="lightbox-inner"
            role="presentation"
            onclick={(e) => e.stopPropagation()}
            onkeydown={(e) => e.stopPropagation()}
        >
            <div class="lightbox-bar">
                <span>{lightboxTitle}</span>
                <button type="button" class="v-btn v-btn-ghost v-btn-sm" onclick={() => (lightboxUrl = null)}>✕</button>
            </div>
            <img src={lightboxUrl} alt={lightboxTitle} />
        </div>
    </div>
{/if}

<style>
    .verify-workbench {
        display: flex;
        flex-direction: column;
        gap: 14px;
        color: var(--content);
        min-width: 0;
        max-width: 100%;
        box-sizing: border-box;
    }
    .verify-workbench > * {
        min-width: 0;
        max-width: 100%;
        box-sizing: border-box;
    }

    .verify-header {
        display: flex;
        align-items: flex-start;
        justify-content: space-between;
        gap: 12px;
        flex-wrap: wrap;
    }

    .verify-title-group { display: flex; flex-direction: column; gap: 3px; }
    .verify-title-row { display: flex; align-items: center; gap: 8px; }
    .verify-title-row h3 {
        margin: 0;
        font-size: 15px;
        font-weight: 600;
        letter-spacing: -0.01em;
        color: var(--content);
    }
    .verify-icon {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 26px;
        height: 26px;
        border-radius: 8px;
        background: rgba(37, 99, 235, 0.12);
        color: #2563eb;
    }
    .verify-subtitle { margin: 0; font-size: 12.5px; color: var(--muted); }
    .verify-header-actions { display: flex; align-items: center; gap: 8px; }

    .verify-alert {
        padding: 10px 12px;
        border-radius: var(--radius-control, 10px);
        font-size: 12.5px;
        background: var(--danger-bg, rgba(239, 68, 68, 0.1));
        border: 1px solid var(--danger-border, rgba(239, 68, 68, 0.28));
        color: var(--danger, #b91c1c);
    }

    .pair-card,
    .nodes-launch-bar {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding: 12px 14px;
        border-radius: var(--radius-control, 12px);
        background: var(--glass-track-bg);
        border: 1px solid var(--glass-track-border);
        box-shadow: var(--glass-inset-highlight);
    }
    .pair-form { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 10px; }
    .pair-field { display: flex; flex-direction: column; gap: 4px; font-size: 12px; color: var(--muted); }
    .pair-field input, .pair-field select, .command-input, .feedback-input {
        height: 36px;
        padding: 0 11px;
        border-radius: 9px;
        border: 1px solid var(--hairline);
        background: var(--surface);
        color: var(--content);
        font-size: 13px;
    }
    .pair-field input::placeholder,
    .command-input::placeholder,
    .feedback-input::placeholder {
        color: var(--muted);
    }
    .pair-access { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; font-size: 12px; }
    .pair-access span:first-child { flex: 1; min-width: 120px; overflow-wrap: anywhere; }
    .pair-output {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        padding: 8px 10px;
        border-radius: 9px;
        background: var(--surface);
        border: 1px solid var(--hairline);
    }
    .pair-output code {
        font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace);
        font-size: 12px;
        color: var(--content);
        overflow-x: auto;
        white-space: nowrap;
    }
    .pair-note { margin: 0; font-size: 11.5px; color: var(--muted); }

    .nodes-launch-bar {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding: 12px 14px;
        border-radius: var(--radius-control, 11px);
        background: var(--surface-subtle);
        border: 1px solid var(--hairline);
    }
    .nodes-strip { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; min-width: 0; max-width: 100%; }
    .strip-label { font-size: 12px; font-weight: 600; color: var(--muted); white-space: nowrap; }
    .empty-inline { font-size: 12.5px; color: var(--muted); }
    .node-pills { display: flex; flex-wrap: wrap; gap: 8px; min-width: 0; max-width: 100%; }

    .node-chip {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        padding: 5px 11px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--glass-bg) 76%, transparent);
        backdrop-filter: blur(14px) saturate(160%);
        -webkit-backdrop-filter: blur(14px) saturate(160%);
        box-shadow: var(--glass-inset-highlight);
        color: var(--content);
        font-size: 12px;
        cursor: pointer;
        transition: border-color 0.15s ease, background 0.15s ease, box-shadow 0.15s ease;
    }
    .node-chip.selected {
        border-color: #3b82f6;
        background: var(--accent-subtle, rgba(59, 130, 246, 0.12));
    }
    .node-chip.invoked {
        border-color: rgba(245, 158, 11, 0.55);
        background: rgba(245, 158, 11, 0.1);
    }
    .node-os-icon { display: inline-flex; align-items: center; color: var(--content); opacity: 0.85; }
    .node-invoke-icon { display: inline-flex; align-items: center; color: #d97706; }
    .host-state-pill {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 2px 9px;
        border-radius: 999px;
        font-size: 11px;
        font-weight: 600;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle);
        color: var(--muted);
    }
    .host-state-pill.invoked {
        border-color: rgba(245, 158, 11, 0.45);
        background: rgba(245, 158, 11, 0.14);
        color: #b45309;
    }
    .node-chip.offline { opacity: 0.5; cursor: not-allowed; }
    .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--muted); }
    .dot.dot-online { background: #10b981; box-shadow: 0 0 0 3px rgba(16, 185, 129, 0.22); }
    .node-os { font-weight: 600; color: var(--content); }
    .node-cap {
        padding: 1px 6px;
        border-radius: 999px;
        font-size: 11px;
        background: var(--surface-subtle);
        border: 1px solid var(--hairline);
        color: var(--content);
    }
    .node-slots { font-size: 11px; color: var(--muted); font-variant-numeric: tabular-nums; }

    .launch-row { display: flex; gap: 8px; align-items: center; }
    .command-input { flex: 1; font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); }

    .verify-empty {
        padding: 22px;
        text-align: center;
        font-size: 13px;
        color: var(--muted);
        border-radius: var(--radius-control, 10px);
        border: 1px dashed var(--dashed-border, var(--hairline));
    }

    .runs-tabs { display: flex; gap: 6px; overflow-x: auto; padding-bottom: 2px; }
    .run-tab {
        display: inline-flex;
        align-items: center;
        gap: 7px;
        padding: 6px 11px;
        border-radius: 9px;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle);
        color: var(--content);
        cursor: pointer;
        font-size: 12px;
        white-space: nowrap;
    }
    .run-tab.active {
        border-color: #3b82f6;
        background: var(--accent-subtle, rgba(59, 130, 246, 0.12));
    }
    .run-id-short { font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); font-size: 11.5px; color: var(--content); }

    .run-detail-card {
        display: flex;
        flex-direction: column;
        gap: 12px;
        padding: 14px;
        border-radius: var(--radius-panel, 14px);
        border: 1px solid var(--glass-track-border);
        background: var(--glass-track-bg);
        box-shadow: var(--glass-inset-highlight);
    }
    .run-meta-bar { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; }
    .run-meta-pills { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }

    .phase-pill {
        display: inline-flex;
        align-items: center;
        padding: 2px 9px;
        border-radius: 999px;
        font-size: 11.5px;
        font-weight: 600;
    }
    .tone-success { background: rgba(16, 185, 129, 0.15); color: #047857; }
    .tone-warning { background: rgba(245, 158, 11, 0.16); color: #b45309; }
    .tone-accent { background: rgba(37, 99, 235, 0.14); color: #1d4ed8; }
    .tone-danger { background: rgba(239, 68, 68, 0.14); color: #b91c1c; }
    .tone-neutral { background: rgba(100, 116, 139, 0.14); color: #475569; }

    .meta-chip {
        padding: 2px 8px;
        border-radius: 6px;
        font-size: 11.5px;
        background: var(--surface);
        border: 1px solid var(--hairline);
        color: var(--muted);
    }

    .jobs-grid {
        display: grid;
        grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
        gap: 12px;
        min-width: 0;
    }
    .job-card {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding: 13px 14px;
        border-radius: var(--radius-control, 12px);
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--glass-bg) 78%, transparent);
        backdrop-filter: blur(16px) saturate(165%);
        -webkit-backdrop-filter: blur(16px) saturate(165%);
        box-shadow: var(--glass-inset-highlight), var(--surface-shadow);
        min-width: 0;
    }
    .job-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
    .job-title { display: flex; align-items: center; gap: 6px; }
    .job-os { font-size: 13.5px; font-weight: 600; color: var(--content); }
    .job-cap, .job-mode {
        font-size: 11px;
        padding: 2px 7px;
        border-radius: 6px;
        background: var(--surface-subtle);
        border: 1px solid var(--hairline);
        color: var(--muted);
    }
    .job-status-group { display: flex; align-items: center; gap: 6px; }
    .job-summary {
        margin: 0;
        font-size: 12.5px;
        line-height: 1.45;
        color: var(--content);
        opacity: 0.88;
        white-space: pre-wrap;
        word-break: break-word;
        max-height: 76px;
        overflow: hidden;
    }

    .job-screenshots { display: flex; gap: 8px; flex-wrap: wrap; }
    .screenshot-thumb {
        display: flex;
        flex-direction: column;
        gap: 5px;
        padding: 5px;
        border-radius: 9px;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle);
        cursor: zoom-in;
        max-width: 184px;
    }
    .screenshot-thumb img {
        width: 100%;
        height: 92px;
        object-fit: cover;
        border-radius: 5px;
    }
    .thumb-caption { font-size: 11px; color: var(--muted); text-align: left; }

    .job-artifact-actions { display: flex; flex-wrap: wrap; gap: 6px; }
    .job-log-pre {
        margin: 0;
        padding: 10px 12px;
        border-radius: 8px;
        background: #0d1117;
        border: 1px solid rgba(148, 163, 184, 0.16);
        color: #e6edf3;
        font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace);
        font-size: 11.5px;
        line-height: 1.5;
        max-height: 220px;
        overflow: auto;
        white-space: pre-wrap;
        word-break: break-word;
    }

    .verified-banner {
        display: flex;
        align-items: center;
        gap: 8px;
        padding: 10px 12px;
        border-radius: 10px;
        font-size: 13px;
        font-weight: 500;
        background: rgba(16, 185, 129, 0.12);
        border: 1px solid rgba(16, 185, 129, 0.3);
        color: #047857;
    }
    .verified-check { font-weight: 700; }

    .approval-bar {
        display: flex;
        align-items: center;
        gap: 10px;
        flex-wrap: wrap;
        padding-top: 12px;
        border-top: 1px solid var(--hairline);
    }
    .feedback-input { flex: 1; min-width: 220px; }
    .approval-buttons { display: flex; align-items: center; gap: 8px; }

    .v-btn {
        height: 36px;
        padding: 0 14px;
        border-radius: 9px;
        font-size: 12.5px;
        font-weight: 500;
        cursor: pointer;
        border: 1px solid transparent;
        -webkit-tap-highlight-color: transparent;
        transition: transform 0.12s ease, opacity 0.15s ease, background 0.15s ease, border-color 0.15s ease;
    }
    .v-btn:active:not(:disabled) { transform: scale(0.975); }
    .v-btn:disabled { opacity: 0.45; cursor: not-allowed; }
    .v-btn-sm { height: 29px; padding: 0 10px; font-size: 11.5px; }
    .v-btn-primary {
        background: linear-gradient(180deg, #3b82f6 0%, #2563eb 100%);
        color: #ffffff;
        box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.28), 0 4px 12px -4px rgba(37, 99, 235, 0.45);
    }
    .v-btn-approve {
        background: linear-gradient(180deg, #10b981 0%, #059669 100%);
        color: #ffffff;
        box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.28), 0 4px 12px -4px rgba(5, 150, 105, 0.45);
    }
    .v-btn-ghost {
        background: color-mix(in srgb, var(--glass-bg) 76%, transparent);
        backdrop-filter: blur(12px) saturate(150%);
        -webkit-backdrop-filter: blur(12px) saturate(150%);
        border-color: var(--glass-rim);
        box-shadow: var(--glass-inset-highlight);
        color: var(--content);
    }
    .v-btn-ghost:hover:not(:disabled) {
        background: var(--surface-subtle);
        border-color: var(--outline, var(--hairline));
    }
    .v-btn-danger-ghost {
        background: transparent;
        border-color: rgba(239, 68, 68, 0.35);
        color: #dc2626;
    }

    @media (max-width: 760px) {
        .verify-workbench { gap: 12px; }
        .verify-header { flex-direction: column; align-items: stretch; gap: 10px; }
        .verify-title-row { flex-wrap: wrap; }
        .verify-title-row h3 { font-size: 16px; }
        .verify-subtitle { font-size: 12.5px; line-height: 1.45; }
        .verify-header-actions { width: 100%; display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
        .verify-header-actions .v-btn { height: 40px; border-radius: 11px; font-size: 13px; }

        .pair-form { flex-direction: column; align-items: stretch; }
        .pair-field input, .pair-field select, .command-input, .feedback-input {
            height: 44px;
            border-radius: 11px;
            font-size: 14px;
        }
        .pair-output { flex-direction: column; align-items: stretch; }
        .pair-output .v-btn { height: 40px; }

        .nodes-strip { flex-direction: column; align-items: stretch; gap: 8px; }
        .node-pills {
            flex-wrap: nowrap;
            overflow-x: auto;
            -webkit-overflow-scrolling: touch;
            scrollbar-width: none;
            padding-bottom: 2px;
        }
        .node-pills::-webkit-scrollbar,
        .runs-tabs::-webkit-scrollbar { display: none; }
        .node-chip { flex: none; height: 36px; padding: 0 12px; font-size: 12.5px; }

        .launch-row { flex-direction: column; align-items: stretch; gap: 8px; }
        .launch-row .v-btn { height: 44px; border-radius: 11px; font-size: 14px; font-weight: 600; }

        .runs-tabs { scrollbar-width: none; -webkit-overflow-scrolling: touch; }
        .run-tab { height: 36px; padding: 0 12px; border-radius: 10px; }

        .run-detail-card { padding: 12px; border-radius: 14px; }
        .jobs-grid { grid-template-columns: 1fr; gap: 10px; }
        .job-card { padding: 13px; border-radius: 12px; }
        .screenshot-thumb { max-width: 100%; width: 100%; }
        .screenshot-thumb img { height: 152px; }
        .v-btn-sm { height: 36px; padding: 0 12px; font-size: 12.5px; border-radius: 9px; }

        .approval-bar { flex-direction: column; align-items: stretch; gap: 10px; padding-top: 12px; }
        .feedback-input { width: 100%; min-width: 0; }
        .approval-buttons { display: grid; grid-template-columns: 1fr 1.5fr; gap: 8px; width: 100%; }
        .approval-buttons .v-btn { height: 44px; border-radius: 12px; font-size: 13.5px; font-weight: 600; }
    }

    .verify-lightbox {
        position: fixed;
        inset: 0;
        z-index: 1200;
        background: rgba(2, 6, 23, 0.78);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 24px;
    }
    .lightbox-inner {
        max-width: min(92vw, 1100px);
        max-height: 88vh;
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding: 12px;
        border-radius: 12px;
        background: var(--surface);
        border: 1px solid var(--hairline);
        color: var(--content);
    }
    .lightbox-bar { display: flex; align-items: center; justify-content: space-between; font-size: 13px; font-weight: 600; }
    .lightbox-inner img { max-width: 100%; max-height: 76vh; object-fit: contain; border-radius: 8px; }

    :global(:root[data-appearance='dark']) .verify-icon { background: rgba(56, 189, 248, 0.18); color: #38bdf8; }
    :global(:root[data-appearance='dark']) .pair-card,
    :global(:root[data-appearance='dark']) .nodes-launch-bar,
    :global(:root[data-appearance='dark']) .run-detail-card {
        background: rgba(17, 24, 39, 0.68);
        border-color: rgba(129, 140, 248, 0.2);
    }
    :global(:root[data-appearance='dark']) .job-card {
        background: rgba(22, 31, 50, 0.72);
        border-color: rgba(148, 179, 255, 0.18);
    }
    :global(:root[data-appearance='dark']) .node-chip {
        background: rgba(24, 34, 56, 0.72);
        border-color: rgba(148, 179, 255, 0.22);
    }
    :global(:root[data-appearance='dark']) .node-chip.selected {
        background: rgba(37, 99, 235, 0.22);
        border-color: rgba(96, 165, 250, 0.6);
    }
    :global(:root[data-appearance='dark']) .node-chip.invoked {
        background: rgba(245, 158, 11, 0.16);
        border-color: rgba(251, 191, 36, 0.55);
    }
    :global(:root[data-appearance='dark']) .node-os-icon.os-windows,
    :global(:root[data-appearance='dark']) .job-os.os-windows { color: #38bdf8; }
    :global(:root[data-appearance='dark']) .node-os-icon.os-linux,
    :global(:root[data-appearance='dark']) .job-os.os-linux { color: #34d399; }
    :global(:root[data-appearance='dark']) .node-os-icon.os-macos,
    :global(:root[data-appearance='dark']) .job-os.os-macos { color: #a5b4fc; }
    :global(:root[data-appearance='dark']) .node-cap,
    :global(:root[data-appearance='dark']) .job-cap {
        background: rgba(56, 189, 248, 0.14);
        border-color: rgba(56, 189, 248, 0.28);
        color: #7dd3fc;
    }
    :global(:root[data-appearance='dark']) .job-mode {
        background: rgba(99, 102, 241, 0.16);
        border-color: rgba(129, 140, 248, 0.3);
        color: #c7d2fe;
    }
    :global(:root[data-appearance='dark']) .job-mode.mode-fixer {
        background: rgba(168, 85, 247, 0.2);
        border-color: rgba(192, 132, 252, 0.35);
        color: #e9d5ff;
    }
    :global(:root[data-appearance='dark']) .meta-chip {
        background: rgba(99, 102, 241, 0.14);
        border-color: rgba(129, 140, 248, 0.26);
        color: #c7d2fe;
    }
    :global(:root[data-appearance='dark']) .run-tab {
        background: rgba(24, 34, 56, 0.65);
        border-color: rgba(148, 179, 255, 0.2);
    }
    :global(:root[data-appearance='dark']) .run-tab.active {
        background: rgba(37, 99, 235, 0.24);
        border-color: rgba(96, 165, 250, 0.6);
    }
    :global(:root[data-appearance='dark']) .v-btn-ghost {
        background: rgba(99, 102, 241, 0.14);
        border-color: rgba(129, 140, 248, 0.28);
        color: #e0e7ff;
    }
    :global(:root[data-appearance='dark']) .v-btn-ghost:hover:not(:disabled) {
        background: rgba(99, 102, 241, 0.24);
        border-color: rgba(165, 180, 252, 0.45);
    }
    :global(:root[data-appearance='dark']) .pair-field input,
    :global(:root[data-appearance='dark']) .pair-field select,
    :global(:root[data-appearance='dark']) .command-input,
    :global(:root[data-appearance='dark']) .feedback-input {
        background: rgba(15, 23, 42, 0.72);
        border-color: rgba(148, 179, 255, 0.24);
        color: #f1f5f9;
    }
    :global(:root[data-appearance='dark']) .host-state-pill {
        background: rgba(16, 185, 129, 0.14);
        border-color: rgba(52, 211, 153, 0.34);
        color: #6ee7b7;
    }
    :global(:root[data-appearance='dark']) .host-state-pill.invoked { background: rgba(245, 158, 11, 0.22); color: #fcd34d; border-color: rgba(251, 191, 36, 0.5); }
    :global(:root[data-appearance='dark']) .node-invoke-icon { color: #fbbf24; }
    :global(:root[data-appearance='dark']) .tone-success { background: rgba(16, 185, 129, 0.22); color: #6ee7b7; }
    :global(:root[data-appearance='dark']) .tone-warning { background: rgba(245, 158, 11, 0.24); color: #fcd34d; }
    :global(:root[data-appearance='dark']) .tone-accent { background: rgba(59, 130, 246, 0.26); color: #93c5fd; }
    :global(:root[data-appearance='dark']) .tone-danger { background: rgba(239, 68, 68, 0.24); color: #fca5a5; }
    :global(:root[data-appearance='dark']) .tone-neutral { background: rgba(129, 140, 248, 0.2); color: #c7d2fe; }
    :global(:root[data-appearance='dark']) .verified-banner { background: rgba(16, 185, 129, 0.18); color: #6ee7b7; border-color: rgba(52, 211, 153, 0.38); }
    :global(:root[data-appearance='dark']) .v-btn-danger-ghost { background: rgba(239, 68, 68, 0.14); color: #fca5a5; border-color: rgba(248, 113, 113, 0.45); }

    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .verify-icon { background: rgba(56, 189, 248, 0.18); color: #38bdf8; }
        :global(:root:not([data-appearance='light'])) .pair-card,
        :global(:root:not([data-appearance='light'])) .nodes-launch-bar,
        :global(:root:not([data-appearance='light'])) .run-detail-card { background: rgba(17, 24, 39, 0.68); border-color: rgba(129, 140, 248, 0.2); }
        :global(:root:not([data-appearance='light'])) .job-card { background: rgba(22, 31, 50, 0.72); border-color: rgba(148, 179, 255, 0.18); }
        :global(:root:not([data-appearance='light'])) .node-chip { background: rgba(24, 34, 56, 0.72); border-color: rgba(148, 179, 255, 0.22); }
        :global(:root:not([data-appearance='light'])) .node-chip.selected { background: rgba(37, 99, 235, 0.22); border-color: rgba(96, 165, 250, 0.6); }
        :global(:root:not([data-appearance='light'])) .node-chip.invoked { background: rgba(245, 158, 11, 0.16); border-color: rgba(251, 191, 36, 0.55); }
        :global(:root:not([data-appearance='light'])) .node-os-icon.os-windows,
        :global(:root:not([data-appearance='light'])) .job-os.os-windows { color: #38bdf8; }
        :global(:root:not([data-appearance='light'])) .node-os-icon.os-linux,
        :global(:root:not([data-appearance='light'])) .job-os.os-linux { color: #34d399; }
        :global(:root:not([data-appearance='light'])) .node-os-icon.os-macos,
        :global(:root:not([data-appearance='light'])) .job-os.os-macos { color: #a5b4fc; }
        :global(:root:not([data-appearance='light'])) .node-cap,
        :global(:root:not([data-appearance='light'])) .job-cap { background: rgba(56, 189, 248, 0.14); border-color: rgba(56, 189, 248, 0.28); color: #7dd3fc; }
        :global(:root:not([data-appearance='light'])) .job-mode { background: rgba(99, 102, 241, 0.16); border-color: rgba(129, 140, 248, 0.3); color: #c7d2fe; }
        :global(:root:not([data-appearance='light'])) .meta-chip { background: rgba(99, 102, 241, 0.14); border-color: rgba(129, 140, 248, 0.26); color: #c7d2fe; }
        :global(:root:not([data-appearance='light'])) .run-tab { background: rgba(24, 34, 56, 0.65); border-color: rgba(148, 179, 255, 0.2); }
        :global(:root:not([data-appearance='light'])) .run-tab.active { background: rgba(37, 99, 235, 0.24); border-color: rgba(96, 165, 250, 0.6); }
        :global(:root:not([data-appearance='light'])) .v-btn-ghost { background: rgba(99, 102, 241, 0.14); border-color: rgba(129, 140, 248, 0.28); color: #e0e7ff; }
        :global(:root:not([data-appearance='light'])) .pair-field input,
        :global(:root:not([data-appearance='light'])) .pair-field select,
        :global(:root:not([data-appearance='light'])) .command-input,
        :global(:root:not([data-appearance='light'])) .feedback-input { background: rgba(15, 23, 42, 0.72); border-color: rgba(148, 179, 255, 0.24); color: #f1f5f9; }
        :global(:root:not([data-appearance='light'])) .host-state-pill { background: rgba(16, 185, 129, 0.14); border-color: rgba(52, 211, 153, 0.34); color: #6ee7b7; }
        :global(:root:not([data-appearance='light'])) .host-state-pill.invoked { background: rgba(245, 158, 11, 0.22); color: #fcd34d; border-color: rgba(251, 191, 36, 0.5); }
        :global(:root:not([data-appearance='light'])) .node-invoke-icon { color: #fbbf24; }
        :global(:root:not([data-appearance='light'])) .tone-success { background: rgba(16, 185, 129, 0.22); color: #6ee7b7; }
        :global(:root:not([data-appearance='light'])) .tone-warning { background: rgba(245, 158, 11, 0.24); color: #fcd34d; }
        :global(:root:not([data-appearance='light'])) .tone-accent { background: rgba(59, 130, 246, 0.26); color: #93c5fd; }
        :global(:root:not([data-appearance='light'])) .tone-danger { background: rgba(239, 68, 68, 0.24); color: #fca5a5; }
        :global(:root:not([data-appearance='light'])) .tone-neutral { background: rgba(129, 140, 248, 0.2); color: #c7d2fe; }
        :global(:root:not([data-appearance='light'])) .verified-banner { background: rgba(16, 185, 129, 0.18); color: #6ee7b7; border-color: rgba(52, 211, 153, 0.38); }
        :global(:root:not([data-appearance='light'])) .v-btn-danger-ghost { background: rgba(239, 68, 68, 0.14); color: #fca5a5; border-color: rgba(248, 113, 113, 0.45); }
    }
    .worker-invite { display: flex; align-items: center; flex-wrap: wrap; gap: 8px 22px; padding: 10px 0; font-size: 12px; }
    .worker-invite .pair-note { flex-basis: 100%; }
    .worker-code { font: 650 21px ui-monospace, monospace; letter-spacing: .14em; user-select: all; }
    .pair-address { user-select: all; overflow-wrap: anywhere; }
</style>
