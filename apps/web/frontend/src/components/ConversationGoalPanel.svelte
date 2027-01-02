<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script lang="ts">
    import { onDestroy, tick, untrack } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { ApiError, isAbortError } from '../lib/api';
    import { changeGoal, readGoal, sameGoalVersion, type GoalChange, type GoalSnapshot } from '../lib/conversationGoals';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';

    type GoalInput = { owner: string; text: string; consume: () => void };
    let { owner, visible, refreshToken, goalInput, ongoalinput }: {
        owner: string; visible: boolean; refreshToken: number;
        goalInput?: GoalInput | null;
        ongoalinput?: (used: GoalInput) => void;
    } = $props();
    let snapshot = $state.raw<GoalSnapshot | null>(null);
    let goal = $derived(snapshot?.goal);
    let readFailed = $state(false);
    let errorKey = $state('');
    let saving = $state(false);
    let panel = $state<'edit' | 'schedule' | 'cancel' | 'clear' | null>(null);
    let seen = $state.raw<GoalSnapshot | null>(null);
    let title = $state('');
    let objective = $state('');
    let constraints = $state('');
    let wake = $state('');
    let form = $state<HTMLElement>();
    let previousButton: HTMLElement | null = null;
    let poll: VisiblePoll | undefined;
    const lifetime = new AbortController();
    const changed = $derived(!!seen && !!snapshot && !sameGoalVersion(seen, snapshot));
    const locked = $derived(saving || readFailed || changed);
    const isNew = $derived(!goal || !!snapshot?.canStart);
    const remainingConstraints = $derived.by(() => {
        const shown = new Set(goal?.requirements.map(r => r.description));
        return goal?.constraints.filter(c => !shown.has(c) && shown.add(c)) ?? [];
    });

    const statusKeys: Record<string, string> = {
        pending: 'chatPage.toolPending', running: 'chatPage.toolRunning', paused: 'chatActivity.goalPaused',
        needs_user: 'chatActivity.goalNeeds_user', scheduled: 'chatInspector.goalScheduled',
        completed: 'chatPage.toolCompleted', cancelled: 'chatPage.toolCancelled', failed: 'chatPage.toolFailed',
        verified: 'chatInspector.goalVerified',
    };

    $effect(() => {
        if (!visible || saving) return;
        refreshToken;
        const id = owner;
        const source = pollWhileVisible({
            read: signal => readGoal(id, signal),
            update(value) {
                snapshot = value;
                readFailed = false;
            },
            failed() { readFailed = true; },
            interval: () => {
                if (readFailed) return 15_000;
                const current = snapshot?.goal;
                if (current?.status === 'running' || current?.status === 'pending') return 3_000;
                const next = current?.wake ? current.wake - Date.now() : 0;
                return next > 0 ? Math.max(1_000, Math.min(next + 250, 15_000)) : 15_000;
            },
            topics: ['goals'],
        });
        poll = source;
        return () => {
            source.stop();
            if (poll === source) poll = undefined;
        };
    });
    onDestroy(() => lifetime.abort());

    $effect(() => {
        if (!visible || !snapshot || !goalInput || goalInput.owner !== owner) return;
        const request = goalInput;
        untrack(() => {
            // Never replace an existing draft or change an active goal automatically.
            if (!panel && isNew && !snapshot?.device && !saving && !readFailed) {
                void open('edit');
                const firstLine = request.text.split('\n', 1)[0].trim();
                title = [...firstLine].slice(0, 100).join('');
                objective = title === request.text ? '' : request.text;
                request.consume();
            }
            ongoalinput?.(request);
        });
    });

    function dateInput(ms: number) {
        const date = new Date(ms);
        return new Date(ms - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
    }

    async function open(next: 'edit' | 'schedule' | 'cancel' | 'clear') {
        if (!snapshot || saving || readFailed) return;
        previousButton = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        seen = snapshot;
        errorKey = '';
        if (next === 'edit') {
            title = isNew ? '' : goal?.title ?? '';
            objective = isNew || title === goal?.objective ? '' : goal?.objective ?? '';
            constraints = isNew ? '' : goal?.constraints.join('\n') ?? '';
        } else if (next === 'schedule') {
            wake = dateInput(goal?.wake && goal.wake > Date.now() ? goal.wake : Date.now() + 3_600_000);
        }
        panel = next;
        await tick();
        form?.querySelector<HTMLElement>('input, button[type="button"]')?.focus();
    }

    function close() {
        panel = null;
        seen = null;
        errorKey = '';
        const restore = previousButton;
        previousButton = null;
        void tick().then(() => { if (restore?.isConnected && visible) restore.focus({ preventScroll: true }); });
    }

    async function save(change: GoalChange) {
        const target = seen ?? snapshot;
        if (!target || locked || target.owner !== owner) return;
        if (change.action === 'schedule' && (!Number.isFinite(change.time) || change.time <= Date.now() ||
            dateInput(change.time) !== wake)) {
            errorKey = 'chatInspector.goalFuture';
            return;
        }
        poll?.stop();
        saving = true;
        errorKey = '';
        try {
            const result = await changeGoal(target, change, lifetime.signal);
            if (lifetime.signal.aborted || result.owner !== owner) return;
            snapshot = result;
            close();
        } catch (error) {
            if (lifetime.signal.aborted || isAbortError(error)) return;
            const code = error instanceof ApiError ? error.code : '';
            errorKey = code === 'goal_host_default_unavailable' ? 'chatInspector.goalModel'
                : code === 'invalid_goal_schedule' ? 'chatInspector.goalFuture'
                : error instanceof ApiError && error.status === 409 ? 'chatInspector.goalConflict'
                : 'chatInspector.goalMissingConfirmation';
        } finally {
            saving = false;
        }
    }

    function submit(event: SubmitEvent) {
        event.preventDefault();
        if (panel === 'edit' && title.trim()) {
            void save({
                action: isNew ? 'create' : 'update', title: title.trim(), objective: objective.trim() || title.trim(),
                constraints: constraints.split(/\r?\n/).map(s => s.trim()).filter(Boolean),
            });
        } else if (panel === 'schedule') {
            void save({ action: 'schedule', time: new Date(wake).getTime() });
        } else if (panel === 'cancel' || panel === 'clear') {
            void save({ action: panel });
        }
    }
</script>

<svelte:document onkeydown={event => {
    if (event.key !== 'Escape' || !panel || !visible || event.isComposing || event.keyCode === 229) return;
    event.preventDefault();
    if (!saving) close();
}} />

<section class="goal" class:plain={!goal && !panel} data-testid="inspector-goal" data-status={goal?.status ?? 'idle'} aria-busy={saving}>
    <div class="heading">
        <h3>{t($locale, 'chatInspector.goal')}</h3>
        {#if goal}
            <span class="badge">{t($locale, statusKeys[goal.status] ?? 'chatActivity.unknown')}</span>
        {/if}
        {#if snapshot && !snapshot.device && !panel && (snapshot.canStart || snapshot.canCancel)}
            <button type="button" class="link" data-testid="goal-edit" onclick={() => void open('edit')} disabled={readFailed || saving}>
                {t($locale, isNew ? 'chatInspector.goalNew' : 'chatInspector.updateGoal')}
            </button>
        {/if}
    </div>
    {#if !snapshot && !readFailed}
        <p class="muted" role="status">{t($locale, 'rooms.loading')}</p>
    {:else if snapshot && goal}
        {@const oneLine = !goal.title || goal.objective.startsWith(goal.title)}
        <strong>{oneLine ? goal.objective || goal.title : goal.title}</strong>
        {#if !oneLine && goal.objective}<p>{goal.objective}</p>{/if}
        {#if goal.wake}
            <p class="muted">{t($locale, 'chatInspector.goalWhen')} · <time datetime={new Date(goal.wake).toISOString()}>{new Date(goal.wake).toLocaleString($locale, { dateStyle: 'medium', timeStyle: 'short' })}</time></p>
        {/if}
        {#each goal.entries.filter(item => item.status === 'needs_user') as item (item.id)}
            <p class="question">{item.content}</p>
        {/each}
        {#if snapshot.device}
            <p class="muted">{t($locale, 'chatInspector.goalDevice')}</p>
        {:else if !panel}
            <div class="actions">
                {#if snapshot.canPause}
                    <button type="button" data-testid="goal-pause" onclick={() => void save({ action: 'pause' })} disabled={locked}>{t($locale, 'chatActivity.pause')}</button>
                {/if}
                {#if snapshot.canResume}
                    <button type="button" data-testid="goal-resume" class="primary" onclick={() => void save({ action: 'resume' })} disabled={locked}>{t($locale, 'chatActivity.resume')}</button>
                {/if}
                {#if snapshot.canCancel}
                    <button type="button" data-testid="goal-schedule" onclick={() => void open('schedule')} disabled={locked}>{t($locale, 'chatInspector.goalSchedule')}</button>
                    <button type="button" data-testid="goal-cancel" class="danger" onclick={() => void open('cancel')} disabled={locked}>{t($locale, 'chatInspector.goalStop')}</button>
                {:else if snapshot.canStart && goal.token}
                    <button type="button" data-testid="goal-clear" class="danger" onclick={() => void open('clear')} disabled={locked}>{t($locale, 'chatInspector.clearGoal')}</button>
                {/if}
            </div>
        {/if}
    {:else if snapshot && !panel}
        <p class="muted">{t($locale, 'chatInspector.noGoal')}</p>
    {/if}
    {#if panel}
        <form bind:this={form} onsubmit={submit}>
            {#if panel === 'edit'}
                <input type="text" data-testid="goal-title" bind:value={title} required
                    placeholder={t($locale, 'chatInspector.goalTitlePlaceholder')} aria-label={t($locale, 'chatInspector.goalTitlePlaceholder')} disabled={saving} />
                <textarea rows="2" data-testid="goal-objective" bind:value={objective}
                    placeholder={t($locale, 'chatInspector.goalDescPlaceholder')} aria-label={t($locale, 'chatInspector.goalDescPlaceholder')} disabled={saving}></textarea>
                <label>
                    {t($locale, 'chatInspector.goalConstraints')}
                    <textarea rows="2" data-testid="goal-constraints" bind:value={constraints} disabled={saving}></textarea>
                </label>
                <p class="muted">{t($locale, 'chatInspector.goalHostModel')}</p>
            {:else if panel === 'schedule'}
                <label>
                    {t($locale, 'chatInspector.goalWhen')} · {Intl.DateTimeFormat().resolvedOptions().timeZone}
                    <input type="datetime-local" data-testid="goal-time" bind:value={wake} required disabled={saving} />
                </label>
            {:else if panel === 'cancel'}
                <strong>{t($locale, 'chatInspector.goalStopTitle')}</strong>
                <p>{t($locale, 'chatInspector.goalStopExplanation')}</p>
            {:else}
                <p>{t($locale, 'chatInspector.goalClearNotice')}</p>
            {/if}
            <div class="actions">
                <button type="button" onclick={close} disabled={saving}>{t($locale, 'shell.cancel')}</button>
                <button type="submit" data-testid="goal-confirm" disabled={locked || (panel === 'edit' && !title.trim())}
                    class:primary={panel === 'schedule' || panel === 'edit'} class:danger={panel === 'clear' || panel === 'cancel'}>
                    {t($locale, panel === 'edit' ? (isNew ? 'chatInspector.setGoal' : 'chatInspector.updateGoal')
                        : panel === 'schedule' ? 'chatInspector.goalSchedule'
                        : panel === 'clear' ? 'chatInspector.clearGoal' : 'chatInspector.goalStop')}
                </button>
            </div>
        </form>
    {/if}
    {#if saving}<p role="status" class="muted">{t($locale, 'chatInspector.goalBusy')}</p>{/if}
    {#if readFailed}
        <div class="actions" role="alert">
            <p>{t($locale, 'chatInspector.goalLoadError')}</p>
            <button type="button" onclick={() => void poll?.refresh()}>{t($locale, 'shell.retry')}</button>
        </div>
    {:else if changed || errorKey}
        <p role="alert">{t($locale, changed ? (panel === 'edit' ? 'chatInspector.goalEditingConflict' : 'chatInspector.goalConflict') : errorKey)}</p>
    {/if}
    {#if goal && panel !== 'edit'}
        {#if remainingConstraints.length}
            <div class="detail">
                <h4>{t($locale, 'chatInspector.goalConstraints')}</h4>
                <ul>{#each remainingConstraints as item (item)}<li>{item}</li>{/each}</ul>
            </div>
        {/if}
        {#if goal.requirements.length}
            <div class="detail">
                <h4>{t($locale, 'chatInspector.goalRequirements')}</h4>
                {#each goal.requirements as row (row.id)}
                    <p>{row.description} · {t($locale, statusKeys[row.status] ?? 'chatActivity.unknown')}</p>
                {/each}
            </div>
        {/if}
        {@const notes = goal.entries.filter(item => item.status !== 'needs_user')}
        {#if notes.length}
            <details class="detail">
                <summary class="disclosure-toggle">{t($locale, 'chatInspector.goalWork')} · {notes.length}</summary>
                {#each notes as row (row.id)}<p>{row.content}</p>{/each}
            </details>
        {/if}
    {/if}
</section>

<style>
    .goal, form, label, .detail { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
    .goal {
        border: 1px solid var(--border); background: var(--surface); color: var(--content);
        border-radius: var(--radius-card); padding: 14px; font-size: var(--text-detail); line-height: 1.45;
        overflow-wrap: anywhere; box-sizing: border-box;
    }
    /* Without a goal it is a section like the others. A goal is a card. */
    .plain { border: 0; background: transparent; padding: 0; }
    h3, h4, p, ul { margin: 0; }
    h3, h4, summary { font-size: var(--text-caption); font-weight: 600; } h3 { font-size: var(--text-detail); }
    .heading, .actions { display: flex; align-items: center; flex-wrap: wrap; gap: 7px; }
    .heading .link { margin-inline-start: auto; }
    .badge, .muted, label, h4, summary { color: var(--content-muted); font-size: var(--text-caption); }
    .badge { padding: 2px 8px; border-radius: 999px; background: var(--surface-subtle); }
    .goal[data-status="completed"] .badge { color: var(--success); }
    .goal[data-status="failed"] .badge, [role="alert"], button.danger { color: var(--danger); }
    .question { background: var(--surface-subtle); border-radius: 10px; padding: 9px 12px; }
    strong { font-size: var(--text-panel); line-height: 1.42; }
    p, li { white-space: pre-wrap; }
    ul { padding-inline-start: 18px; }
    .detail { border-top: 1px solid var(--border); padding-top: 10px; }
    summary { cursor: pointer; min-height: 28px; }
    details p { margin-top: 6px; }
    button, input, textarea {
        box-sizing: border-box; font: inherit; color: inherit; background: var(--surface);
        border-radius: 9px; border: 1px solid var(--border); min-width: 0; max-width: 100%;
    }
    button { padding: 5px 10px; min-height: 32px; font-size: var(--text-caption); font-weight: 550; cursor: pointer; }
    button.link { padding-inline: 4px; border: 0; background: transparent; color: var(--info); }
    input, textarea { font-size: var(--text-detail); width: 100%; padding: 8px 10px; color: var(--content); resize: vertical; }
    button.primary { background: var(--primary); border-color: var(--primary); color: var(--on-primary); }
    button:disabled { cursor: default; opacity: .56; }
    :is(button, input, textarea, summary):focus-visible { outline: 2px solid var(--primary); outline-offset: 2px; }
    @media (hover: hover) { button:not(:disabled):not(.primary):hover { background: var(--surface-subtle); } }
    @media (pointer: coarse) { button, input { min-height: 44px; } input, textarea { font-size: max(16px, 1rem); } }
    button { transition: background-color 130ms, transform 130ms; }
    button:not(:disabled):active { transform: scale(.97); }
    form { animation: reveal 150ms ease-out; }
    @keyframes reveal { from { opacity: 0; transform: translateY(-3px); } }
</style>
