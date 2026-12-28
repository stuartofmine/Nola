<script lang="ts">
    import { onMount, tick, untrack } from 'svelte';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import { parseVerifyAssignment } from '../lib/v2Chat';
    import VerifyAssignmentDetails from './VerifyAssignmentDetails.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { api, apiResponse, apiErrorFromPayload, ApiError, errorMessage } from '../lib/api';
    import { isRelayTransportActive } from '../lib/relayTransport';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { locale, t } from '../lib/i18n';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';
    import { verifyNodes, refreshVerifyNodes, watchVerifyNodes, verifyOsName as osDisplay, verifyCapabilityName,
        type WorkerPairing as Pairing, type VerifyNode } from '../lib/verifyNodes';
    import { createComputerInvite, issueLanCode, readPairings, relayInvitePhase, relaySnapshot, supportsWorkerModel, type RelayStatus } from '../lib/connectionPairing';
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
        waiting_for_coordinator?: boolean;
        assignment?: unknown;
        verify_check_number?: number;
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
        initialShowPair = false,
    }: {
        conversationId?: string;
        repoRoot?: string;
        initialShowPair?: boolean;
    } = $props();

    const location = workspacePageLocation();
    const canMintRelayWorker = $derived.by(() => {
        if (typeof window === 'undefined' || isRelayTransportActive()) return false;
        const h = window.location.hostname.toLowerCase();
        return h === '127.0.0.1' || h === 'localhost' || h === '::1' || h === '[::1]';
    });
    $effect(() => {
        if (!canMintRelayWorker && pairMode === 'relay') pairMode = 'lan';
    });
    let loading = $state(false);
    let resultsHeader = $state<HTMLElement>();
    let errorBanner = $state('');
    const hostInfo = $derived($verifyNodes.host);
    const nodes = $derived($verifyNodes.nodes);
    let runs = $state.raw<VerifyRunEntry[]>([]);
    let runsUnavailable = $state(false);
    let runsLoaded = $state(false);
    let runPoll: VisiblePoll | undefined;
    const linkedRun = untrack(() => location.read().searchParams.get('run') ?? '');
    let selectedRunId = $state(linkedRun);
    let runTabs = $state<HTMLDivElement>();
    $effect(() => {
        const tabs = runTabs;
        if (!tabs || !selectedRunId || !location.active()) return;
        // Only scroll the horizontal selector. Polling must never pull the workbench
        // away from the user's current reading position.
        const reveal = () => {
            const tab = tabs.querySelector<HTMLElement>('.run-tab.active');
            if (!tab) return;
            const bounds = tabs.getBoundingClientRect(), item = tab.getBoundingClientRect();
            if (item.left < bounds.left) tabs.scrollLeft += item.left - bounds.left;
            else if (item.right > bounds.right) tabs.scrollLeft += item.right - bounds.right;
        };
        reveal();
        const resize = new ResizeObserver(reveal);
        resize.observe(tabs);
        return () => resize.disconnect();
    });

    // Pairing drawer state
    let showPair = $state(false);
    let pairMode = $state<'lan' | 'relay'>('lan');
    let relayPair = $state<{
        scope: string; id: string; room: string; relays: string[]; command: string;
        phase: ReturnType<typeof relayInvitePhase> | 'bound' | 'ended';
    } | null>(null);
    let relayCopied = $state(false);
    let pairNodeId = $state('');
    let pairOs = $state<'windows' | 'linux' | 'macos'>('macos');
    let pairCap = $state('default');
    let modelSource = $state<'host' | 'worker' | 'delegated'>('host');
    const unsupportedModel = $derived(!supportsWorkerModel(pairMode, modelSource));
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
        return verifyCapabilityName(cap, $locale);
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


    async function mintRelayWorker() {
        if (pairMode !== 'relay' || unsupportedModel || !nodeName || nameInUse || minting || !showPair || !location.active()) return;
        minting = true;
        errorBanner = '';
        relayCopied = false;
        try {
            const requestedScope = scope;
            const status = relaySnapshot(await api<RelayStatus>('/api/relay/status', { cache: 'no-store' }));
            if (disposed || !location.active() || !showPair || requestedScope !== scope || nameInUse) return;
            if (status.paired_devices.some(d => d.bound && d.worker_node_id === nodeName)) {
                errorBanner = t($locale, 'verifyRuntime.nameInUse');
                return;
            }
            const invite = await createComputerInvite(api, status.room_id, {
                network: 'relay', os: pairOs, name: nodeName, cap: pairCap, source: modelSource,
            });
            if (disposed || !showPair) return;
            if (!pairNodeId.trim()) { pairedName = invite.target.name; pairNodeId = pairedName; }
            relayPair = { scope: requestedScope, command: invite.command, id: invite.id, room: status.room_id,
                relays: status.relays, phase: 'starting' };
        } catch {
            errorBanner = t($locale, 'settings.relay.actionFailed');
        } finally {
            minting = false;
        }
    }

    $effect(() => {
        const invite = relayPair;
        if (!invite?.command || !showPair || pairMode !== 'relay' || scope !== invite.scope || !location.active()) return;
        invite.phase = 'starting';
        const poll = pollWhileVisible({
            read: signal => api<RelayStatus>('/api/relay/status', { cache: 'no-store', signal }).then(relaySnapshot),
            update(status) {
                const row = status.room_id === invite.room && status.paired_devices.find(device =>
                    device.role === 'worker' && device.device_id === invite.id && device.exp_sec * 1000 > Date.now());
                if (!row || row.bound || invite.relays.length !== status.relays.length ||
                    invite.relays.some((url, index) => url !== status.relays[index])) {
                    invite.command = '';
                    invite.phase = row && row.bound ? 'bound' : 'ended';
                    if (row && row.bound) void refreshVerifyNodes(true);
                    return;
                }
                invite.phase = relayInvitePhase(status, row);
            },
            failed() { invite.phase = 'offline'; },
            interval: () => 3500,
        });
        return () => poll.stop();
    });

    async function copyRelayCmd(cmd: string) {
        if (await copyTextToClipboard(cmd)) {
            relayCopied = true;
            setTimeout(() => { relayCopied = false; }, 2000);
        } else {
            errorBanner = t($locale, 'diagnostics.copyFailed');
        }
    }

    const selectedEntry = $derived.by(() => {
        if (!runs.length) return null;
        return runs.find(r => r.run.run_id === selectedRunId) ?? null;
    });
    // The manual form selects a capability group. It cannot preserve a
    // coordinator's role, Bot or pinned device, even on a second dispatch.
    const assignedRun = $derived(selectedEntry?.jobs.some(job => job.epoch === selectedEntry?.run.epoch && job.assignment != null) ?? false);
    // A task link opens the receipt even when a project is attached. Starting
    // a separate project check is optional. Toggling it preserves the draft.
    let composeFor = $state('');
    const viewingReceipt = $derived(assignedRun && composeFor !== selectedRunId);
    const showTaskForm = $derived(!showPair && !viewingReceipt && (runsLoaded || runsUnavailable)
        && (!linkedRun || !!selectedEntry || runsUnavailable));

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
        if (retryId && (retryId !== run?.run_id || assignedRun)) return false;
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
        if (missingInput || state !== entry() || (retryId && assignedRun)) {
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
    function hasTaskInput(job: VerifyJob) {
        if (job.access !== 'read_only') return false;
        return job.mode === 'agent_loop' ? !!job.goal?.trim() && (job.assignment != null || !!job.touch_paths?.length) : !!job.command?.trim();
    }

    async function reuseJob(job: VerifyJob) {
        if (assignedRun || !hasTaskInput(job) || actionBusy || startingRun || !location.active()) return;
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
        if (disposed || assignedRun || !location.active() || !selectedEntry?.jobs.some(row => row.job_id === job.job_id)) return;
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

    function awaitingClaim(phase: string, jobs: VerifyJob[]): boolean {
        return phase === 'VERIFYING' && jobs.length > 0 && jobs.every(job => job.status === 'queued');
    }

    function runLabel(entry: VerifyRunEntry): string {
        const current = entry.jobs.filter(job => job.epoch === entry.run.epoch);
        if (entry.run.phase === 'CODING' && !current.length) return t($locale, 'verifyRuntime.notDispatched');
        if (awaitingClaim(entry.run.phase, current)) {
            return t($locale, 'verifyRuntime.awaitingClaim');
        }
        if (entry.run.phase === 'CODING' && current.length && current.every(job =>
            job.mode === 'agent_loop' && job.access === 'read_only' && job.status === 'completed')) {
            return t($locale, entry.run.snapshot_oid ? 'verifyRuntime.reviewDone' : 'verifyRuntime.job.completed');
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

    function jobStatusLabel({ status, waiting_for_coordinator }: VerifyJob): string {
        if (status === 'running' && waiting_for_coordinator === true) return t($locale, 'verifyRuntime.waitingForCoordinator');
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
            read: signal => readPairings(api, signal),
            update(rows) {
                pairingsLoaded = true;
                pairingsUnavailable = false;
                if (confirming && rows.find(row => row.token_id === confirming)?.bound
                    !== pairings.find(row => row.token_id === confirming)?.bound) confirming = '';
                pairings = rows;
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
            relayPair = null;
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
        if (pairMode !== 'lan' || !nodeName || nameInUse || minting || !showPair || !pairingsLoaded || pairingsUnavailable || !location.active()) return;
        pairPoll?.cancel();
        minting = true;
        errorBanner = '';
        try {
            if (!pairNodeId.trim()) { pairedName = nodeName; pairNodeId = nodeName; }
            const requestedScope = scope;
            const revision = ++pairRevision;
            const {entry, address: host, pin, deadline, code} = await issueLanCode(api, {
                node_id: nodeName, os: pairOs, model_source: modelSource, allowed_caps: [pairCap.trim() || 'default'],
            });
            if (!showPair || revision !== pairRevision || requestedScope !== scope) return;
            pairings = [entry, ...pairings.filter(row => row.token_id !== paired?.id && row.token_id !== entry.token_id)];
            remaining = Math.ceil((deadline - Date.now()) / 1000);
            paired = {id: entry.token_id, host, scope: requestedScope, pin, deadline};
            codeEnded = false;
            justPaired = '';
            pairCode = code;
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
        const folder = entry.run.snapshot_oid && folderOf(entry.run)?.split(/[/\\]/).filter(Boolean).at(-1);
        return [folder, parseVerifyAssignment(job?.assignment)?.name || job?.command || job?.goal].filter(Boolean).join(' · ') || entry.run.run_id.slice(0, 11);
    }

    async function runAction(action: 'APPROVE' | 'REQUEST_CHANGES' | 'CANCEL') {
        const entry = selectedEntry;
        const run = entry?.run;
        const cancel = action === 'CANCEL';
        if (!entry || !run || (!cancel && !run.snapshot_oid) || actionBusy || startingRun || runsUnavailable || !location.active()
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
                    ...(run.snapshot_oid ? [{label: t($locale, 'verifyRuntime.taskFolder'), value: folderOf(run)}] : []),
                    {label: t($locale, 'verifyRuntime.epoch', {epoch: run.epoch}),
                        value: run.snapshot_oid ? t($locale, 'verifyRuntime.snapshot', {oid: run.snapshot_oid}) : runName(entry)},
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
        if ((!conversationId || initialShowPair) && !showPair) togglePairing();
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
                    const focusLinkedRun = !runsLoaded && !!linkedRun;
                    runsLoaded = true;
                    runsUnavailable = false;
                    const key = JSON.stringify(result.runs);
                    if (key === last) return;
                    last = key;
                    runs = result.runs;
                    if ((!linkedRun || selectedRunId !== linkedRun) && !runs.some(entry => entry.run.run_id === selectedRunId)) {
                        selectedRunId = runs[0]?.run.run_id ?? '';
                    }
                    if (focusLinkedRun) void tick().then(() => {
                        if (disposed || !location.active() || conversationId !== owner) return;
                        resultsHeader?.focus({ preventScroll: true });
                        // In receipt view there is no form to skip. Keep the
                        // device heading and the actions visible as well.
                        const top = viewingReceipt ? resultsHeader?.closest('.verify-workbench') : resultsHeader;
                        top?.scrollIntoView({ block: 'start' });
                    });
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
            {#if showPair || !conversationId || showTaskForm}
                <p class="verify-subtitle">{t($locale, showPair && pairMode === 'relay'
                    ? 'settings.connections.share.worker.requireCLI' : showPair || !conversationId ? 'verifyRuntime.setupIntro' : 'verifyRuntime.subtitle')}</p>
            {/if}
        </div>
        <div class="verify-header-actions">
            {#if conversationId}
                {#if !showPair && assignedRun && (repoRoot || goal || files || verifyCommand)}
                    <button type="button" class="v-btn v-btn-ghost show-project-check"
                        aria-expanded={showTaskForm}
                        onclick={() => (composeFor = viewingReceipt ? selectedRunId : '')}>
                        {t($locale, viewingReceipt ? 'verifyRuntime.newTask' : 'verifyRuntime.results')}
                    </button>
                {/if}
                <button type="button" class="v-btn" class:v-btn-primary={available === showPair} class:v-btn-ghost={available !== showPair}
                    aria-expanded={showPair} disabled={minting} onclick={togglePairing}>
                    {t($locale, !showPair ? 'verifyRuntime.pairWorker' : available && !viewingReceipt ? 'verifyRuntime.toDispatch' : 'verifyRuntime.closePair')}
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
                <fieldset class="os-picker pair-mode-picker" disabled={minting}>
                    <legend>{t($locale, 'settings.relay.connectionMode')}</legend>
                    <div class="os-options">
                        <label class:chosen={pairMode === 'lan'}>
                            <input type="radio" value="lan" bind:group={pairMode} />
                            {t($locale, 'settings.relay.modeLan')}
                        </label>
                        {#if canMintRelayWorker}
                            <label class:chosen={pairMode === 'relay'}>
                                <input type="radio" value="relay" bind:group={pairMode} />
                                {t($locale, 'settings.relay.modeRelay')}
                            </label>
                        {/if}
                    </div>
                </fieldset>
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
                    <select class="model-source" disabled={minting} aria-invalid={unsupportedModel} bind:value={modelSource}>
                        <option value="host">{t($locale, 'verifyRuntime.hostModel')}</option>
                        <option value="worker">{t($locale, 'verifyRuntime.workerModel')}</option>
                        <option value="delegated" disabled={!supportsWorkerModel(pairMode, 'delegated')}>
                            {pairMode === 'relay' ? t($locale, 'verifyRuntime.lanModelOnly', {model: t($locale, 'verifyRuntime.delegatedModel')})
                                : t($locale, 'verifyRuntime.delegatedModel')}
                        </option>
                    </select>
                </label>
                <p class="pair-guidance source-guidance" class:sensitive={modelSource === 'delegated'} role="status">
                    {t($locale, unsupportedModel ? 'verifyRuntime.relayModelChoice'
                        : modelSource === 'worker' && pairOs === 'windows' ? 'verifyRuntime.workerNoteWindows'
                        : 'verifyRuntime.' + modelSource + 'Note')}
                </p>
                {#if pairOs === 'windows'}<p class="pair-note">{t($locale, 'verifyRuntime.sandboxNote')}</p>{/if}
                <details class="pair-options">
                    <summary class="disclosure-toggle">{t($locale, 'verifyRuntime.deviceOptions')} · {nodeName} · {capabilityName(pairCap)}</summary>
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
                {#if pairMode === 'relay'}
                    <button type="button" class="v-btn v-btn-primary" disabled={minting || nameInUse || unsupportedModel}
                        onclick={() => void mintRelayWorker()}>
                        {t($locale, minting ? 'remote.loading' : relayPair ? 'settings.relay.reissueWorker' : 'settings.relay.pairWorker')}
                    </button>
                {:else}
                    <button type="button" class="v-btn v-btn-primary" disabled={minting || !pairingsLoaded || pairingsUnavailable || nameInUse || !hostInfo}
                        onclick={() => void mintWorkerToken()}>
                        {t($locale, minting ? 'remote.loading' : paired ? 'verifyRuntime.newPairCode' : 'verifyRuntime.mintToken')}
                    </button>
                {/if}
            </div>
            {#if !unsupportedModel}
            <div class="pair-destination" class:invited={pairMode === 'relay' ? !!(relayPair && relayPair.scope === scope) : !!pairCommand}>
                <strong class="pair-step">
                    <span>2</span>{t($locale, 'verifyRuntime.finishThere', {os: osDisplay(pairOs)})}
                </strong>
                {#if pairMode === 'relay'}
                    {@const relayMatches = relayPair && relayPair.scope === scope}
                    {@const prepStep2Key = modelSource === 'worker'
                        ? (pairOs === 'windows' ? 'settings.relay.workerPrep2WorkerWin' : 'settings.relay.workerPrep2WorkerUnix')
                        : 'settings.relay.workerPrep2Host'}
                    {#if relayMatches && relayPair && relayPair.phase !== 'ready'}
                        <div class="relay-waiting-box" role="status" data-testid="relay-worker-status">
                            {#if relayPair.phase === 'starting'}
                                {t($locale, 'settings.connections.share.mobile.relayStarting')}
                            {:else if relayPair.phase === 'bound'}
                                {t($locale, 'verifyRuntime.pairComplete', {name: nodeName})}
                            {:else if relayPair.phase === 'ended'}
                                {t($locale, 'settings.connections.share.expired')}
                            {:else}
                                {t($locale, 'settings.connections.share.relay')} · {t($locale, 'settings.relay.offline')}
                            {/if}
                        </div>
                    {:else if relayMatches && relayPair}
                        {@const cmd = relayPair.command}
                        <div class="relay-cmd-card">
                            <div class="relay-cmd-header">
                                <strong>{pairOs === 'windows' ? t($locale, 'settings.relay.shellPowerShell') : t($locale, 'settings.relay.shellTerminal', { os: osDisplay(pairOs) })}</strong>
                                <button type="button" class="v-btn v-btn-primary v-btn-sm" onclick={() => void copyRelayCmd(cmd)}>
                                    {relayCopied ? t($locale, 'settings.relay.copied') : t($locale, 'settings.relay.copyCmd')}
                                </button>
                            </div>
                            <details class="pair-options">
                                <summary class="disclosure-toggle">{t($locale, 'settings.connections.share.worker.showCommand')}</summary>
                                <div class="pair-output"><code>{cmd}</code></div>
                            </details>
                        </div>
                        <div class="relay-steps">
                            <p>{pairOs === 'windows' ? t($locale, 'settings.relay.workerRunStep1Win') : t($locale, 'settings.relay.workerRunStep1Unix', { os: osDisplay(pairOs) })}</p>
                            <p>{t($locale, 'settings.relay.workerRunStep2')}</p>
                            <p>{t($locale, 'settings.relay.workerRunStep3')}</p>
                            {#if modelSource === 'worker'}
                                <p>{t($locale, prepStep2Key)}</p>
                            {/if}
                        </div>
                    {:else}
                        <div class="relay-waiting-box" role="status">
                            <p class="relay-waiting-title">
                                {relayPair ? t($locale, 'settings.relay.optionsChanged') : t($locale, 'settings.relay.workerWaitingTitle')}
                            </p>
                            <div class="relay-steps">
                                <p>{t($locale, 'settings.relay.workerPrep1', { os: osDisplay(pairOs) })}</p>
                                <p>{t($locale, prepStep2Key)}</p>
                            </div>
                        </div>
                    {/if}
                {:else}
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
                        <summary class="disclosure-toggle">CLI</summary>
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
                {/if}
            </div>
            {/if}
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
    {#if showTaskForm && hostInfo && !available && !goal && !files && !verifyCommand}
        <div class="verify-empty" role="status">{t($locale, 'verifyRuntime.noNodes')}</div>
    {:else if showTaskForm && (hostInfo || goal || files || verifyCommand)}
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
    {:else if linkedRun && !selectedEntry && runs.length}
        <div class="verify-empty" role="status">
            {t($locale, 'verifyRuntime.missingRun')}
            <button type="button" class="v-btn v-btn-ghost" onclick={() => (selectedRunId = runs[0].run.run_id)}>
                {t($locale, 'verifyRuntime.history')}
            </button>
        </div>
    {:else if selectedEntry}
        {@const activeRun = selectedEntry.run}
        {@const approvedRecord = selectedEntry.approvals.find(a => a.action === 'APPROVE' && a.verified_ref
            && a.epoch === activeRun.epoch && a.expected_oid === activeRun.snapshot_oid)}
        {@const jobs = selectedEntry.jobs.filter(j => j.epoch === activeRun.epoch)}
        {@const singleQueuedAssignment = assignedRun && jobs.length === 1 && awaitingClaim(activeRun.phase, jobs)}
        {#if runs.length > 1}
        <div class="runs-tabs" bind:this={runTabs} role="group" aria-label={t($locale, 'verifyRuntime.history')}>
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
            {#if activeRun.snapshot_oid}
                <div class="task-directory">
                    <span>{t($locale, 'verifyRuntime.taskFolder')}</span>
                    <bdi dir="ltr">{folderOf(activeRun)}</bdi>
                </div>
            {:else if assignedRun}
                <div class="launch-note no-snapshot">{t($locale, 'verifyRuntime.assignmentNoFiles')}</div>
            {/if}
            <div class="run-meta-bar">
                <div class="run-meta-pills">
                    {#if !singleQueuedAssignment || runs.length === 1}
                        <span class="phase-pill {phaseTone(activeRun.phase)}">{runLabel(selectedEntry)}</span>
                    {/if}
                    <span class="meta-chip">{t($locale, 'verifyRuntime.epoch', { epoch: activeRun.epoch })}</span>
                    {#if activeRun.snapshot_oid}
                        <code class="meta-chip">{t($locale, 'verifyRuntime.snapshot', { oid: activeRun.snapshot_oid.slice(0, 8) })}</code>
                    {/if}
                </div>
                {#if activeRun.phase === 'FAILED' || activeRun.phase === 'CODING'}
                    {#if assignedRun}
                        <button type="button" class="v-btn v-btn-ghost verify-back"
                            onclick={() => navigateWorkspace('/chat?conversation=' + encodeURIComponent(activeRun.conversation_id))}>
                            {t($locale, 'verifyRuntime.backToConversation')}
                        </button>
                    {:else}
                        <button type="button" class="v-btn v-btn-primary verify-retry"
                            disabled={actionBusy || !ready}
                            onclick={() => void startVerifyRun(activeRun.run_id)}>
                            {t($locale, jobs.length ? 'verifyRuntime.recheck' : 'verifyRuntime.checkSaved')}
                        </button>
                    {/if}
                {:else if activeRun.phase === 'VERIFYING'}
                    <button type="button" class="v-btn v-btn-danger-ghost" disabled={actionBusy || runsUnavailable} onclick={() => void runAction('CANCEL')}>
                        {t($locale, 'verifyRuntime.cancelRun')}
                    </button>
                {/if}
            </div>

            {#if activeRun.phase === 'FAILED' || activeRun.phase === 'CODING'}
                <div class="launch-note">{t($locale, assignedRun ? 'verifyRuntime.assignmentRetry' : 'verifyRuntime.snapshotRetry')}</div>
            {:else if jobs.some(job => job.status === 'running' && job.waiting_for_coordinator)}
                <div class="launch-note coordinator-hint" role="status">{t($locale, 'verifyRuntime.coordinatorHint')}</div>
            {/if}

            <!-- Per-Node Job Grid -->
            <div class="jobs-grid">
                {#each jobs as job (job.job_id)}
                    {@const assignment = parseVerifyAssignment(job.assignment)}
                    <article class="job-card">
                        <div class="job-head">
                            <div class="job-title">
                                {#if assignment?.name}<strong class="job-assignee"><bdi>{assignment.name}</bdi></strong>{/if}
                                <span class="job-os os-{job.target_os.toLowerCase()}">{osDisplay(job.target_os, $locale)}</span>
                                <span class="job-cap">{capabilityName(job.target_cap)}</span>
                                <span class="job-mode" class:mode-fixer={job.mode === 'agent_loop'}>
                                    {!activeRun.snapshot_oid && assignment ? t($locale, 'verifyRuntime.modelsOnly') : job.mode === 'agent_loop'
                                        ? t($locale, job.access === 'read_only' ? 'verifyRuntime.modelCheck' : 'verifyRuntime.modeFixer')
                                        : t($locale, 'verifyRuntime.modeDeterministic')}
                                </span>
                            </div>
                            {#if !singleQueuedAssignment}
                                <div class="job-status-group">
                                    {#if job.exit_code !== null && job.exit_code !== undefined}
                                        <span class="meta-chip">{t($locale, 'verifyRuntime.exitCode', { code: job.exit_code })}</span>
                                    {/if}
                                    <span class="phase-pill {jobTone(job.status)}">{jobStatusLabel(job)}</span>
                                </div>
                            {/if}
                        </div>

                        {#if assignment || job.claimed_by_node_id || job.model_source}
                            <div class="job-identity">
                                <VerifyAssignmentDetails {assignment} checkNumber={job.verify_check_number}
                                    claimedByNodeId={job.claimed_by_node_id} modelSource={job.model_source} />
                            </div>
                        {/if}
                        {#if hasTaskInput(job)}
                            <div class="reuse-row" class:assigned={assignedRun}>
                                <span title={job.goal || job.command}>{job.goal || job.command}</span>
                                {#if !assignedRun}
                                    <button class="v-btn v-btn-ghost v-btn-sm" type="button"
                                        disabled={!available || showPair || actionBusy || startingRun}
                                        onclick={() => void reuseJob(job)}>{t($locale, 'verifyRuntime.usePrevious')}</button>
                                {/if}
                            </div>
                        {/if}
                        {#if job.summary && !(job.status === 'running' && job.summary === job.status)}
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
            {:else if activeRun.snapshot_oid && activeRun.phase === 'AWAITING_APPROVAL'}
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
        font-size: 1.125rem;
        font-weight: 600;
        letter-spacing: -0.01em;
        color: var(--content);
    }
    .verify-icon {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 28px;
        height: 28px;
        border-radius: 8px;
        background: var(--group-bg);
        color: var(--content);
    }
    .verify-subtitle { margin: 0; font-size: var(--text-body, 0.9375rem); color: var(--content); line-height: 1.55; }
    .verify-header-actions { display: flex; align-items: center; gap: 8px; }

    .verify-alert {
        padding: 12px 14px;
        border-radius: var(--radius-control, 10px);
        font-size: var(--text-body, 0.9375rem);
        background: var(--danger-bg, rgba(239, 68, 68, 0.1));
        border: 1px solid var(--danger-border, rgba(239, 68, 68, 0.28));
        color: var(--danger, #b91c1c);
    }

    .pair-step, .pair-next { display: flex; align-items: center; gap: 9px; }
    .pair-next { flex-wrap: wrap; justify-content: space-between; }
    .pair-next a { text-decoration: none; }
    .pair-options { font-size: var(--text-body, 0.9375rem); color: var(--content); }
    .pair-options summary {
        display: flex; align-items: center; justify-content: space-between; width: 100%;
        box-sizing: border-box; overflow-wrap: anywhere; cursor: pointer; user-select: none;
        padding: 10px 14px; border-radius: 10px;
        border: 1px solid var(--hairline);
        background: color-mix(in srgb, var(--content) 3%, transparent);
        font-weight: 550;
    }
    .pair-options summary:hover { background: color-mix(in srgb, var(--content) 6%, transparent); }
    .pair-options[open] summary { margin-bottom: 10px; }
    .pair-guidance {
        margin: 0; font-size: var(--text-body, 0.9375rem); line-height: 1.6; color: var(--content);
        padding: 11px 14px; border-radius: 10px;
        background: color-mix(in srgb, var(--content) 4%, transparent);
        overflow-wrap: anywhere;
    }
    .pair-guidance.sensitive {
        color: color-mix(in srgb, var(--warning) 70%, var(--content));
        background: color-mix(in srgb, var(--warning) 9%, transparent);
    }
    .pair-mode-picker .os-options { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .relay-cmd-card { display: grid; gap: 10px; }
    .relay-cmd-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: var(--text-body, 0.9375rem); color: var(--content); }
    .relay-steps { display: grid; gap: 8px; font-size: var(--text-body, 0.9375rem); line-height: 1.6; color: var(--content); }
    .relay-steps p { margin: 0; overflow-wrap: anywhere; }
    .relay-waiting-box { display: grid; gap: 10px; }
    .relay-waiting-title { margin: 0; font-size: var(--text-prose, 0.96875rem); font-weight: 600; color: var(--content); }
    .pair-field { min-width: 0; flex: 1 0 165px; display: flex; flex-direction: column; gap: 6px; font-size: 0.90625rem; font-weight: 550; color: var(--content); }
    .pair-field input, .pair-field select, .command-input, .feedback-input {
        height: 40px;
        padding: 0 12px;
        border-radius: var(--field-radius);
        border: 1px solid var(--input-border);
        background: var(--input-bg);
        color: var(--content);
        font-size: var(--text-body, 0.9375rem);
    }
    .pair-field input::placeholder,
    .command-input::placeholder,
    .feedback-input::placeholder {
        color: var(--muted);
    }
    .pair-access { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; font-size: 0.90625rem; }
    .pair-access span:first-child { flex: 1; min-width: 120px; overflow-wrap: anywhere; }
    .pair-output {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        padding: 12px 14px;
        border-radius: 10px;
        background: var(--surface);
        border: 1px solid var(--hairline);
    }
    .pair-output code {
        font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace);
        font-size: 0.875rem;
        line-height: 1.55;
        color: var(--content);
        overflow-x: auto;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
    }
    .pair-note { margin: 0; font-size: 0.875rem; line-height: 1.55; color: var(--muted); overflow-wrap: anywhere; }

    .nodes-launch-bar {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding: 12px 14px;
        border-radius: var(--panel-radius);
        background: var(--group-bg);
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
        background: var(--control-bg);
        box-shadow: none;
        color: var(--content);
        font-size: 12px;
        cursor: pointer;
        transition: border-color 0.15s ease, background 0.15s ease, box-shadow 0.15s ease;
    }
    .node-chip.selected {
        border-color: color-mix(in srgb, var(--content) 52%, transparent);
        background: var(--row-selected);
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
        border-color: color-mix(in srgb, var(--warning) 32%, transparent);
        background: color-mix(in srgb, var(--warning) 10%, transparent);
        color: var(--warning);
    }
    .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--muted); }
    .dot.dot-online { background: var(--success); box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 14%, transparent); }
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
        border-color: color-mix(in srgb, var(--content) 52%, transparent);
        background: var(--row-selected);
    }
    .run-title { min-width: 0; max-width: min(28vw, 220px); overflow: hidden; text-overflow: ellipsis; }
    .run-tab { flex: 0 0 auto; max-width: 100%; }
    .run-tab .phase-pill { max-width: 70%; white-space: normal; overflow-wrap: anywhere; }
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
        border-radius: var(--panel-radius);
        background: var(--group-bg);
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
    .tone-success { background: color-mix(in srgb, var(--success) 12%, transparent); color: var(--success); }
    .tone-warning { background: color-mix(in srgb, var(--warning) 12%, transparent); color: var(--warning); }
    .tone-accent { background: color-mix(in srgb, var(--info) 10%, transparent); color: color-mix(in srgb, var(--info) 75%, var(--content)); }
    .tone-danger { background: var(--danger-bg); color: var(--danger-button-text); }
    .tone-neutral { background: var(--row-selected); color: var(--content); }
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
        background: var(--input-bg);
        min-width: 0;
    }
    .job-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
    .job-title, .job-status-group { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; min-width: 0; overflow-wrap: anywhere; }
    .job-assignee { max-width: 100%; font-size: 15px; color: var(--content); }
    .job-identity { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 12px; }
    .job-os { font-size: 13.5px; font-weight: 600; color: var(--content); }
    .job-cap, .job-mode {
        font-size: 11px;
        padding: 2px 7px;
        border-radius: 6px;
        background: var(--surface-subtle);
        border: 1px solid var(--hairline);
        color: var(--muted);
    }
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
        background: color-mix(in srgb, var(--success) 9%, transparent);
        border: 1px solid color-mix(in srgb, var(--success) 25%, transparent);
        color: color-mix(in srgb, var(--success) 78%, var(--content));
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
        height: 38px;
        padding: 0 16px;
        border-radius: 9px;
        font-size: 0.90625rem;
        font-weight: 550;
        cursor: pointer;
        border: 1px solid transparent;
        -webkit-tap-highlight-color: transparent;
        transition: transform 0.12s ease, opacity 0.15s ease, background 0.15s ease, border-color 0.15s ease;
    }
    .v-btn:active:not(:disabled) { transform: scale(0.975); }
    .v-btn:disabled { opacity: 0.45; cursor: not-allowed; }
    .v-btn-sm { height: 32px; padding: 0 12px; font-size: 0.84375rem; }
    .v-btn-primary {
        background: var(--btn-primary-fill);
        color: var(--btn-primary-fg);
        border-color: var(--btn-primary-border);
    }
    .v-btn-primary:not(:disabled):hover {
        background: var(--primary-hover-bg);
        color: var(--btn-primary-fg);
        border-color: var(--btn-primary-hover-border);
    }
    .v-btn-approve { background: var(--success); color: var(--canvas); }
    .v-btn-approve:not(:disabled):hover { background: color-mix(in srgb, var(--success) 88%, var(--content)); color: var(--canvas); }
    .v-btn-ghost { background: var(--control-bg); border-color: var(--control-border); color: var(--content); }
    .v-btn-ghost:hover:not(:disabled) { background: var(--control-hover-bg); border-color: var(--control-hover-border); }
    .v-btn-danger-ghost { background: transparent; border-color: var(--danger-border); color: var(--danger-button-text); }
    .v-btn-danger-ghost:hover:not(:disabled) { background: var(--danger-bg); color: var(--danger-button-text); }

    @media (max-width: 760px) {
        .verify-workbench { gap: 12px; }
        .verify-header { flex-direction: column; align-items: stretch; gap: 10px; }
        .verify-title-row { flex-wrap: wrap; }
        .verify-title-row h3 { font-size: 16px; }
        .verify-subtitle { font-size: .875rem; line-height: 1.5; }
        .verify-header-actions { width: 100%; display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
        .verify-header-actions .v-btn { min-height: 40px; border-radius: 11px; font-size: 13px; }
        .verify-header-actions:has(.show-project-check) { display: flex; }
        .verify-header-actions:has(.show-project-check) .v-btn { flex: 1 1 auto; height: auto; white-space: normal; }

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
        .run-tab { min-height: 44px; padding: 0 12px; border-radius: 10px; }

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

    .pair-card {
        display: grid;
        grid-template-columns: repeat(2, minmax(0, 1fr));
        align-items: stretch;
        gap: 14px 24px;
        padding: 18px;
        border-radius: var(--panel-radius);
        background: var(--group-bg);
    }
    .pair-card > * { min-width: 0; grid-column: 1 / -1; }
    .pair-card > .pair-form, .pair-card > .pair-destination {
        grid-column: auto;
        display: flex;
        flex-direction: column;
        align-items: stretch;
        gap: 12px;
    }
    .pair-card:not(:has(.pair-destination)) > .pair-form { grid-column: 1 / -1; }
    .pair-form > button { margin-top: auto; align-self: flex-start; }
    .pair-destination {
        padding-inline-start: 24px;
        border-inline-start: 1px solid var(--hairline);
    }
    .pair-destination .pair-road {
        margin: 0;
        font-size: var(--text-body, 0.9375rem);
        line-height: 1.6;
        overflow-wrap: anywhere;
    }
    .os-picker { container-type: inline-size; border: 0; min-inline-size: 0; padding: 0; margin: 0; }
    .os-picker legend { padding: 0 0 8px; font-size: 0.90625rem; font-weight: 600; color: var(--content); }
    .os-options {
        display: grid;
        grid-template-columns: repeat(3, minmax(0, 1fr));
        padding: 3px;
        gap: 3px;
        border-radius: var(--field-radius);
        background: var(--glass-track-bg);
    }
    .os-options label {
        position: relative;
        text-align: center;
        overflow-wrap: anywhere;
        hyphens: auto;
        display: flex;
        gap: 6px;
        align-items: center;
        justify-content: center;
        flex-wrap: wrap;
        padding: 6px 8px;
        min-height: max(36px, var(--control-hit-size));
        border-radius: 8px;
        font-weight: 550;
        color: var(--muted);
        font-size: 0.90625rem;
        cursor: pointer;
        box-sizing: border-box;
        border: 1px solid transparent;
    }
    @container (max-width: 18rem) {
        .pair-mode-picker .os-options { grid-template-columns: minmax(0, 1fr); }
        .os-options label { flex-direction: column; flex-wrap: nowrap; }
    }
    .os-options label.chosen { background: var(--glass-pill-bg); color: var(--content); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); }
    .os-options label:focus-within { outline: 2px solid var(--accent); outline-offset: 1px; }
    .os-options input { position: absolute; inset: 0; width: 100%; height: 100%; cursor: pointer; opacity: 0; margin: 0; }
    .option-fields { display: flex; flex-wrap: wrap; gap: 10px; }
    .pair-form .pair-field { flex-basis: auto; flex-grow: 0; }
    .pair-field select, .pair-field input { width: 100%; min-width: 0; box-sizing: border-box; }
    .pair-field select { padding-inline-end: 8px; cursor: pointer; }
    .pair-form .source-guidance { margin: -4px 0 0; }
    .pair-form .sensitive { padding-inline-start: 10px; border-inline-start: 3px solid var(--warning); color: var(--content); }
    .pair-step { color: var(--content); font-size: 1rem; font-weight: 600; line-height: 1.4; }
    .pair-step span {
        flex: none;
        display: grid;
        place-items: center;
        width: 26px;
        height: 26px;
        font-size: 0.84375rem;
        font-weight: 700;
        border-radius: 50%;
        background: var(--accent-subtle);
        color: var(--content);
    }
    .pair-destination:not(.invited) .pair-step span { background: var(--surface-subtle); color: var(--muted); }
    .pair-list-title { font-size: 0.96875rem; padding-top: 14px; border-top: 1px solid var(--hairline); }
    .pair-name code { font-size: 0.8125rem; color: var(--muted); }
    .invite-next, .worker-invite {
        display: flex;
        flex-direction: column;
        align-items: stretch;
        border-radius: var(--radius-control);
        background: var(--surface-subtle);
        padding: 16px;
        gap: 12px;
        font-size: var(--text-body, 0.9375rem);
    }
    .invite-next {
        justify-content: center;
        min-height: 84px;
        border: 1px dashed var(--dashed-border);
        color: var(--muted);
        line-height: 1.6;
        overflow-wrap: anywhere;
    }
    .invite-line { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; }
    .worker-code { font: 650 24px var(--font-code, monospace); letter-spacing: .12em; user-select: all; }
    .pair-address { user-select: all; font-size: 0.90625rem; overflow-wrap: anywhere; }
    .code-clock { color: var(--muted); font-variant-numeric: tabular-nums; font-size: 0.875rem; }
    .invite-line button, .code-clock { margin-inline-start: auto; }
    .worker-pin { display: grid; gap: 4px; border-top: 1px solid var(--hairline); padding-top: 10px; }
    .worker-pin code { font-size: 0.84375rem; font-variant-ligatures: none; overflow-wrap: anywhere; user-select: all; line-height: 1.5; }
    .verify-workbench .v-btn { min-height: max(36px, var(--control-hit-size)); height: auto; line-height: 1.35; padding-block: 6px; white-space: normal; }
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
    .os-options label { transition: background 140ms ease, box-shadow 140ms ease; }
    .worker-invite, .invite-next { animation: invite-reveal 150ms ease-out; }
    @keyframes invite-reveal { from { opacity: .6; transform: translateY(3px); } }
    .step-line, .task-types { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
    .step-line, .nodes-strip { padding-bottom: 12px; border-bottom: 1px solid var(--glass-rim); }
    .nodes-launch-bar strong { font-size: 13px; }
    .nodes-launch-bar .node-pills { width: 100%; flex-wrap: wrap; }
    .node-pills .node-chip { border-radius: 10px; height: auto; flex-wrap: wrap; padding: 10px; max-width: 100%; overflow-wrap: anywhere; }
    .nodes-launch-bar textarea.command-input { font: inherit; font-size: 13px; resize: vertical; min-height: 58px; padding: 10px; flex: none; }
    .nodes-launch-bar .command-input { width: 100%; box-sizing: border-box; min-height: 38px; }
    .task-fields { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
    .task-field { min-width: 0; display: grid; gap: 6px; }
    .task-field > span, .launch-note, .reuse-row { font-size: .875rem; color: var(--content); }
    .task-field > span { display: flex; align-items: end; justify-content: space-between; gap: 8px; }
    .task-field small { font-variant-numeric: tabular-nums; white-space: nowrap; font-size: 12px; }
    .task-fields .command-input { height: auto; width: 100%; line-height: 1.5; }
    .task-fields .command-input[aria-invalid="true"] { border-color: var(--danger); }
    .launch-note.invalid { color: var(--danger); }
    .launch-row { display: flex; gap: 10px 14px; justify-content: space-between; flex-wrap: wrap; overflow-wrap: anywhere; }
    .launch-note { line-height: 1.5; }
    .launch-row > .launch-note { flex: 1 1 170px; }
    .verify-header .verify-header-actions button:only-child { grid-column: 1 / -1; }
    .verify-workbench, .results-header { scroll-margin-top: 80px; }
    .results-header { font-size: 14px; margin: 4px 0 0; line-height: 1.45; }
    .reuse-row { display: flex; align-items: center; gap: 12px; padding: 8px 0; }
    .reuse-row span { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .reuse-row.assigned span { white-space: pre-wrap; overflow-wrap: anywhere; }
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
