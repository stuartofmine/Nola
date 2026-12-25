<script lang="ts">
    import { onMount, tick } from 'svelte';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { api, apiResponse, apiErrorFromPayload, ApiError, errorMessage } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { locale, t } from '../lib/i18n';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';
    import { verifyNodes, refreshVerifyNodes, watchVerifyNodes, verifyOsName as osDisplay,
        verifiedInvite, validPairing, type WorkerInviteResponse, type WorkerPairing as Pairing, type VerifyNode } from '../lib/verifyNodes';
    import { pushToast } from '../lib/toast';


    let feedbackCompositionEndMs = 0;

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
        goal?: string;
        touch_paths?: string[];
        command?: string;
        claimed_by_node_id?: string;
        model_source?: string;
        slot_id?: number | null;
        exit_code?: number | null;
        summary: string;
        artifacts: VerifyArtifact[];
        updated_at_ms: number;
    }

    interface VerifyApproval {
        run_id: string;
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
        sandbox_path?: string;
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

    const location = workspacePageLocation();
    let loading = $state(false);
    let resultsHeader = $state<HTMLElement>();
    let errorBanner = $state('');
    const hostInfo = $derived($verifyNodes.host);
    const nodes = $derived($verifyNodes.nodes);
    let runs = $state.raw<VerifyRunEntry[]>([]);
    let runsUnavailable = $state(false);
    let runsLoaded = $state(false);
    let runPoll: VisiblePoll | undefined;
    let selectedRunId = $state('');

    // Pairing drawer state
    let showPair = $state(false);
    let pairNodeId = $state('');
    let pairOs = $state<'windows' | 'linux' | 'macos'>('macos');
    let pairCap = $state('default');
    let modelSource = $state<'host' | 'worker' | 'delegated'>('host');
    let minting = $state(false);
    let pairingsLoaded = $state(false);
    let pairings = $state<Pairing[]>([]);
    let confirming = $state('');
    let pairedName = '';
    let pairCode = $state('');
    const platformChoices = ['windows', 'macos', 'linux'] as const;
    let paired = $state<{id: string; host: string; scope: string; pin: string; deadline: number} | null>(null);
    let justPaired = $state('');
    let codeEnded = $state(false);
    let remaining = $state(0);
    const countdown = $derived(Math.floor(remaining / 60) + ':' + String(remaining % 60).padStart(2, '0'));

    function forgetInvite(reason: 'bound' | 'ended' | 'closed') {
        if (reason === 'bound') justPaired = pairings.find(p => p.token_id === paired?.id)?.node_id ?? '';
        else justPaired = '';
        codeEnded = reason === 'ended';
        if (reason === 'bound' && pairNodeId === pairedName) pairNodeId = '';
        paired = null;
        pairCode = '';
        remaining = 0;
        copiedCmd = copiedAddress = false;
        clearTimeout(copyTimer);
    }
    const nodeName = $derived.by(() => {
        if (pairNodeId.trim()) return pairNodeId.trim();
        // Re-selecting the same OS must bring back its pending invitation.
        // Its reserved name is not a different device.
        const used = new Set([...nodes, ...pairings.filter(record => record.token_id !== paired?.id)].map(item => item.node_id));
        let n = 1;
        while (used.has(pairOs + '-' + n)) n++;
        return pairOs + '-' + n;
    });
    const nameInUse = $derived(pairings.some(record => record.bound && record.node_id === nodeName));
    const scope = $derived(JSON.stringify([nodeName, pairOs, pairCap, modelSource]));
    let copiedCmd = $state(false);
    let copiedAddress = $state(false);

    function capabilityName(cap: string) {
        if (cap === 'default') return t($locale, 'verifyRuntime.defaultCap');
        if (cap === 'gui') return t($locale, 'verifyRuntime.guiCap');
        if (cap === 'headless') return t($locale, 'verifyRuntime.headlessCap');
        return cap;
    }

    // Launch run state
    let selectedTargets = $state<string[]>([]);
    let verifyCommand = $state('');
    let startingRun = $state(false);
    let sendingRun = $state(false);
    let modelTask = $state(true);
    let goal = $state('');
    let files = $state('');
    let initialized = false;
    const paths = $derived([...new Set(files.split(/\r?\n/).map(path => path.trim()).filter(Boolean))]);
    // Approval & log viewer state
    let feedbackByRun = $state<Record<string, string>>({});
    let actionBusy = $state(false);
    let expandedLogs = $state<Record<string, string>>({});
    let loadingLogId = $state('');
    let logRequest: AbortController | undefined;
    let lightboxUrl = $state<string | null>(null);
    let lightboxTitle = $state('');


    const selectedEntry = $derived.by(() => {
        if (!runs.length) return null;
        return runs.find(r => r.run.run_id === selectedRunId) ?? runs[0];
    });

    function supports(node: VerifyNode, model: boolean) {
        const scope = node.task_scope ?? (node.os === 'windows' ? 'models' : 'all');
        return scope === 'all' || scope === (model ? 'models' : 'commands');
    }

    const onlineTargets = $derived.by(() => {
        const groups = new Map<string, {key: string; os: string; cap: string; members: VerifyNode[]}>();
        for (const node of nodes) {
            if (!node.online || !supports(node, modelTask)) continue;
            for (const cap of new Set(node.capabilities)) {
                const key = JSON.stringify([node.os, cap]);
                const group = groups.get(key) ?? {key, os: node.os, cap, members: [] as VerifyNode[]};
                group.members.push(node);
                groups.set(key, group);
            }
        }
        for (const group of groups.values()) {
            for (const node of nodes) {
                if (node.os === group.os && node.online && supports(node, modelTask) && node.capabilities.includes('*')
                    && !group.members.includes(node)) group.members.push(node);
            }
            group.members.sort((a, b) => a.node_id.localeCompare(b.node_id));
        }
        return [...groups.values()].sort((a, b) => a.key.localeCompare(b.key));
    });

    const available = $derived(nodes.some(node => node.online));
    const chosenTargets = $derived(onlineTargets.filter(target => selectedTargets.includes(target.key)));
    const targetNames = $derived(chosenTargets.map(group => {
        const members = group.members.map(member => member.node_id + (modelTask && member.model_source
            ? ' · ' + t($locale, 'verifyRuntime.' + member.model_source + 'Model') : ''));
        return [osDisplay(group.os), capabilityName(group.cap), members.join(', ')].join(' · ');
    }).join('\n'));
    const invalidPaths = $derived(paths.some(path => /^(?:[/\\]|.:)|(?:^|[/\\])\.\.(?:[/\\]|$)/.test(path)));
    const missingInput = $derived.by(() => {
        if (!conversationId || !repoRoot) return 'verifyRuntime.requireGit';
        if ($verifyNodes.unavailable) return 'verifyRuntime.unavailable';
        if (runsUnavailable) return 'verifyRuntime.runsUnavailable';
        if (!hostInfo || !runsLoaded) return 'remote.loading';
        if (!onlineTargets.length) return available ? 'verifyRuntime.noMatch' : 'verifyRuntime.noNodes';
        if (!chosenTargets.length || chosenTargets.length !== selectedTargets.length) return 'verifyRuntime.selectTarget';
        if (!modelTask) return verifyCommand.trim() && verifyCommand.trim() !== 'true' ? '' : 'verifyRuntime.enterCommand';
        if (!goal.trim()) return 'verifyRuntime.enterGoal';
        if (invalidPaths) return 'verifyRuntime.invalidPaths';
        if (!paths.length || paths.length > 16) return 'verifyRuntime.pathLimit';
        return '';
    });
    const ready = $derived(!missingInput && !startingRun && !actionBusy && !showPair && location.active());
    let confirmation: ConfirmationHandle;
    let disposed = false;

    async function confirmDispatch(retryId?: string) {
        const origin = conversationId;
        const run = retryId ? selectedEntry?.run : undefined;
        if (retryId && retryId !== run?.run_id) return false;
        const folder = run?.sandbox_path || run?.repo_root || repoRoot;
        const entry = () => JSON.stringify([repoRoot, targetNames, selectedTargets, modelTask, goal, paths, verifyCommand,
            retryId && selectedEntry?.run.sandbox_path, retryId && selectedEntry?.run.repo_root,
            retryId && selectedEntry?.run.run_id, retryId && selectedEntry?.run.epoch, retryId && selectedEntry?.run.phase,
            retryId && selectedEntry?.run.snapshot_oid]);
        const state = entry();
        const dispatch = t($locale, 'verifyRuntime.sendTask');
        const accepted = await confirmation.ask({
            title: t($locale, 'verifyRuntime.checkDispatch'),
            description: [t($locale, 'verifyRuntime.snapshotNotice'),
                t($locale, modelTask ? 'verifyRuntime.modelNotice' : 'verifyRuntime.commandNotice')].join(' '),
            details: [
                {label: t($locale, 'chatInspector.workspace'), value: folder},
                {label: t($locale, 'verifyRuntime.destination'), value: targetNames},
                {label: t($locale, modelTask ? 'verifyRuntime.modelCheck' : 'verifyRuntime.commandCheck'), value: modelTask ? goal.trim() : verifyCommand.trim()},
                ...(modelTask ? [{label: t($locale, 'verifyRuntime.files'), value: paths.join('\n')}] : []),
            ],
            confirmLabel: dispatch,
        });
        if (!accepted || disposed || !location.active() || origin !== conversationId) return false;
        await refresh(true);
        await tick();
        if (disposed || !location.active() || origin !== conversationId || document.hidden) return false;
        if (missingInput || state !== entry()) {
            errorBanner = t($locale, retryId ? 'verifyRuntime.stale' : 'verifyRuntime.targetsChanged');
            return false;
        }
        return true;
    }

    function selectKind(model: boolean) {
        if (modelTask === model) return;
        initialized = true;
        modelTask = model;
        selectedTargets = [];
    }

    let launchForm = $state<HTMLDivElement>();
    function canReuse(job: VerifyJob) {
        if (job.access !== 'read_only') return false;
        return job.mode === 'agent_loop' ? !!job.goal?.trim() && !!job.touch_paths?.length : !!job.command?.trim();
    }

    async function reuseJob(job: VerifyJob) {
        if (!canReuse(job) || actionBusy || startingRun || !location.active()) return;
        const model = job.mode === 'agent_loop';
        const nextGoal = job.goal ?? '';
        const nextPaths = job.touch_paths?.join('\n') ?? '';
        const nextCommand = job.command ?? '';
        const replacing = model ? (goal !== nextGoal || files !== nextPaths) && (goal.trim() || files.trim())
            : verifyCommand !== nextCommand && verifyCommand.trim();
        if (replacing && !await confirmation.ask({
            title: t($locale, 'verifyRuntime.updateDraft'),
            description: t($locale, 'verifyRuntime.updateDraftBody'),
            confirmLabel: t($locale, 'verifyRuntime.updateDraft'),
        })) return;
        if (disposed || !location.active() || !selectedEntry?.jobs.some(row => row.job_id === job.job_id)) return;
        if (showPair) togglePairing();
        selectKind(model);
        if (model) {
            goal = nextGoal;
            files = nextPaths;
        } else {
            verifyCommand = nextCommand;
        }
        selectedTargets = onlineTargets.filter(group => group.os === job.target_os && group.cap === job.target_cap).map(group => group.key);
        await tick();
        launchForm?.querySelector<HTMLElement>('.command-input')?.focus({preventScroll: true});
        launchForm?.scrollIntoView({block: 'nearest'});
    }

    const pairCommand = $derived.by(() => {
        if (!pairCode || !paired || paired.scope !== scope) return '';
        return `nola worker --pair ${paired.host} --model-source ${modelSource}`;
    });

    function runLabel(entry: VerifyRunEntry): string {
        const current = entry.jobs.filter(job => job.epoch === entry.run.epoch);
        if (entry.run.phase === 'CODING' && !current.length) return t($locale, 'verifyRuntime.notDispatched');
        if (entry.run.phase === 'VERIFYING' && current.length && current.every(job => job.status === 'queued')) {
            return t($locale, 'verifyRuntime.awaitingClaim');
        }
        if (entry.run.phase === 'CODING' && current.length && current.every(job =>
            job.mode === 'agent_loop' && job.access === 'read_only' && job.status === 'completed')) {
            return t($locale, 'verifyRuntime.reviewDone');
        }
        return phaseLabel(entry.run.phase);
    }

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

    $effect(() => {
        if (!hostInfo) return;
        if (!initialized && nodes.some(n => n.online)) {
            modelTask = nodes.some(n => n.online && supports(n, true));
            initialized = true;
        }
        const valid = selectedTargets.filter(key => onlineTargets.some(target => target.key === key));
        if (valid.length !== selectedTargets.length) selectedTargets = valid;
    });

    async function refresh(afterMutation = false) {
        if (!afterMutation) loading = true;
        try {
            await Promise.all([
                refreshVerifyNodes(afterMutation),
                runPoll?.refresh(afterMutation),
                !afterMutation && !minting ? pairPoll?.refresh() : undefined,
            ]);
        } finally {
            loading = false;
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
    let pairPoll: VisiblePoll | undefined;
    let pairingsUnavailable = $state(false);
    let copyTimer: ReturnType<typeof setTimeout> | undefined;

    $effect(() => {
        if (!showPair || !location.active()) return;
        pairingsLoaded = false;
        pairingsUnavailable = false;
        pairPoll = pollWhileVisible({
            read: signal => api<{ok: boolean; pairings: Pairing[]}>('/api/verify/tokens', { signal, cache: 'no-store' }),
            update(data) {
                if (data.ok !== true || !Array.isArray(data.pairings) || !data.pairings.every(validPairing)
                    || new Set(data.pairings.map(row => row.token_id)).size !== data.pairings.length) throw new Error();
                pairingsLoaded = true;
                pairingsUnavailable = false;
                if (confirming && data.pairings.find(row => row.token_id === confirming)?.bound
                    !== pairings.find(row => row.token_id === confirming)?.bound) confirming = '';
                pairings = data.pairings;
                if (paired && !pairings.some(p => p.token_id === paired?.id && !p.bound)) {
                    forgetInvite(pairings.some(p => p.token_id === paired?.id && p.bound) ? 'bound' : 'ended');
                    void refreshVerifyNodes(true);
                }
            },
            failed() { pairingsUnavailable = true; },
            interval: () => paired || pairingsUnavailable ? 5000 : 30_000,
        });
        return () => {
            pairPoll?.stop();
            pairPoll = undefined;
        };
    });

    function togglePairing() {
        showPair = !showPair;
        confirming = '';
        if (!showPair) {
            pairRevision++;
            forgetInvite('closed');
            if (pairedName === pairNodeId) pairNodeId = '';
        }
    }

    async function revoke(id: string) {
        if (confirming !== id) {
            confirming = id;
            return;
        }
        if (minting || !pairingsLoaded || pairingsUnavailable || !location.active()) return;
        minting = true;
        errorBanner = '';
        pairPoll?.cancel();
        try {
            const receipt = await api<{ok: boolean}>(`/api/verify/tokens/${encodeURIComponent(id)}/revoke`, {method: 'POST', body: '{}'});
            if (receipt.ok !== true) throw new Error('pairing_unavailable');
            pairRevision++;
            pairings = pairings.filter(p => p.token_id !== id);
            void refreshVerifyNodes(true);
            if (paired?.id === id) forgetInvite('closed');
            if (!pairings.some(p => p.node_id === justPaired && p.bound)) justPaired = '';
        } catch (err) {
            errorBanner = verificationError(err);
        } finally {
            confirming = '';
            minting = false;
            void pairPoll?.refresh(true);
        }
    }

    async function mintWorkerToken() {
        if (!nodeName || nameInUse || minting || !showPair || !pairingsLoaded || pairingsUnavailable || !location.active()) return;
        pairPoll?.cancel();
        minting = true;
        errorBanner = '';
        try {
            if (!pairNodeId.trim()) { pairedName = nodeName; pairNodeId = nodeName; }
            const requestedScope = scope;
            const deadline = Date.now() + 300_000;
            const revision = ++pairRevision;
            const res = await api<WorkerInviteResponse>('/api/verify/tokens', {
                method: 'POST',
                body: JSON.stringify({
                    pairing_method: 'code_v1',
                    runner_protocol: modelSource === 'delegated' ? 3 : 2,
                    model_source: modelSource,
                    node_id: nodeName,
                    os: pairOs,
                    allowed_caps: [pairCap.trim() || 'default'],
                }),
            });
            if (!showPair || revision !== pairRevision || requestedScope !== scope) return;
            const {entry, address: host, pin} = verifiedInvite(res, nodeName, pairOs, modelSource, pairCap.trim() || 'default');
            if (deadline <= Date.now()) throw new Error('pairing_unavailable');
            pairings = [entry, ...pairings.filter(row => row.token_id !== paired?.id && row.token_id !== entry.token_id)];
            remaining = Math.ceil((deadline - Date.now()) / 1000);
            paired = {id: res.record.token_id, host, scope: requestedScope, pin, deadline};
            codeEnded = false;
            justPaired = '';
            pairCode = res.code;
            confirming = '';
            copiedCmd = false;
            copiedAddress = false;
        } catch (err) {
            errorBanner = verificationError(err, 'verifyRuntime.workerError');
        } finally {
            minting = false;
            void pairPoll?.refresh(true);
        }
    }

    $effect(() => {
        const invite = paired;
        if (!invite) return;
        const updateTime = () => {
            if (invite.id !== paired?.id) return;
            remaining = Math.max(0, Math.ceil((invite.deadline - Date.now()) / 1000));
            if (remaining === 0) {
                forgetInvite('ended');
                void pairPoll?.refresh(true);
            }
        };
        const timer = setInterval(updateTime, 1000);
        document.addEventListener('visibilitychange', updateTime);
        return () => {
            clearInterval(timer);
            document.removeEventListener('visibilitychange', updateTime);
        };
    });

    async function copyPairInfo(address = false) {
        if (!pairCommand || !paired) return;
        const original = paired.id;
        const ok = await copyTextToClipboard(address ? paired.host : pairCommand);
        if (paired?.id !== original) return;
        if (ok) {
            copiedCmd = !address;
            copiedAddress = address;
            clearTimeout(copyTimer);
            copyTimer = setTimeout(() => { copiedCmd = false; copiedAddress = false; }, 1800);
        } else {
            errorBanner = t($locale, 'diagnostics.copyFailed');
        }
    }

    function verificationError(err: unknown, fallback = 'shell.error.requestFailed'): string {
        if (err instanceof ApiError) {
            if (err.code) {
                const key = 'verifyRuntime.error.' + err.code;
                const label = t($locale, key);
                if (label !== key) return label;
            }
            if (err.status === 409) return t($locale, 'verifyRuntime.stale');
        }
        return err instanceof ApiError && err.canonical?.user_message ? errorMessage(err) : t($locale, fallback);
    }

    async function startVerifyRun(retryId?: string) {
        if (!ready) return;
        startingRun = true;
        errorBanner = '';
        try {
            if (!await confirmDispatch(retryId)) return;
            sendingRun = true;
            const specs = selectedTargets.map((key, idx) => {
                const [target_os, target_cap] = JSON.parse(key) as [string, string];
                return {
                    subtask_id: `${target_os}-${target_cap}-${idx + 1}`,
                    mode: modelTask ? 'agent_loop' : 'deterministic_job',
                    access: 'read_only',
                    target_os,
                    target_cap: target_cap || 'default',
                    ...(modelTask ? { goal: goal.trim(), touch_paths: paths, max_steps: 1 } : { command: verifyCommand.trim() }),
                };
            });
            const payload: Record<string, unknown> = {
                conversation_id: conversationId,
                specs,
            };
            if (retryId && selectedEntry) Object.assign(payload, runFields(selectedEntry.run));
            else if (repoRoot) payload.repo_root = repoRoot;
            const path = retryId ? `/api/verify/runs/${encodeURIComponent(retryId)}/dispatch` : '/api/verify/runs';
            const res = await api<{ ok: boolean; run: VerifyRun; jobs: VerifyJob[] }>(path, {
                method: 'POST',
                body: JSON.stringify(payload),
            });
            if (disposed) return;
            if (!res.ok || !res.run?.run_id || res.run.conversation_id !== conversationId ||
                (retryId && res.run.run_id !== retryId) || res.jobs?.length !== specs.length
                || !specs.every(spec => res.jobs.some(job => job.run_id === res.run.run_id
                    && job.epoch === res.run.epoch && job.subtask_id === spec.subtask_id && job.mode === spec.mode
                    && job.access === spec.access && job.target_os === spec.target_os && job.target_cap === spec.target_cap
                    && ('command' in spec ? job.command === spec.command
                        : !job.command && job.goal === spec.goal
                            && JSON.stringify(job.touch_paths) === JSON.stringify(spec.touch_paths))))) {
                throw new Error('dispatch.invalid');
            }
            selectedRunId = res.run.run_id;
            await refresh(true);
            await tick();
            if (!disposed && location.active()) resultsHeader?.focus();
        } catch (err) {
            errorBanner = verificationError(err, 'verifyRuntime.actionError');
            if (sendingRun && !disposed && location.active()) await refresh(true);
        } finally {
            sendingRun = false;
            startingRun = false;
        }
    }

    function runFields(run: VerifyRun) {
        return {conversation_id: run.conversation_id, epoch: run.epoch, oid: run.snapshot_oid, phase: run.phase};
    }

    function folderOf(run: VerifyRun) {
        return run.sandbox_path || run.repo_root;
    }

    function feedbackKey(run: VerifyRun) {
        return JSON.stringify([run.run_id, run.epoch, run.snapshot_oid]);
    }

    function runName(entry: VerifyRunEntry) {
        const job = entry.jobs.find(job => job.epoch === entry.run.epoch);
        return job?.command || job?.goal || folderOf(entry.run)?.split(/[/\\]/).filter(Boolean).at(-1)
            || entry.run.run_id.slice(0, 11);
    }

    async function runAction(action: 'APPROVE' | 'REQUEST_CHANGES' | 'CANCEL') {
        const run = selectedEntry?.run;
        const cancel = action === 'CANCEL';
        if (!run || actionBusy || startingRun || runsUnavailable || !location.active()
            || run.conversation_id !== conversationId
            || run.phase !== (cancel ? 'VERIFYING' : 'AWAITING_APPROVAL')) return;
        actionBusy = true;
        errorBanner = '';
        const key = feedbackKey(run);
        let submitted = false;
        const feedback = action === 'REQUEST_CHANGES' ? (feedbackByRun[key] || '').trim() : '';
        try {
            const label = t($locale, cancel ? 'verifyRuntime.cancelRun'
                : action === 'APPROVE' ? 'verifyRuntime.approveBtn' : 'verifyRuntime.requestChangesBtn');
            const accepted = await confirmation.ask({
                title: cancel ? t($locale, 'verifyRuntime.cancelQuestion') : label,
                description: t($locale, cancel ? 'verifyRuntime.stopNotice'
                    : action === 'APPROVE' ? 'verifyRuntime.reviewNote' : 'verifyRuntime.changesNotice'),
                details: [
                    {label: t($locale, 'verifyRuntime.taskFolder'), value: folderOf(run)},
                    {label: t($locale, 'verifyRuntime.epoch', {epoch: run.epoch}),
                        value: t($locale, 'verifyRuntime.snapshot', {oid: run.snapshot_oid})},
                    ...(feedback ? [{label, value: feedback}] : []),
                ],
                confirmLabel: label,
                destructive: cancel,
            });
            if (!accepted || disposed || !location.active()) return;
            const selected = selectedEntry?.run;
            if (!selected || runsUnavailable || selected.phase !== run.phase
                || selected.conversation_id !== conversationId || feedbackKey(selected) !== key) {
                errorBanner = t($locale, 'verifyRuntime.stale');
                return;
            }
            submitted = true;
            const result = await api<{ok: boolean; run: VerifyRun; approval?: VerifyApproval}>(
                '/api/verify/runs/' + encodeURIComponent(run.run_id) + (cancel ? '/cancel' : '/approve'), {
                    method: 'POST',
                    body: JSON.stringify({...runFields(run), ...(cancel ? {} : { action, feedback, actor: 'web-client' })}),
                },
            );
            const after = result.run;
            const approval = result.approval;
            const expected = cancel ? 'CANCELLED' : action === 'APPROVE' ? 'APPROVED' : 'CODING';
            if (result.ok !== true || after?.run_id !== run.run_id || after.conversation_id !== run.conversation_id
                || after.snapshot_oid !== run.snapshot_oid || after.phase !== expected
                || after.epoch !== run.epoch + (action === 'REQUEST_CHANGES' ? 1 : 0)
                || (!cancel && (approval?.run_id !== run.run_id || approval.epoch !== run.epoch
                    || approval.expected_oid !== run.snapshot_oid || approval.action !== action))) {
                throw new Error('verification.invalid');
            }
            delete feedbackByRun[key];
        } catch (err) {
            errorBanner = verificationError(err, 'verifyRuntime.actionError');
        } finally {
            if (!disposed && location.active() && submitted) await refresh(true);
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
        logRequest?.abort();
        const controller = new AbortController();
        logRequest = controller;
        loadingLogId = key;
        try {
            const res = await apiResponse(blobUrl(runId, jobId, name), { signal: controller.signal });
            if (!res.ok) throw apiErrorFromPayload(res.status, await res.json().catch(() => null));
            const text = await res.text();
            if (!controller.signal.aborted) expandedLogs = { ...expandedLogs, [key]: text };
        } catch (err) {
            if (!controller.signal.aborted) errorBanner = verificationError(err);
        } finally {
            if (logRequest === controller) {
                loadingLogId = '';
                logRequest = undefined;
            }
        }
    }

    async function applyPatch(runId: string, jobId: string, blobName: string) {
        if (actionBusy || runsUnavailable) return;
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
        if (!conversationId) togglePairing();
        return () => {
            disposed = true;
            clearTimeout(copyTimer);
            pairRevision++;
        };
    });

    // An embedded workbench can stay mounted behind a different workspace tab.
    // Keep the draft but release fast host polling and the scoped run reader.
    $effect(() => {
        if (!location.active()) return;
        const release = watchVerifyNodes();
        const owner = conversationId;
        if (owner) {
            let last = '';
            runPoll = pollWhileVisible({
                read: signal => api<{ok: boolean; runs: VerifyRunEntry[]}>(
                    '/api/verify/runs?conversation_id=' + encodeURIComponent(owner),
                    {signal, cache: 'no-store'},
                ),
                update(result) {
                    if (result.ok !== true || !Array.isArray(result.runs)
                        || new Set(result.runs.map(entry => entry.run.run_id)).size !== result.runs.length
                        || result.runs.some(({run, jobs, approvals}) => !run.run_id || run.conversation_id !== owner
                            || !Array.isArray(jobs) || jobs.some(job => job.run_id !== run.run_id)
                            || new Set(jobs.map(job => job.job_id)).size !== jobs.length
                            || !Array.isArray(approvals) || approvals.some(row => row.run_id !== run.run_id))) throw new Error();
                    runsLoaded = true;
                    runsUnavailable = false;
                    const key = JSON.stringify(result.runs);
                    if (key === last) return;
                    last = key;
                    runs = result.runs;
                    if (!runs.some(entry => entry.run.run_id === selectedRunId)) {
                        selectedRunId = runs[0]?.run.run_id ?? '';
                    }
                },
                failed() { runsUnavailable = true; },
                interval: () => runs.some(({run}) => ['VERIFYING', 'FIXING'].includes(run.phase))
                    || hostInfo?.invoked ? 3000 : 10_000,
            });
        }
        return () => {
            release();
            runPoll?.stop();
            runPoll = undefined;
            logRequest?.abort();
        };
    });
</script>

{#snippet platformIcon(os: string)}
    <span class="node-os-icon os-{os.toLowerCase()}" aria-hidden="true">
        {#if os.toLowerCase() === 'windows'}
            <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor"><rect x="1.5" y="1.5" width="5.7" height="5.7" rx="1"/><rect x="8.8" y="1.5" width="5.7" height="5.7" rx="1"/><rect x="1.5" y="8.8" width="5.7" height="5.7" rx="1"/><rect x="8.8" y="8.8" width="5.7" height="5.7" rx="1"/></svg>
        {:else if os.toLowerCase() === 'linux'}
            <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="1.75" y="2.5" width="12.5" height="11" rx="2"/><path d="M4.75 6.25 7.25 8.25 4.75 10.25M8.5 10.25h2.75"/></svg>
        {:else}
            <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="2.25" y="2.75" width="11.5" height="8.25" rx="1.5"/><path d="M1.25 13h13.5"/></svg>
        {/if}
    </span>
{/snippet}

<ConfirmationDialog bind:this={confirmation} />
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
                <h3>{t($locale, conversationId ? 'verifyRuntime.title' : 'verifyRuntime.deviceSetup')}</h3>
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
            <p class="verify-subtitle">{t($locale, conversationId ? 'verifyRuntime.subtitle' : 'verifyRuntime.setupIntro')}</p>
        </div>
        <div class="verify-header-actions">
            {#if conversationId}
                <button type="button" class="v-btn" class:v-btn-primary={available === showPair} class:v-btn-ghost={available !== showPair}
                    aria-expanded={showPair} disabled={minting} onclick={togglePairing}>
                    {t($locale, !showPair ? 'verifyRuntime.pairWorker' : available ? 'verifyRuntime.toDispatch' : 'verifyRuntime.closePair')}
                </button>
            {/if}
            <button type="button" class="v-btn v-btn-ghost" disabled={loading} onclick={() => void refresh()}>
                {t($locale, 'verifyRuntime.refresh')}
            </button>
        </div>
    </header>

    {#if $verifyNodes.unavailable || runsUnavailable}
        <div class="verify-alert" role="status">
            {t($locale, $verifyNodes.unavailable ? 'verifyRuntime.unavailable' : 'verifyRuntime.runsUnavailable')}
        </div>
    {/if}
    {#if errorBanner}
        <div class="verify-alert" role="alert">{errorBanner}</div>
    {/if}

    <!-- Pair Worker Drawer -->
    {#if showPair}
        <div class="pair-card">
            {#if pairingsUnavailable && !$verifyNodes.unavailable}
                <div class="verify-alert" role="status">{t($locale, 'verifyRuntime.pairingsUnavailable')}</div>
            {/if}
            <div class="pair-form">
                <strong class="pair-step"><span>1</span>{t($locale, 'verifyRuntime.prepareHere')}</strong>
                <fieldset class="os-picker" disabled={minting}>
                    <legend>{t($locale, 'verifyRuntime.pairDeviceOS')}</legend>
                    <div class="os-options">
                        {#each platformChoices as platform (platform)}
                            <label class:chosen={pairOs === platform}>
                                <input type="radio" value={platform} bind:group={pairOs}
                                    onchange={() => { if (pairNodeId === pairedName) pairNodeId = ''; }} />
                                {@render platformIcon(platform)}
                                {osDisplay(platform)}
                            </label>
                        {/each}
                    </div>
                </fieldset>
                <label class="pair-field">
                    <span>{t($locale, 'verifyRuntime.modelSource')}</span>
                    <select class="model-source" disabled={minting} bind:value={modelSource}>
                        <option value="host">{t($locale, 'verifyRuntime.hostModel')}</option>
                        <option value="worker">{t($locale, 'verifyRuntime.workerModel')}</option>
                        <option value="delegated">{t($locale, 'verifyRuntime.delegatedModel')}</option>
                    </select>
                </label>
                <p class="pair-note source-guidance" class:sensitive={modelSource === 'delegated'}>
                    {t($locale, 'verifyRuntime.' + modelSource + 'Note')}
                </p>
                {#if pairOs === 'windows'}<p class="pair-note">{t($locale, 'verifyRuntime.sandboxNote')}</p>{/if}
                <details class="pair-options">
                    <summary>{t($locale, 'verifyRuntime.deviceOptions')} · {nodeName} · {capabilityName(pairCap)}</summary>
                    <div class="option-fields">
                        <label class="pair-field">
                            <span>{t($locale, 'verifyRuntime.nodeIdLabel')}</span>
                            <input type="text" maxlength="64" disabled={minting} bind:value={pairNodeId} placeholder={nodeName} autocomplete="off" spellcheck="false" />
                        </label>
                        <label class="pair-field">
                            <span>{t($locale, 'verifyRuntime.capLabel')}</span>
                            <select disabled={minting} bind:value={pairCap}>
                                <option value="default">{capabilityName('default')}</option>
                                <option value="gui">{capabilityName('gui')}</option>
                                <option value="headless">{capabilityName('headless')}</option>
                            </select>
                        </label>
                    </div>
                </details>
                {#if nameInUse}
                    <div class="verify-alert" role="status">{t($locale, 'verifyRuntime.nameInUse')}</div>
                {/if}
                <button type="button" class="v-btn v-btn-primary" disabled={minting || !pairingsLoaded || pairingsUnavailable || nameInUse || !hostInfo}
                    onclick={() => void mintWorkerToken()}>
                    {t($locale, minting ? 'remote.loading' : paired ? 'verifyRuntime.newPairCode' : 'verifyRuntime.mintToken')}
                </button>
            </div>
            <div class="pair-destination" class:invited={!!pairCommand}>
                <strong class="pair-step">
                    <span>2</span>{t($locale, 'verifyRuntime.finishThere', {os: osDisplay(pairOs)})}
                </strong>
                <p class="pair-road">{t($locale, pairOs === 'linux' ? 'verifyRuntime.pairGuideLinux'
                    : pairOs === 'windows' ? 'verifyRuntime.pairGuideWindows' : 'verifyRuntime.pairGuideMac')}</p>
                {#if pairCommand && paired}
                    <div class="worker-invite">
                        <div class="invite-line">
                            <span class="pair-note">{t($locale, 'verifyRuntime.workerHost')}</span>
                            <code class="pair-address">{paired.host}</code>
                            <button type="button" class="v-btn v-btn-sm v-btn-ghost" onclick={() => void copyPairInfo(true)}>
                                {t($locale, copiedAddress ? 'verifyRuntime.copied' : 'diagnostics.copy')}
                            </button>
                        </div>
                        <div class="invite-line">
                            <span class="pair-note">{t($locale,'verifyRuntime.codeLabel')}</span>
                            <strong class="worker-code" dir="ltr">{pairCode}</strong>
                            <span class="code-clock" role="timer">{countdown}</span>
                        </div>
                        <span class="pair-note">{t($locale, 'verifyRuntime.tokenScopeNote')}</span>
                        {#if paired.pin}
                            <div class="worker-pin">
                                <span class="pair-note">{t($locale,'verifyRuntime.workerPin')}</span>
                                <code dir="ltr">{paired.pin}</code>
                            </div>
                        {/if}
                    </div>
                    {#if pairOs !== 'linux'}<p class="pair-note">{t($locale, 'verifyRuntime.pairCompare')}</p>{/if}
                    <details class="pair-options cli-guide" open={pairOs === 'linux'}>
                        <summary>CLI</summary>
                        <div class="pair-output">
                            <code>{pairCommand}</code>
                            <button type="button" class="v-btn v-btn-ghost" onclick={() => void copyPairInfo()}>
                                {copiedCmd ? t($locale, 'verifyRuntime.copied') : t($locale, 'verifyRuntime.copyCmd')}
                            </button>
                        </div>
                    </details>
                {:else}
                    <div class="invite-next" role="status">
                        {#if paired}
                            {t($locale, 'verifyRuntime.pairOptionsChanged')}
                        {:else if justPaired}
                            {#if nodes.some(n => n.node_id === justPaired && n.online)}
                                <strong>{justPaired} · {t($locale, 'verifyRuntime.workerOnline')}</strong>
                            {:else}
                                {t($locale, 'verifyRuntime.pairComplete', {name: justPaired})}
                            {/if}
                        {:else}
                            {t($locale, codeEnded ? 'verifyRuntime.pairCodeEnded' : 'verifyRuntime.pairWaiting')}
                        {/if}
                    </div>
                    {#if !justPaired}
                        <span class="pair-note">{t($locale, 'verifyRuntime.tokenScopeNote')}</span>
                    {/if}
                {/if}
            </div>
            {#if pairings.length > 0}
                <strong class="pair-list-title">{t($locale, 'verifyRuntime.pairAccess')} · {pairings.length}</strong>
            {/if}
            {#each pairings as pairing (pairing.token_id)}
                <div class="pair-access">
                    <span class="pair-name">{@render platformIcon(pairing.os)} <strong>{pairing.node_id}</strong> · {osDisplay(pairing.os)} · {t($locale, 'verifyRuntime.' + pairing.source + 'Model')} <code>{pairing.token_id.slice(-8)}</code></span>
                    {#if !pairing.bound}<span class="pair-note">{t($locale, 'verifyRuntime.awaitingPair')}</span>{/if}
                    {#if confirming === pairing.token_id}
                        <button type="button" class="v-btn v-btn-ghost" onclick={() => confirming = ''}>{t($locale, 'verifyRuntime.keepPair')}</button>
                    {/if}
                    <button type="button" class="v-btn v-btn-danger-ghost revoke-pair" disabled={minting || !pairingsLoaded || pairingsUnavailable} onclick={() => void revoke(pairing.token_id)}>
                        {t($locale, confirming === pairing.token_id ? 'verifyRuntime.confirmRevoke' : 'verifyRuntime.revokePair')}
                    </button>
                </div>
                {#if confirming === pairing.token_id}
                    <p class="pair-note" role="status">
                        {t($locale, pairing.bound ? 'verifyRuntime.revokeNotice' : 'verifyRuntime.revokePending')}
                        {#if pairing.bound && pairing.source === 'delegated'}
                            {t($locale, 'verifyRuntime.rotateNotice')}
                        {/if}
                    </p>
                {/if}
            {/each}
        </div>
    {/if}

    {#if !conversationId && hostInfo && hostInfo.online_nodes > 0}
        <div class="pair-next">
            <span>{t($locale, 'verifyRuntime.onlineCount', { count: hostInfo.online_nodes, total: hostInfo.total_nodes })}</span>
            <a href="/conversations" class="v-btn v-btn-primary">{t($locale, 'shell.conversations')}</a>
        </div>
    {/if}
    {#if conversationId}
    {#if !showPair && hostInfo && !available && !goal && !files && !verifyCommand}
        <div class="verify-empty" role="status">{t($locale, 'verifyRuntime.noNodes')}</div>
    {:else if !showPair && (hostInfo || goal || files || verifyCommand)}
    <div class="nodes-launch-bar" bind:this={launchForm}>
        <div class="step-line">
            <strong class="pair-step"><span>1</span>{t($locale, 'verifyRuntime.taskKind')}</strong>
            <div class="task-types">
                {#each [true, false] as model}
                    <button type="button" class="v-btn" aria-pressed={model === modelTask}
                        class:v-btn-primary={model === modelTask} class:v-btn-ghost={model !== modelTask}
                        onclick={() => selectKind(model)}>{t($locale, model ? 'verifyRuntime.modelCheck' : 'verifyRuntime.commandCheck')}</button>
                {/each}
            </div>
        </div>
        <div class="nodes-strip">
            <strong class="pair-step"><span>2</span>{t($locale, 'verifyRuntime.targets')}</strong>
            {#if !hostInfo}
                <span class="empty-inline">{t($locale, $verifyNodes.unavailable ? 'verifyRuntime.unavailable' : 'remote.loading')}</span>
            {:else if onlineTargets.length === 0}
                <span class="empty-inline">{t($locale, available ? 'verifyRuntime.noMatch' : 'verifyRuntime.noNodes')}</span>
            {:else}
                <span class="empty-inline">{t($locale, 'verifyRuntime.routing')}</span>
                <div class="node-pills">
                    {#each onlineTargets as group (group.key)}
                        {@const node = group.members[0]}
                        {@const selected = selectedTargets.includes(group.key)}
                        <button type="button" class="node-chip" class:selected aria-pressed={selected}
                            onclick={() => toggleTarget(group.key)}>
                                <span aria-hidden="true">{selected ? '✓' : '○'}</span>
                                {@render platformIcon(node.os)}
                                <span class="node-os">{osDisplay(node.os)}</span>
                                <span class="node-cap">{capabilityName(group.cap)}</span>
                                {#each group.members as member (member.node_id)}
                                    <span class="node-slots">
                                        {member.node_id} · {t($locale, 'verifyRuntime.slots', {busy: member.busy_slots, max: member.max_slots})}
                                        {#if modelTask && member.model_source} · {t($locale, 'verifyRuntime.' + member.model_source + 'Model')}{/if}
                                    </span>
                                {/each}
                        </button>
                    {/each}
                </div>
            {/if}
        </div>
        <strong class="pair-step"><span>3</span>{t($locale, 'verifyRuntime.taskDetails')}</strong>
        {#if modelTask}
            <div class="task-fields">
                <label class="task-field">
                    <span>{t($locale, 'verifyRuntime.goal')}</span>
                    <textarea class="command-input" rows="3" maxlength="4096" bind:value={goal}
                        aria-label={t($locale, 'verifyRuntime.goal')} placeholder={t($locale, 'verifyRuntime.enterGoal')}></textarea>
                </label>
                <label class="task-field">
                    <span>{t($locale, 'verifyRuntime.files')} <small>{paths.length} / 16</small></span>
                    <textarea class="command-input" rows="3" bind:value={files} aria-invalid={paths.length > 16 || invalidPaths}
                        spellcheck="false" aria-label={t($locale, 'verifyRuntime.paths')} placeholder={t($locale, 'verifyRuntime.paths')}></textarea>
                </label>
            </div>
        {:else}
            <input type="text" class="command-input" maxlength="4096" bind:value={verifyCommand} spellcheck="false"
                aria-label={t($locale, 'verifyRuntime.commandPlaceholder')} placeholder={t($locale, 'verifyRuntime.commandPlaceholder')} />
        {/if}
        {#if repoRoot}
            <div class="task-directory">
                <span>{t($locale, 'chatInspector.workspace')}</span>
                <bdi dir="ltr">{repoRoot}</bdi>
            </div>
        {/if}
        <div class="launch-row">
            <span class="launch-note" class:invalid={modelTask && (paths.length > 16 || invalidPaths)} role="status">
                {#if missingInput}
                    {t($locale, missingInput)}
                {:else if modelTask}
                    {t($locale, 'verifyRuntime.modelNotice')}
                {:else}
                    {t($locale, 'verifyRuntime.commandNotice')}
                {/if}
            </span>
            <button type="button" class="v-btn v-btn-primary" disabled={!ready} onclick={() => void startVerifyRun()}>
                {t($locale, sendingRun ? 'verifyRuntime.startingRun' : 'verifyRuntime.reviewProject')}
                {#if chosenTargets.length > 1} · {chosenTargets.length}{/if}
            </button>
        </div>
    </div>
    {/if}
    <h4 class="results-header" tabindex="-1" bind:this={resultsHeader}>{t($locale, 'verifyRuntime.results')}</h4>
    <!-- Runs Selector + Active Run Workbench -->
    {#if !runsLoaded && !runsUnavailable}
        <div class="verify-empty" role="status">{t($locale, 'remote.loading')}</div>
    {:else if runs.length === 0 && !runsUnavailable}
        <div class="verify-empty">{t($locale, 'verifyRuntime.noRuns')}</div>
    {:else if selectedEntry}
        {@const activeRun = selectedEntry.run}
        {@const approvedRecord = selectedEntry.approvals.find(a => a.action === 'APPROVE' && a.verified_ref
            && a.epoch === activeRun.epoch && a.expected_oid === activeRun.snapshot_oid)}
        {@const jobs = selectedEntry.jobs.filter(j => j.epoch === activeRun.epoch)}
        {#if runs.length > 1}
        <div class="runs-tabs" role="group" aria-label={t($locale, 'verifyRuntime.history')}>
            {#each runs as entry (entry.run.run_id)}
                <button
                    type="button"
                    aria-pressed={entry.run.run_id === activeRun.run_id}
                    title={runName(entry) + ' · ' + entry.run.run_id}
                    class="run-tab"
                    class:active={entry.run.run_id === activeRun.run_id}
                    onclick={() => (selectedRunId = entry.run.run_id)}
                >
                    <span class="run-title">{runName(entry)}</span>
                    <span class="phase-pill {phaseTone(entry.run.phase)}">{runLabel(entry)}</span>
                </button>
            {/each}
        </div>

        {/if}
        <div class="run-detail-card">
            <div class="task-directory">
                <span>{t($locale, 'verifyRuntime.taskFolder')}</span>
                <bdi dir="ltr">{folderOf(activeRun)}</bdi>
            </div>
            <div class="run-meta-bar">
                <div class="run-meta-pills">
                    <span class="phase-pill {phaseTone(activeRun.phase)}">{runLabel(selectedEntry)}</span>
                    <span class="meta-chip">{t($locale, 'verifyRuntime.epoch', { epoch: activeRun.epoch })}</span>
                    <code class="meta-chip">{t($locale, 'verifyRuntime.snapshot', { oid: activeRun.snapshot_oid.slice(0, 8) })}</code>
                </div>
                {#if activeRun.phase === 'FAILED' || activeRun.phase === 'CODING'}
                    <button type="button" class="v-btn v-btn-primary verify-retry"
                        disabled={actionBusy || !ready}
                        onclick={() => void startVerifyRun(activeRun.run_id)}>
                        {t($locale, jobs.length ? 'verifyRuntime.recheck' : 'verifyRuntime.checkSaved')}
                    </button>
                {:else if activeRun.phase === 'VERIFYING'}
                    <button type="button" class="v-btn v-btn-danger-ghost" disabled={actionBusy || runsUnavailable} onclick={() => void runAction('CANCEL')}>
                        {t($locale, 'verifyRuntime.cancelRun')}
                    </button>
                {/if}
            </div>

            {#if activeRun.phase === 'FAILED' || activeRun.phase === 'CODING'}
                <div class="launch-note">{t($locale, 'verifyRuntime.snapshotRetry')}</div>
            {/if}

            <!-- Per-Node Job Grid -->
            <div class="jobs-grid">
                {#each jobs as job (job.job_id)}
                    <article class="job-card">
                        <div class="job-head">
                            <div class="job-title">
                                <span class="job-os os-{job.target_os.toLowerCase()}">{osDisplay(job.target_os)}</span>
                                <span class="job-cap">{capabilityName(job.target_cap)}</span>
                                {#if job.claimed_by_node_id}
                                    <strong>{job.claimed_by_node_id}</strong>
                                    {#if job.model_source}<span>{t($locale, 'verifyRuntime.' + job.model_source + 'Model')}</span>{/if}
                                {/if}
                                <span class="job-mode" class:mode-fixer={job.mode === 'agent_loop'}>
                                    {job.mode === 'agent_loop'
                                        ? t($locale, job.access === 'read_only' ? 'verifyRuntime.modelCheck' : 'verifyRuntime.modeFixer')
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

                        {#if canReuse(job)}
                            <div class="reuse-row">
                                <span title={job.goal || job.command}>{job.goal || job.command}</span>
                                <button class="v-btn v-btn-ghost v-btn-sm" type="button"
                                    disabled={!available || showPair || actionBusy || startingRun}
                                    onclick={() => void reuseJob(job)}>{t($locale, 'verifyRuntime.usePrevious')}</button>
                            </div>
                        {/if}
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
                                            disabled={actionBusy || runsUnavailable}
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
                        bind:value={feedbackByRun[feedbackKey(activeRun)]} disabled={actionBusy}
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
                            disabled={actionBusy || runsUnavailable}
                            onclick={() => void runAction('REQUEST_CHANGES')}
                        >
                            {t($locale, 'verifyRuntime.requestChangesBtn')}
                        </button>
                        <button
                            type="button"
                            class="v-btn v-btn-approve"
                            disabled={actionBusy || runsUnavailable}
                            onclick={() => void runAction('APPROVE')}
                        >
                            {t($locale, 'verifyRuntime.approveBtn')}
                        </button>
                    </div>
                </div>
            {/if}
        </div>
    {/if}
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
        container-type: inline-size;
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
    .pair-step, .pair-next { display: flex; align-items: center; gap: 9px; }
    .pair-next { flex-wrap: wrap; justify-content: space-between; }
    .pair-next a { text-decoration: none; }
    .pair-options { font-size: 12px; color: var(--muted); }
    .pair-options summary { overflow-wrap: anywhere; cursor: pointer; padding: 6px 0; }
    .pair-options[open] summary { margin-bottom: 6px; }
    .pair-field { min-width: 0; flex: 1 0 165px; display: flex; flex-direction: column; gap: 4px; font-size: 12px; color: var(--muted); }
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
    .pair-note { margin: 0; font-size: 12px; line-height: 1.55; color: var(--muted); overflow-wrap: anywhere; }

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
    .node-os-icon { display: inline-flex; align-items: center; color: var(--content); opacity: 0.85; }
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
    .run-title { min-width: 0; max-width: min(28vw, 220px); overflow: hidden; text-overflow: ellipsis; }
    .run-tab { flex: 0 0 auto; }
    .task-directory {
        display: flex;
        align-items: baseline;
        flex-wrap: wrap;
        gap: 4px 10px;
        font-size: 12px;
        line-height: 1.45;
        color: var(--muted);
    }
    .task-directory bdi {
        min-width: 0;
        color: var(--content);
        font: 12px/1.5 var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace);
        overflow-wrap: anywhere;
        user-select: text;
    }
    .jobs-grid:empty { display: none; }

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

        .pair-field { flex: auto; }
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
        :global(:root:not([data-appearance='light'])) .tone-success { background: rgba(16, 185, 129, 0.22); color: #6ee7b7; }
        :global(:root:not([data-appearance='light'])) .tone-warning { background: rgba(245, 158, 11, 0.24); color: #fcd34d; }
        :global(:root:not([data-appearance='light'])) .tone-accent { background: rgba(59, 130, 246, 0.26); color: #93c5fd; }
        :global(:root:not([data-appearance='light'])) .tone-danger { background: rgba(239, 68, 68, 0.24); color: #fca5a5; }
        :global(:root:not([data-appearance='light'])) .tone-neutral { background: rgba(129, 140, 248, 0.2); color: #c7d2fe; }
        :global(:root:not([data-appearance='light'])) .verified-banner { background: rgba(16, 185, 129, 0.18); color: #6ee7b7; border-color: rgba(52, 211, 153, 0.38); }
        :global(:root:not([data-appearance='light'])) .v-btn-danger-ghost { background: rgba(239, 68, 68, 0.14); color: #fca5a5; border-color: rgba(248, 113, 113, 0.45); }
    }
    .pair-card {
        display: grid;
        grid-template-columns: repeat(2, minmax(0, 1fr));
        align-items: stretch;
        gap: 14px 24px;
        padding: 18px;
        border-radius: var(--radius-panel);
        background: var(--surface);
        border: 1px solid var(--glass-rim);
    }
    .pair-card > * { min-width: 0; grid-column: 1 / -1; }
    .pair-card > .pair-form, .pair-card > .pair-destination {
        grid-column: auto;
        display: flex;
        flex-direction: column;
        align-items: stretch;
        gap: 12px;
    }
    .pair-form > button { margin-top: auto; align-self: flex-start; }
    .pair-destination {
        padding-inline-start: 24px;
        border-inline-start: 1px solid var(--hairline);
    }
    .pair-destination .pair-road {
        margin: 0;
        font-size: 13px;
        line-height: 1.55;
        overflow-wrap: anywhere;
    }
    .os-picker { border: 0; min-inline-size: 0; padding: 0; margin: 0; }
    .os-picker legend { padding: 0 0 6px; font-size: 12px; color: var(--muted); }
    .os-options {
        display: grid;
        grid-template-columns: repeat(3, minmax(0, 1fr));
        padding: 3px;
        gap: 3px;
        border-radius: 12px;
        background: var(--surface-subtle);
    }
    .os-options label {
        position: relative;
        display: flex;
        gap: 6px;
        align-items: center;
        justify-content: center;
        flex-wrap: wrap;
        padding: 5px;
        min-height: 32px;
        border-radius: 9px;
        font-weight: 550;
        color: var(--muted);
        font-size: 12.5px;
        cursor: pointer;
        box-sizing: border-box;
        border: 1px solid transparent;
    }
    .os-options label.chosen { background: var(--surface); color: var(--content); border-color: var(--glass-rim); box-shadow: var(--surface-shadow); }
    .os-options label:focus-within { outline: 2px solid var(--accent); outline-offset: 1px; }
    .os-options input { position: absolute; inset: 0; width: 100%; height: 100%; cursor: pointer; opacity: 0; margin: 0; }
    .option-fields { display: flex; flex-wrap: wrap; gap: 10px; }
    .pair-form .pair-field { flex-basis: auto; flex-grow: 0; }
    .pair-field select, .pair-field input { width: 100%; min-width: 0; box-sizing: border-box; }
    .pair-field select { padding-inline-end: 8px; cursor: pointer; }
    .pair-form .source-guidance { margin: -6px 0 0; }
    .pair-form .sensitive { padding-inline-start: 10px; border-inline-start: 3px solid var(--warning); color: var(--content); }
    .pair-step { color: var(--content); font-size: 14px; line-height: 1.35; }
    .pair-step span {
        flex: none;
        display: grid;
        place-items: center;
        width: 23px;
        height: 23px;
        font-size: 12px;
        border-radius: 50%;
        background: var(--accent-subtle);
        color: var(--content);
    }
    .pair-destination:not(.invited) .pair-step span { background: var(--surface-subtle); color: var(--muted); }
    .pair-list-title { font-size: 13px; padding-top: 12px; border-top: 1px solid var(--hairline); }
    .pair-name code { font-size: 11px; color: var(--muted); }
    .invite-next, .worker-invite {
        display: flex;
        flex-direction: column;
        align-items: stretch;
        border-radius: var(--radius-control);
        background: var(--surface-subtle);
        padding: 14px;
        gap: 10px;
        font-size: 13px;
    }
    .invite-next {
        justify-content: center;
        min-height: 76px;
        border: 1px dashed var(--dashed-border);
        color: var(--muted);
        line-height: 1.55;
        overflow-wrap: anywhere;
    }
    .invite-line { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; }
    .worker-code { font: 650 21px var(--font-code, monospace); letter-spacing: .12em; user-select: all; }
    .pair-address { user-select: all; font-size: 13px; overflow-wrap: anywhere; }
    .code-clock { color: var(--muted); font-variant-numeric: tabular-nums; font-size: 12px; }
    .invite-line button, .code-clock { margin-inline-start: auto; }
    .worker-pin { display: grid; gap: 4px; border-top: 1px solid var(--hairline); padding-top: 8px; }
    .worker-pin code { font-size: 12px; font-variant-ligatures: none; overflow-wrap: anywhere; user-select: all; line-height: 1.45; }
    .verify-workbench .v-btn { min-height: 36px; height: auto; line-height: 1.35; padding-block: 6px; white-space: normal; }
    .verify-title-group { flex: 1 1 290px; min-width: 0; }
    .verify-title-row { flex-wrap: wrap; }
    .verify-header-actions { flex-wrap: wrap; }
    .pair-output code { overflow-wrap: anywhere; white-space: pre-wrap; }
    @container (max-width: 720px) {
        .pair-card { grid-template-columns: minmax(0, 1fr); padding: 14px; gap: 14px; }
        .pair-card > .pair-form, .pair-card > .pair-destination { gap: 10px; }
        .pair-destination { padding-inline-start: 0; border-inline-start: 0; border-top: 1px solid var(--hairline); padding-top: 14px; }
        .pair-form > button { align-self: stretch; }
        .verify-title-group { flex-basis: auto; }
        .invite-next { min-height: 0; }
        .os-options label { min-height: 44px; font-size: 12px; gap: 3px; padding-inline: 2px; }
        .verify-workbench .v-btn { min-height: 44px; }
    }
    @media (prefers-reduced-motion: no-preference) {
        .os-options label { transition: background 140ms ease, box-shadow 140ms ease; }
        .worker-invite, .invite-next { animation: invite-reveal 150ms ease-out; }
        @keyframes invite-reveal { from { opacity: .6; transform: translateY(3px); } }
    }
    .step-line, .task-types { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
    .step-line, .nodes-strip { padding-bottom: 12px; border-bottom: 1px solid var(--glass-rim); }
    .nodes-launch-bar strong { font-size: 13px; }
    .nodes-launch-bar .node-pills { width: 100%; flex-wrap: wrap; }
    .node-pills .node-chip { border-radius: 10px; height: auto; flex-wrap: wrap; padding: 10px; max-width: 100%; overflow-wrap: anywhere; }
    .nodes-launch-bar textarea.command-input { font: inherit; font-size: 13px; resize: vertical; min-height: 58px; padding: 10px; flex: none; }
    .nodes-launch-bar .command-input { width: 100%; box-sizing: border-box; min-height: 38px; }
    .task-fields { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
    .task-field { min-width: 0; display: grid; gap: 6px; }
    .task-field > span, .launch-note, .reuse-row { font-size: 12.5px; color: var(--muted); }
    .task-field > span { display: flex; align-items: end; justify-content: space-between; gap: 8px; }
    .task-field small { font-variant-numeric: tabular-nums; white-space: nowrap; font-size: 12px; }
    .task-fields .command-input { height: auto; width: 100%; line-height: 1.5; }
    .task-fields .command-input[aria-invalid="true"] { border-color: var(--danger); }
    .launch-note.invalid { color: var(--danger); }
    .launch-row { display: flex; gap: 10px 14px; justify-content: space-between; flex-wrap: wrap; overflow-wrap: anywhere; }
    .launch-note { line-height: 1.5; }
    .launch-row > .launch-note { flex: 1 1 170px; }
    .verify-header .verify-header-actions button:only-child { grid-column: 1 / -1; }
    .results-header { font-size: 14px; margin: 4px 0 0; line-height: 1.45; scroll-margin-top: 80px; }
    .reuse-row { display: flex; align-items: center; gap: 12px; padding: 8px 0; }
    .reuse-row span { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .node-pills .node-chip { text-align: start; justify-content: flex-start; }
    .node-pills .node-slots { width: 100%; font-size: 12px; line-height: 1.5; }
    .pair-field select { appearance: auto; }
    .nodes-launch-bar { scroll-margin-top: 76px; }
    @container (max-width: 620px) {
        .task-fields { grid-template-columns: minmax(0, 1fr); }
        .nodes-launch-bar .launch-row { align-items: stretch; }
        .launch-row > .launch-note { flex-basis: auto; }
        .launch-row button, .node-pills .node-chip { width: 100%; }
        .task-types { width: 100%; }
        .task-types button { flex: 1; }
        .pair-form .pair-field select { font-size: 14px; }
    }
</style>
