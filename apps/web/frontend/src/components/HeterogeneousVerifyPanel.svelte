<script lang="ts">
    import FilePreviewModal from './FilePreviewModal.svelte';
    import type { InspectorPreviewItem } from '../lib/inspectorPreview';
    import { onMount, tick, untrack } from 'svelte';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import { parseVerifyAssignment } from '../lib/v2Chat';
    import VerifyAssignmentDetails from './VerifyAssignmentDetails.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import RefreshButton from './RefreshButton.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { api, apiResponse, apiErrorFromPayload, ApiError, errorMessage } from '../lib/api';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { locale, t } from '../lib/i18n';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';
    import { verifyNodes, refreshVerifyNodes, watchVerifyNodes, verifyOsName as osDisplay, verifyCapabilityName,
        type VerifyNode } from '../lib/verifyNodes';
    import { pushToast } from '../lib/toast';
    import { slideTabs } from '../lib/slideTabs';
    import PrototypeIcon from './PrototypeIcon.svelte';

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
        conversationId,
        repoRoot = '',
    }: {
        conversationId: string;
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
    let screenshotPreview = $state<InspectorPreviewItem | null>(null);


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
    const showTaskForm = $derived(!viewingReceipt && (runsLoaded || runsUnavailable)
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
    const ready = $derived(!missingInput && !startingRun && !actionBusy && location.active());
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
            case 'APPROVED': return 'success';
            case 'AWAITING_APPROVAL': return 'warning';
            case 'VERIFYING': return 'info';
            case 'FAILED': return 'danger';
            default: return 'muted';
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
            case 'completed': return 'success';
            case 'running': return 'info';
            case 'failed': return 'danger';
            default: return 'muted';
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
        return () => { disposed = true; };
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
                topics: ['devices'],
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

<ConfirmationDialog bind:this={confirmation} />
<section class="verify-workbench" aria-label={t($locale, 'verifyRuntime.title')}>
    <header class="verify-header">
        <div class="verify-title">
            <h3>{t($locale, 'verifyRuntime.title')}</h3>
            {#if hostInfo}
                <span class="host-state" data-tone={hostInfo.invoked ? 'warning' : 'success'}>{t($locale, 'verifyRuntime.currentHost')} · {t($locale, hostInfo.invoked ? 'verifyRuntime.hostInvoked' : 'verifyRuntime.hostIdle')}</span>
            {/if}
        </div>
        <div class="verify-header-actions">
            {#if assignedRun && (repoRoot || goal || files || verifyCommand)}
                <button type="button" class="show-project-check" aria-expanded={showTaskForm}
                    onclick={() => (composeFor = viewingReceipt ? selectedRunId : '')}>
                    {t($locale, viewingReceipt ? 'verifyRuntime.newTask' : 'verifyRuntime.results')}
                </button>
            {/if}
            <!-- Computers are paired in one place, where every pairing can also be ended. -->
            <a class="button" class:primary={!!hostInfo && !available} href="/connections?section=sharing&target=worker">{t($locale, 'verifyRuntime.pairWorker')}</a>
            <RefreshButton {loading} label={t($locale, 'verifyRuntime.refresh')} refresh={() => void refresh()} />
        </div>
    </header>

    {#if $verifyNodes.unavailable || runsUnavailable}
        <p class="verify-alert" role="status">{t($locale, $verifyNodes.unavailable ? 'verifyRuntime.unavailable' : 'verifyRuntime.runsUnavailable')}</p>
    {/if}
    {#if errorBanner}<p class="verify-alert" role="alert">{errorBanner}</p>{/if}

    {#if showTaskForm && hostInfo && !available && !goal && !files && !verifyCommand}
        <p class="hint" role="status">{t($locale, 'verifyRuntime.noNodes')}</p>
    {:else if showTaskForm && (hostInfo || goal || files || verifyCommand)}
        <p class="hint">{t($locale, 'verifyRuntime.subtitle')}</p>
        <div class="nodes-launch-bar" bind:this={launchForm}>
            <div class="field">
                <span>{t($locale, 'verifyRuntime.taskKind')}</span>
                <div class="tabs task-types" use:slideTabs={modelTask} role="group" aria-label={t($locale, 'verifyRuntime.taskKind')}>
                    {#each [true, false] as model}
                        <button type="button" aria-pressed={model === modelTask} onclick={() => selectKind(model)}>{t($locale, model ? 'verifyRuntime.modelCheck' : 'verifyRuntime.commandCheck')}</button>
                    {/each}
                </div>
            </div>
            <div class="field">
                <span>{t($locale, 'verifyRuntime.targets')}</span>
                {#if !hostInfo}
                    <p class="hint">{t($locale, $verifyNodes.unavailable ? 'verifyRuntime.unavailable' : 'remote.loading')}</p>
                {:else if !onlineTargets.length}
                    <p class="hint">{t($locale, available ? 'verifyRuntime.noMatch' : 'verifyRuntime.noNodes')}</p>
                {:else}
                    <div class="node-list">
                        {#each onlineTargets as group (group.key)}
                            {@const selected = selectedTargets.includes(group.key)}
                            <button type="button" class="node-chip" aria-pressed={selected} onclick={() => toggleTarget(group.key)}>
                                <span class="node-check">{#if selected}<PrototypeIcon name="check" size={12} />{/if}</span>
                                <span class="node-copy">
                                    <strong>{osDisplay(group.os)} · {capabilityName(group.cap)}</strong>
                                    {#each group.members as member (member.node_id)}
                                        <span>{member.node_id} · {t($locale, 'verifyRuntime.slots', {busy: member.busy_slots, max: member.max_slots})}{#if modelTask && member.model_source} · {t($locale, 'verifyRuntime.' + member.model_source + 'Model')}{/if}</span>
                                    {/each}
                                </span>
                            </button>
                        {/each}
                    </div>
                    <p class="hint">{t($locale, 'verifyRuntime.routing')}</p>
                {/if}
            </div>
            {#if modelTask}
                <div class="task-fields">
                    <label class="field">
                        <span>{t($locale, 'verifyRuntime.goal')}</span>
                        <textarea class="command-input" rows="3" maxlength="4096" bind:value={goal} placeholder={t($locale, 'verifyRuntime.enterGoal')}></textarea>
                    </label>
                    <label class="field">
                        <span>{t($locale, 'verifyRuntime.files')}<small>{paths.length} / 16</small></span>
                        <textarea class="command-input" rows="3" bind:value={files} aria-invalid={paths.length > 16 || invalidPaths} spellcheck="false" placeholder={t($locale, 'verifyRuntime.paths')}></textarea>
                    </label>
                </div>
            {:else}
                <label class="field">
                    <span>{t($locale, 'verifyRuntime.commandCheck')}</span>
                    <input type="text" class="command-input code" maxlength="4096" bind:value={verifyCommand} spellcheck="false" placeholder={t($locale, 'verifyRuntime.commandPlaceholder')} />
                </label>
            {/if}
            {#if repoRoot}{@render folderLine('chatInspector.workspace', repoRoot)}{/if}
            <div class="launch-row">
                <p class="hint launch-note" class:invalid={modelTask && (paths.length > 16 || invalidPaths)} role="status">{t($locale, missingInput || (modelTask ? 'verifyRuntime.modelNotice' : 'verifyRuntime.commandNotice'))}</p>
                <button type="button" class="primary" disabled={!ready} onclick={() => void startVerifyRun()}>
                    {t($locale, sendingRun ? 'verifyRuntime.startingRun' : 'verifyRuntime.reviewProject')}{#if chosenTargets.length > 1} · {chosenTargets.length}{/if}
                </button>
            </div>
        </div>
    {/if}

    {#if linkedRun || runs.length}
        <h4 class="results-header" tabindex="-1" bind:this={resultsHeader}>{t($locale, 'verifyRuntime.results')}</h4>
    {/if}
    {#if !runs.length && !runsUnavailable}
        {#if linkedRun}<p class="hint" role="status">{t($locale, runsLoaded ? 'verifyRuntime.noRuns' : 'remote.loading')}</p>{/if}
    {:else if linkedRun && !selectedEntry && runs.length}
        <div class="missing-run" role="status">
            <p class="hint">{t($locale, 'verifyRuntime.missingRun')}</p>
            <button type="button" onclick={() => (selectedRunId = runs[0].run.run_id)}>{t($locale, 'verifyRuntime.history')}</button>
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
                    <button type="button" class="run-tab" class:active={entry.run.run_id === activeRun.run_id} aria-pressed={entry.run.run_id === activeRun.run_id}
                        title={runName(entry) + ' · ' + entry.run.run_id} onclick={() => (selectedRunId = entry.run.run_id)}>
                        <span class="run-title">{runName(entry)}</span>
                        <span class="phase" data-tone={phaseTone(entry.run.phase)}>{runLabel(entry)}</span>
                    </button>
                {/each}
            </div>
        {/if}
        <div class="run-detail">
            <div class="run-meta-bar">
                <p class="run-meta facts">
                    {#if !singleQueuedAssignment || runs.length === 1}<span class="phase" data-tone={phaseTone(activeRun.phase)}>{runLabel(selectedEntry)}</span>{/if}
                    <span>{t($locale, 'verifyRuntime.epoch', { epoch: activeRun.epoch })}</span>
                    {#if activeRun.snapshot_oid}<span>{t($locale, 'verifyRuntime.snapshot', { oid: activeRun.snapshot_oid.slice(0, 8) })}</span>{/if}
                    {#if assignedRun && !activeRun.snapshot_oid}<span class="no-snapshot">{t($locale, 'verifyRuntime.assignmentNoFiles')}</span>{/if}
                </p>
                {#if activeRun.phase === 'FAILED' || activeRun.phase === 'CODING'}
                    {#if assignedRun}
                        <button type="button" class="verify-back" onclick={() => navigateWorkspace('/chat?conversation=' + encodeURIComponent(activeRun.conversation_id))}>{t($locale, 'verifyRuntime.backToConversation')}</button>
                    {:else}
                        <button type="button" class="primary verify-retry" disabled={actionBusy || !ready} onclick={() => void startVerifyRun(activeRun.run_id)}>{t($locale, jobs.length ? 'verifyRuntime.recheck' : 'verifyRuntime.checkSaved')}</button>
                    {/if}
                {:else if activeRun.phase === 'VERIFYING'}
                    <button type="button" class="danger" disabled={actionBusy || runsUnavailable} onclick={() => void runAction('CANCEL')}>{t($locale, 'verifyRuntime.cancelRun')}</button>
                {/if}
            </div>
            {#if activeRun.snapshot_oid}{@render folderLine('verifyRuntime.taskFolder', folderOf(activeRun))}{/if}
            {#if activeRun.phase === 'FAILED' || activeRun.phase === 'CODING'}
                <p class="hint launch-note">{t($locale, assignedRun ? 'verifyRuntime.assignmentRetry' : 'verifyRuntime.snapshotRetry')}</p>
            {:else if jobs.some(job => job.status === 'running' && job.waiting_for_coordinator)}
                <p class="hint coordinator-hint" role="status">{t($locale, 'verifyRuntime.coordinatorHint')}</p>
            {/if}

            {#each jobs as job (job.job_id)}
                {@const assignment = parseVerifyAssignment(job.assignment)}
                {@const images = job.artifacts.filter(isImageArtifact)}
                {@const texts = job.artifacts.filter(art => !isImageArtifact(art))}
                <article class="job">
                    <div class="job-head">
                        <p class="facts">
                            <strong class="job-assignee"><bdi>{assignment?.name || osDisplay(job.target_os, $locale)}</bdi></strong>
                            {#if assignment?.name}<span>{osDisplay(job.target_os, $locale)}</span>{/if}
                            <span>{capabilityName(job.target_cap)}</span>
                            <span>{!activeRun.snapshot_oid && assignment ? t($locale, 'verifyRuntime.modelsOnly') : job.mode === 'agent_loop'
                                ? t($locale, job.access === 'read_only' ? 'verifyRuntime.modelCheck' : 'verifyRuntime.modeFixer')
                                : t($locale, 'verifyRuntime.modeDeterministic')}</span>
                        </p>
                        {#if !singleQueuedAssignment}
                            <p class="job-status facts">
                                {#if job.exit_code !== null && job.exit_code !== undefined}<span>{t($locale, 'verifyRuntime.exitCode', { code: job.exit_code })}</span>{/if}
                                <span class="phase" data-tone={jobTone(job.status)}>{jobStatusLabel(job)}</span>
                            </p>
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
                                <button type="button" disabled={!available || actionBusy || startingRun} onclick={() => void reuseJob(job)}>{t($locale, 'verifyRuntime.usePrevious')}</button>
                            {/if}
                        </div>
                    {/if}
                    {#if job.summary && !(job.status === 'running' && job.summary === job.status)}<p class="job-summary">{job.summary}</p>{/if}
                    {#if images.length}
                        <div class="job-screenshots">
                            {#each images as img (img.name)}
                                {@const url = blobUrl(activeRun.run_id, job.job_id, img.name)}
                                <button type="button" class="screenshot-thumb" onclick={() => { screenshotPreview = { kind: 'image', title: `${osDisplay(job.target_os)} · ${img.name}`, imageUrl: url }; }}>
                                    <img src={url} alt={img.name} loading="lazy" /><span>{img.name}</span>
                                </button>
                            {/each}
                        </div>
                    {/if}
                    {#if texts.length}
                        <div class="job-artifact-actions">
                            {#each texts as art (art.name)}
                                {@const logKey = `${job.job_id}:${art.name}`}
                                {@const shown = expandedLogs[logKey] !== undefined}
                                <button type="button" aria-expanded={shown} disabled={loadingLogId === logKey} onclick={() => void toggleArtifactLog(activeRun.run_id, job.job_id, art.name)}>
                                    {shown ? t($locale, 'verifyRuntime.hideLog') : `${t($locale, 'verifyRuntime.viewLog')} (${art.name})`}
                                </button>
                                {#if isPatchArtifact(art) && activeRun.phase === 'FAILED' && job.status === 'completed' && job.access === 'read_write'}
                                    <button type="button" class="primary" disabled={actionBusy || runsUnavailable} onclick={() => void applyPatch(activeRun.run_id, job.job_id, art.name)}>{t($locale, 'verifyRuntime.auditApplyPatch')}</button>
                                {/if}
                            {/each}
                        </div>
                        {#each texts as art (art.name)}
                            {@const text = expandedLogs[`${job.job_id}:${art.name}`]}
                            {#if text !== undefined}<pre>{text}</pre>{/if}
                        {/each}
                    {/if}
                </article>
            {/each}

            {#if approvedRecord?.verified_ref}
                <p class="verified"><PrototypeIcon name="check" size={14} />{t($locale, 'verifyRuntime.verifiedBranchReady', { ref: approvedRecord.verified_ref })}</p>
            {:else if activeRun.snapshot_oid && activeRun.phase === 'AWAITING_APPROVAL'}
                <div class="approval-bar">
                    <input type="text" class="feedback-input" bind:value={feedbackByRun[feedbackKey(activeRun)]} disabled={actionBusy}
                        placeholder={t($locale, 'verifyRuntime.feedbackPlaceholder')}
                        oncompositionend={() => { feedbackCompositionEndMs = Date.now(); }}
                        onkeydown={(e) => { if (e.key === 'Enter' && isImeComposingKeyEvent(e, feedbackCompositionEndMs)) e.preventDefault(); }} />
                    <button type="button" disabled={actionBusy || runsUnavailable} onclick={() => void runAction('REQUEST_CHANGES')}>{t($locale, 'verifyRuntime.requestChangesBtn')}</button>
                    <button type="button" class="primary approve" disabled={actionBusy || runsUnavailable} onclick={() => void runAction('APPROVE')}>{t($locale, 'verifyRuntime.approveBtn')}</button>
                </div>
            {/if}
        </div>
    {/if}
</section>

{#snippet folderLine(label: string, path: string)}
    <p class="task-directory"><span>{t($locale, label)}</span><bdi dir="ltr">{path}</bdi></p>
{/snippet}

<FilePreviewModal item={screenshotPreview} onclose={() => { screenshotPreview = null; }} />

<style>
    .verify-workbench { container-type: inline-size; display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; min-width: 0; }
    .verify-workbench, .results-header, .nodes-launch-bar { scroll-margin-top: 76px; }
    p, h3, h4 { margin: 0; }
    .verify-header, .verify-title, .verify-header-actions, .run-meta-bar, .job-head, .launch-row, .reuse-row, .approval-bar, .job-artifact-actions, .job-screenshots, .missing-run { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; min-width: 0; }
    .verify-header, .run-meta-bar, .job-head, .launch-row { justify-content: space-between; }
    .verify-header-actions, .job-artifact-actions, .job-screenshots { gap: 8px; }
    .verify-title { align-items: baseline; }
    .hint { color: var(--muted); font-size: var(--text-detail); line-height: 1.5; overflow-wrap: anywhere; }
    .hint.invalid { color: var(--danger); }
    .verify-alert { padding: 9px 12px; border-radius: var(--radius-control); background: var(--danger-bg); color: var(--danger); font-size: var(--text-detail); line-height: 1.5; overflow-wrap: anywhere; }

    /* States are words in their color, as in delegated work. */
    [data-tone] { --tone: var(--muted); }
    [data-tone='success'] { --tone: var(--success); }
    [data-tone='warning'] { --tone: var(--warning); }
    [data-tone='danger'] { --tone: var(--danger); }
    [data-tone='info'] { --tone: color-mix(in srgb, var(--info) 78%, var(--content)); }
    .phase { color: var(--tone); font-weight: 550; }
    .host-state { display: inline-flex; align-items: center; gap: 6px; color: var(--muted); font-size: var(--text-caption); }
    .host-state::before { content: ''; width: 7px; height: 7px; border-radius: 50%; background: var(--tone); }

    .nodes-launch-bar { display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; }
    .field { display: grid; gap: 6px; min-width: 0; }
    .field > span:first-child { display: flex; justify-content: space-between; gap: 8px; font-size: var(--text-detail); font-weight: 550; }
    .field small { font-size: var(--text-caption); font-weight: 400; font-variant-numeric: tabular-nums; white-space: nowrap; }
    .task-fields { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 16px; }
    .command-input[aria-invalid='true'] { border-color: var(--danger); }
    .code { font-family: var(--font-code, monospace); }
    .node-list { display: grid; grid-template-columns: repeat(auto-fill, minmax(230px, 1fr)); gap: 8px; }
    .node-chip { display: flex; align-items: flex-start; gap: 9px; padding: 9px 12px; border-radius: var(--radius-control); text-align: start; }
    .node-chip[aria-pressed='true'] { background: var(--row-selected); }
    .node-check { display: grid; place-items: center; flex: none; width: 16px; height: 16px; margin-top: 1px; border: 1px solid var(--control-hover-border); border-radius: 5px; }
    [aria-pressed='true'] > .node-check { border-color: transparent; background: var(--btn-primary-fill); color: var(--btn-primary-fg); }
    .node-copy { display: grid; gap: 1px; min-width: 0; }
    .node-copy strong { font-size: var(--text-detail); font-weight: 550; }
    .node-copy span { color: var(--muted); font-size: var(--text-caption); font-weight: 400; font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
    .launch-row > .hint, .feedback-input { flex: 1 1 220px; width: auto; }

    .results-header { padding-top: 12px; border-top: 1px solid var(--row-divider); font-size: var(--text-panel); font-weight: 600; }
    .results-header:focus { outline: none; }
    .runs-tabs { display: flex; gap: 4px; overflow-x: auto; scrollbar-width: none; }
    .run-tab { display: inline-flex; align-items: center; flex: none; gap: 8px; max-width: 100%; border-color: transparent; background: transparent; box-shadow: none; font-size: var(--text-detail); white-space: nowrap; }
    .run-tab.active { background: var(--row-selected); }
    .run-tab .phase { font-size: var(--text-caption); }
    .run-title { min-width: 0; max-width: min(28vw, 220px); overflow: hidden; text-overflow: ellipsis; }
    .run-detail { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; }
    .facts { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 12px; min-width: 0; color: var(--muted); font-size: var(--text-caption); font-variant-numeric: tabular-nums; }
    .facts .job-assignee { color: var(--content); font-size: var(--text-detail); font-weight: 600; overflow-wrap: anywhere; }
    .task-directory { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 10px; color: var(--muted); font-size: var(--text-caption); }
    .task-directory bdi { min-width: 0; color: var(--content); font-family: var(--font-code, monospace); overflow-wrap: anywhere; user-select: text; }
    .job { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; margin-top: 4px; padding-top: 12px; border-top: 1px solid var(--row-divider); }
    .job-identity { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 12px; }
    .reuse-row { flex-wrap: nowrap; font-size: var(--text-detail); }
    .reuse-row span { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .reuse-row.assigned span { white-space: pre-wrap; overflow-wrap: anywhere; }
    .reuse-row button { flex: none; }
    .job-summary { color: var(--content); font-size: var(--text-detail); line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; display: -webkit-box; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 5; line-clamp: 5; }
    .screenshot-thumb { display: grid; gap: 5px; width: 184px; padding: 5px; border-radius: 9px; cursor: zoom-in; }
    .screenshot-thumb img { width: 100%; height: 92px; border-radius: 5px; object-fit: cover; }
    .screenshot-thumb span { color: var(--muted); font-size: var(--text-micro); text-align: start; overflow-wrap: anywhere; }
    pre { max-height: 240px; margin: 0; padding: 10px 12px; overflow: auto; border: 1px solid var(--hairline); border-radius: var(--radius-control); background: var(--surface-subtle); font: var(--text-caption)/1.6 var(--font-code, monospace); white-space: pre-wrap; overflow-wrap: anywhere; }
    .verified { display: flex; align-items: center; gap: 7px; color: var(--success); font-size: var(--text-detail); font-weight: 550; overflow-wrap: anywhere; }
    .approval-bar { padding-top: 12px; border-top: 1px solid var(--row-divider); }

    @container (max-width: 620px) {
        .task-fields { grid-template-columns: minmax(0, 1fr); }
        .launch-row button, .approval-bar button { flex: 1 1 100%; }
        .screenshot-thumb { width: 100%; }
        .screenshot-thumb img { height: 152px; }
    }
</style>
