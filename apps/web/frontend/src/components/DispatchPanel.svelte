<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import { slide } from 'svelte/transition';
    import { isAbortError } from '../lib/api';
    import { onCoreChange } from '../lib/changes';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { parseUnifiedDiffByFile } from '../lib/diffParser';
    import { locale, t } from '../lib/i18n';
    import {
        controlDispatch, fetchDispatchDiff, fetchDispatchRuns,
        type DispatchAction, type DispatchActionId, type DispatchDiff, type DispatchItem, type DispatchRun,
    } from '../lib/dispatch';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import { replyMotion } from '../lib/replyMotion';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import WorkspaceDiffTable from './WorkspaceDiffTable.svelte';

    let { conversationId, active = true, open, count = $bindable(0), pending = $bindable(false), onmerged }: {
        conversationId: string;
        active?: boolean;
        open: boolean;
        /** Number of runs, for the control that opens this panel. */
        count?: number;
        /** Something is running or waits for a decision. */
        pending?: boolean;
        /** The files of the workspace changed. */
        onmerged?: () => void;
    } = $props();

    let runs = $state.raw<DispatchRun[]>([]);
    let failed = $state(false);
    let error = $state<{ id: string; text: string } | null>(null);
    let busy = $state('');
    let diffs = $state.raw<Record<string, DispatchDiff | 'loading' | 'failed'>>({});
    let continuing = $state('');
    let instruction = $state('');
    let confirmation: ConfirmationHandle;
    let owner = '';
    let request: AbortController | undefined;
    const diffRequests = new Map<string, AbortController>();

    function closeDiff(id: string) {
        diffRequests.get(id)?.abort();
        diffRequests.delete(id);
        const { [id]: _closed, ...rest } = diffs;
        diffs = rest;
    }

    const offers = (item: DispatchItem | undefined, id: DispatchActionId) => item?.view.actions.find(action => action.id === id);

    function choose(action: DispatchAction, item: DispatchItem) {
        if (action.id === 'diff') void toggleDiff(item.id);
        else if (action.id === 'continue') openContinue(item);
        else void act(action, item.id);
    }

    async function load() {
        const id = conversationId;
        request?.abort();
        if (!id || !active) return;
        const { signal } = request = new AbortController();
        try {
            const next = await fetchDispatchRuns(id, $locale, signal);
            if (signal.aborted) return;
            runs = next;
            count = next.length;
            pending = next.some(run => run.items.some(item => item.view.tone === 'active' || item.view.tone === 'waiting' || item.view.tone === 'attention'));
            failed = false;
            const shown = new Map(next.flatMap(run => run.items.map(item => [item.id, item])));
            for (const work of Object.keys(diffs)) if (!offers(shown.get(work), 'diff')) closeDiff(work);
            if (continuing && !offers(shown.get(continuing), 'continue')) continuing = '';
        } catch (cause) {
            // What was loaded before is still worth seeing.
            if (!signal.aborted && !isAbortError(cause)) failed = true;
        }
    }

    async function toggleDiff(id: string) {
        if (diffs[id]) return closeDiff(id);
        const controller = new AbortController();
        diffRequests.set(id, controller);
        diffs = { ...diffs, [id]: 'loading' };
        let result: DispatchDiff | 'failed' = 'failed';
        try { result = await fetchDispatchDiff(id, controller.signal); } catch { /* Shown in the row. */ }
        if (diffRequests.get(id) !== controller) return;
        diffRequests.delete(id);
        diffs = { ...diffs, [id]: result };
    }

    async function act({ id: action, label, confirm }: DispatchAction, id: string, prompt?: string) {
        if (busy) return;
        const from = conversationId;
        const current = () => from === conversationId && active;
        busy = id;
        error = null;
        try {
            if (confirm && (!await confirmation.ask({ title: confirm.title, description: confirm.text, confirmLabel: label, destructive: true }) || !current())) return;
            await controlDispatch(action, id, $locale, prompt);
            if (!current()) return;
            if (action === 'continue') { continuing = ''; instruction = ''; }
            if (action === 'merge') onmerged?.();
            await load();
        } catch (cause) {
            if (current()) error = { id, text: cause instanceof Error && cause.message ? cause.message : t($locale, 'chatInspector.workspaceActionFailed') };
        } finally {
            busy = '';
        }
    }

    function openContinue(item: DispatchItem) {
        continuing = continuing === item.id ? '' : item.id;
        instruction = '';
    }

    const focus = (node: HTMLElement) => node.focus();
    const clock = (ms: number) => new Date(ms).toLocaleTimeString($locale, { hour: '2-digit', minute: '2-digit' });

    $effect(() => {
        const next = JSON.stringify([conversationId, $locale]);
        if (!active) { request?.abort(); return; }
        untrack(() => {
            if (owner !== next) {
                if (owner && !owner.startsWith(JSON.stringify([conversationId]).slice(0, -1))) {
                    runs = [];
                    count = 0;
                    pending = false;
                    for (const id of Object.keys(diffs)) closeDiff(id);
                    continuing = '';
                    error = null;
                }
                owner = next;
            }
            void load();
        });
    });
    onCoreChange(['activity'], load);
    onDestroy(() => {
        request?.abort();
        for (const pendingDiff of diffRequests.values()) pendingDiff.abort();
    });
</script>

<ConfirmationDialog bind:this={confirmation} />

{#if failed && open}
    <p role="alert" class="problem">{t($locale, 'chatInspector.orchestrationLoadFailed')}</p>
{/if}
{#if open && runs.length}
    <section class="dispatch" aria-label={t($locale, 'chatInspector.orchestrationTitle')}>
        {#each runs as run (run.id)}
            <article class="run">
                <header>
                    <h3>{run.title}</h3>
                    <span class="state" data-tone={run.view.tone}>{run.view.status}{#if run.view.total > 1}<span class="count">{run.view.done}/{run.view.total}</span>{/if}</span>
                    {#each run.view.actions as action (action.id)}
                        <button type="button" class="quiet" disabled={!!busy} onclick={() => void act(action, run.id)}>{action.label}</button>
                    {/each}
                </header>
                {#if error?.id === run.id}<p role="alert" class="problem">{error.text}</p>{/if}
                <ul>
                    {#each run.items as item (item.id)}
                        {@const view = item.view}
                        {@const diff = diffs[item.id]}
                        <li data-tone={view.tone}>
                            <span class="dot" class:live={view.tone === 'active'} aria-hidden="true"></span>
                            <div class="body">
                                <div class="line">
                                    <span class="title">{item.title}</span>
                                    <span class="state" data-tone={view.tone}>{view.status}</span>
                                </div>
                                <p class="facts">
                                    <span>{view.agent}</span>
                                    {#if view.progress}<span class="progress">{view.progress}</span>{/if}
                                    {#if view.files}
                                        <span>{view.files}{#if item.insertions || item.deletions}<span class="add">+{item.insertions}</span><span class="del">−{item.deletions}</span>{/if}</span>
                                    {/if}
                                </p>
                                {#if view.notice}
                                    <p class="note" data-tone={view.notice.tone} title={view.notice.detail}>{view.notice.text}{#if view.notice.at_ms}<time datetime={new Date(view.notice.at_ms).toISOString()}>{clock(view.notice.at_ms)}</time>{/if}</p>
                                {:else if item.output_summary && view.tone !== 'active'}
                                    <p class="summary" in:slide={{ duration: replyMotion.handoffMs }}>{item.output_summary}</p>
                                {/if}
                                {#if view.actions.length}
                                    <div class="choices" in:slide={{ duration: replyMotion.handoffMs }}>
                                        {#each view.actions as action (action.id)}
                                            <button type="button" class:primary={action.id === 'merge'} class:quiet={action.id === 'discard'}
                                                aria-expanded={action.id === 'diff' ? !!diff : action.id === 'continue' ? continuing === item.id : undefined}
                                                disabled={!!busy && action.id !== 'diff'} onclick={() => choose(action, item)}>{action.id === 'diff' && diff ? t($locale, 'chatInspector.orchestrationHideDiff') : action.label}</button>
                                        {/each}
                                    </div>
                                {/if}
                                {#if error?.id === item.id}<p role="alert" class="problem">{error.text}</p>{/if}
                                {#if continuing === item.id}
                                    <form onsubmit={event => { event.preventDefault(); const send = offers(item, 'continue'); if (send && instruction.trim()) void act(send, item.id, instruction.trim()); }}>
                                        <textarea rows="2" bind:value={instruction} use:focus aria-label={t($locale, 'chatInspector.orchestrationContinueHint')} placeholder={t($locale, 'chatInspector.orchestrationContinueHint')}
                                            onkeydown={event => {
                                                if (event.key === 'Escape') continuing = '';
                                                else if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && !event.isComposing) event.currentTarget.form?.requestSubmit();
                                            }}></textarea>
                                        <button type="submit" class="send" disabled={!!busy || !instruction.trim()} aria-label={t($locale, 'chatPage.send')} title={t($locale, 'chatPage.send')}><PrototypeIcon name="arrow" size={16} /></button>
                                    </form>
                                {/if}
                                {#if diff === 'loading'}
                                    <p role="status" class="facts">{t($locale, 'chatPage.loading')}</p>
                                {:else if diff === 'failed'}
                                    <p role="alert" class="problem">{t($locale, 'chatInspector.diffUnavailable')}</p>
                                {:else if diff}
                                    {@const files = parseUnifiedDiffByFile(diff.patch)}
                                    <div class="files">
                                        {#each files as file (file.path)}
                                            <details open={files.length <= 3}>
                                                <summary><bdi dir="ltr">{file.path}</bdi><span class="add">+{file.additions}</span><span class="del">−{file.deletions}</span></summary>
                                                {#if file.hunks.length}
                                                    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable diff supports keyboard reading.) -->
                                                    <div class="diff-scroll-body" tabindex="0" role="region" aria-label={file.path}><WorkspaceDiffTable hunks={file.hunks} wrap={false} /></div>
                                                {:else}
                                                    <p class="facts">{t($locale, file.isBinary ? 'chatInspector.reviewBinaryFile' : 'chatInspector.reviewNoDiffContent')}</p>
                                                {/if}
                                            </details>
                                        {:else}
                                            {#if diff.status}<pre>{diff.status}</pre>{:else}<p class="facts">{t($locale, 'chatInspector.noChanges')}</p>{/if}
                                        {/each}
                                        {#if diff.checks}<pre>{diff.checks}</pre>{/if}
                                    </div>
                                {/if}
                            </div>
                        </li>
                    {/each}
                </ul>
            </article>
        {/each}
    </section>
{/if}

<style>
    .dispatch { display: grid; gap: 12px; min-width: 0; }
    .run {
        min-width: 0; overflow: hidden; border: 1px solid var(--glass-rim); border-radius: var(--radius-panel);
        background: var(--surface); box-shadow: var(--surface-shadow);
    }
    header { display: flex; align-items: center; gap: 10px; min-height: 44px; padding: 6px 16px; border-bottom: 1px solid var(--row-divider); }
    h3 { flex: 1; min-width: 0; margin: 0; overflow: hidden; font-size: var(--text-detail); font-weight: 600; text-overflow: ellipsis; white-space: nowrap; }
    ul { list-style: none; margin: 0; padding: 0 16px; }
    li { display: grid; grid-template-columns: 8px minmax(0, 1fr); gap: 10px; padding-block: 11px; }
    li + li { border-top: 1px solid var(--row-divider); }

    [data-tone] { --tone: var(--muted); }
    [data-tone='active'] { --tone: var(--info); }
    [data-tone='waiting'], [data-tone='attention'] { --tone: var(--warning); }
    [data-tone='success'] { --tone: var(--success); }
    [data-tone='danger'] { --tone: var(--danger); }
    .dot { width: 8px; height: 8px; margin-top: 6px; border-radius: 50%; background: var(--tone); }
    .dot.live { animation: breathe 1.8s ease-in-out infinite; }
    @keyframes breathe { 50% { opacity: .35; } }

    .body { display: grid; gap: 4px; min-width: 0; }
    .line { display: flex; align-items: baseline; gap: 10px; min-width: 0; }
    .title { flex: 1; min-width: 0; font-size: var(--text-detail); font-weight: 550; overflow-wrap: anywhere; }
    .state { flex: none; color: var(--tone); font-size: var(--text-caption); font-weight: 500; white-space: nowrap; }
    .count { margin-inline-start: 6px; color: var(--muted); font-variant-numeric: tabular-nums; }
    p { margin: 0; font-size: var(--text-caption); line-height: 1.5; overflow-wrap: anywhere; }
    .facts { display: flex; flex-wrap: wrap; color: var(--muted); font-variant-numeric: tabular-nums; }
    .facts > span + span::before { content: '·'; margin-inline: 6px; }
    .facts .add, .facts .del { margin-inline-start: 6px; }
    .add { color: var(--success); }
    .del { color: var(--danger); }
    .note { color: var(--tone); }
    .note time { margin-inline-start: 6px; font-variant-numeric: tabular-nums; }
    .summary, .note { white-space: pre-line; display: -webkit-box; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 4; line-clamp: 4; }
    .problem { color: var(--danger); font-size: var(--text-caption); }
    header + .problem { padding: 8px 16px 0; }

    .choices { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 4px; }
    .choices button, header button { min-height: 28px; padding: 3px 12px; border-radius: 999px; font-size: var(--text-caption); }
    header button { margin-inline-end: -8px; }
    .quiet { border-color: transparent; background: transparent; box-shadow: none; color: var(--muted); }
    form { position: relative; margin-top: 4px; }
    textarea { width: 100%; min-height: 56px; padding: 8px 44px 8px 12px; border-radius: var(--radius-control); font-size: var(--text-detail); resize: none; field-sizing: content; max-height: 200px; }
    .send {
        position: absolute; inset-inline-end: 7px; bottom: 9px; display: grid; place-items: center; width: 28px; min-height: 28px; padding: 0;
        border-radius: 50%; background: var(--primary-bg); color: var(--on-primary-btn);
    }
    .files { display: grid; gap: 6px; min-width: 0; margin-top: 4px; }
    details { min-width: 0; overflow: hidden; border: 1px solid var(--hairline); border-radius: var(--radius-control); background: var(--canvas); }
    summary { display: flex; gap: 8px; padding: 7px 12px; font: var(--text-caption)/1.5 var(--font-code, monospace); cursor: pointer; }
    summary bdi { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    details > .facts { padding: 8px 12px; }
    .diff-scroll-body { max-height: 360px; overflow: auto; border-top: 1px solid var(--hairline); }
    pre { max-height: 240px; margin: 0; padding: 10px 12px; overflow: auto; border: 1px solid var(--hairline); border-radius: var(--radius-control); background: var(--surface-subtle); font: var(--text-caption)/1.6 var(--font-code, monospace); }

    @media (pointer: coarse), (max-width: 760px) {
        /* The same height with and without the stop button. */
        header { min-height: 57px; padding-inline: 14px; }
        .choices { gap: 6px 4px; }
        .choices button, header button { min-height: 44px; padding-inline: 13px; }
        .send { width: 36px; min-height: 36px; }
        summary { min-height: 44px; align-items: center; }
        ul { padding-inline: 14px; }
    }
    @media (prefers-reduced-motion: reduce) { .dot.live { animation: none; } }
</style>
