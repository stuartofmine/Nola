<script lang="ts">
    import { tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { pushToast } from '../lib/toast';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    type BotRef = { id: string; revision: number };
    type WorkerBot = BotRef & { name: string; duty: string; changed?: boolean };
    type Info = {
        installed: boolean; enabled: boolean; connected: boolean; desktop?: boolean; running?: boolean;
        host?: string; fingerprint?: string; source?: 'worker' | 'host' | 'delegated'; slots?: number; tasks?: string;
        available_bots?: WorkerBot[] | null; shared_bots?: WorkerBot[]; share_read_failed?: boolean;
    };
    type WorkerBridge = (action: string, payload?: object) => Promise<Info>;
    type Action = 'preview' | 'install' | 'share' | 'start' | 'stop' | 'uninstall';
    const shareLimit = 16;
    let { active }: {active: boolean} = $props();
    const service = (window as Window & {NolaDesktop?: {workerService?: WorkerBridge}}).NolaDesktop?.workerService;
    let status = $state<Info | null>(null);
    let preview = $state<Info | null>(null);
    // Only explicit edits live in the WebView. Saved approvals and the current
    // catalog come from the worker and must match by both identity and revision.
    let shareDraft = $state<BotRef[] | null>(null);
    let sharingOpen = $state(false);
    let sharingSummary = $state<HTMLElement>();
    let address = $state('');
    let code = $state('');
    let tasks = $state('models');
    let slots = $state(1);
    let busy = $state(false);
    let confirming = $state(false);
    let readFailed = $state(false);
    let issue = $state('');
    let addressField = $state<HTMLInputElement>();
    let codeField = $state<HTMLInputElement>();
    let reviewHeading = $state<HTMLHeadingElement>();
    let lastComposition = 0;
    let confirmation = $state<ConfirmationHandle>();
    let poll: VisiblePoll | undefined;
    const info = $derived(preview ?? status);
    const validCode = $derived(address.trim() !== '' && /^[0-9]{8}$/.test(code));
    const validSlots = $derived(Number.isInteger(slots) && slots >= 1 && slots <= 32 && (tasks === 'models' || slots === 1));
    const scope = $derived(preview ? tasks : status?.tasks);
    const workerModel = $derived(info?.source === 'worker' && (scope === 'models' || scope === 'all'));
    const canEditBots = $derived(workerModel && !info?.share_read_failed && Array.isArray(info?.available_bots)
        && (!!preview || (!!status?.desktop && !status.enabled && !status.running)));
    const available = $derived(info?.available_bots ?? []);
    const updatedTime = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium', timeStyle: 'short' }));
    const approved = $derived(preview ? [] : status?.shared_bots ?? []);
    const changed = $derived(approved.filter(bot => bot.changed || (canEditBots && !includesBot(available, bot))));
    const missing = $derived(canEditBots ? changed.filter(old => !available.some(bot => bot.id === old.id)) : []);
    const selected = $derived(canEditBots
        ? available.filter(bot => includesBot(shareDraft ?? approved, bot))
        : approved);
    const edited = $derived(!preview && shareDraft !== null && (info?.share_read_failed ||
        (canEditBots && (selected.length !== approved.length || selected.some(bot => !includesBot(approved, bot))))));
    const canSave = $derived(canEditBots && !preview && (edited || (sharingOpen && changed.length > 0))
        && !!status?.fingerprint && selected.length <= shareLimit);

    function includesBot(list: (BotRef & { changed?: boolean })[], bot: BotRef) {
        return list.some(item => !item.changed && item.id === bot.id && item.revision === bot.revision);
    }

    function refs(bots: WorkerBot[]): BotRef[] {
        return bots.map(({ id, revision }) => ({ id, revision }));
    }

    function toggleBot(bot: WorkerBot, checked: boolean) {
        if (busy || readFailed || !canEditBots || (checked && selected.length >= shareLimit)) return;
        const next = checked ? [...selected, bot] : selected.filter(other => other.id !== bot.id);
        shareDraft = next.length === approved.length && next.every(item => includesBot(approved, item)) ? null : refs(next);
        if (issue === 'shareFailed') issue = '';
    }

    function discardEdits() {
        shareDraft = null;
        if (issue === 'shareFailed') issue = '';
    }

    function retrySharing() {
        if (preview) void run('preview');
        else {
            if (issue === 'shareFailed') issue = '';
            void poll?.refresh();
        }
    }

    function closeForm() {
        code = '';
        preview = null;
        shareDraft = null;
        sharingOpen = false;
        issue = '';
    }

    $effect(() => {
        if (!active || !service || busy || preview || confirming) return;
        const current = pollWhileVisible<Info>({
            read: () => service('status'),
            update(value) {
                if (typeof value?.installed !== 'boolean') throw new Error();
                readFailed = false;
                const previous = status?.shared_bots ?? [];
                const incoming = value.shared_bots ?? [];
                if (shareDraft && (value.fingerprint !== status?.fingerprint || value.host !== status?.host
                    || value.enabled || value.running || !value.desktop || value.source !== status?.source
                    || value.tasks !== status?.tasks || incoming.length !== previous.length
                    || incoming.some(bot => !previous.some(old => old.id === bot.id && old.revision === bot.revision)))) {
                    // Never replay an edit after the profile changed in another settings view.
                    shareDraft = null;
                    if (value.installed) issue = 'shareFailed';
                } else if (shareDraft && value.available_bots && !value.share_read_failed) {
                    // A Bot edited since it was selected is no longer an approved revision.
                    const current = value.available_bots;
                    const valid = shareDraft.filter(bot => includesBot(current, bot));
                    if (valid.length !== shareDraft.length) {
                        shareDraft = valid;
                        issue = 'shareFailed';
                    }
                }
                status = value;
                if (status.installed && code) closeForm();
                if (issue === 'workerStartFailed' && status.connected) issue = '';
            },
            failed: () => { readFailed = true; },
            interval: () => readFailed ? 5000 : !status?.enabled ? 30000 : status.connected ? 10000 : 3000,
            topics: ['devices', 'agents'],
        });
        poll = current;
        return () => { current.stop(); poll = undefined; };
    });

    async function editAddress() {
        issue = '';
        await tick();
        addressField?.focus();
    }

    function next(event: KeyboardEvent) {
        if (event.key !== 'Enter' || isImeComposingKeyEvent(event, lastComposition)) return;
        event.preventDefault();
        if (event.currentTarget === addressField) codeField?.focus();
        else if (validCode) void run('preview');
    }

    async function remove() {
        if (!active || !status?.desktop || busy || confirming || readFailed || !confirmation) return;
        confirming = true;
        const accepted = await confirmation.ask({
            title: t($locale, 'verifyRuntime.workerRemove'),
            description: t($locale, 'verifyRuntime.removeWarning'),
            details: [{label: t($locale, 'verifyRuntime.workerHost'), value: status.host ?? ''}],
            confirmLabel: t($locale, 'verifyRuntime.workerRemove'),
            cancelLabel: t($locale, 'verifyRuntime.workerCancel'),
            destructive: true,
        });
        confirming = false;
        if (accepted && active) await run('uninstall');
    }

    async function run(action: Action) {
        if (!active || !service || busy || confirming || readFailed) return;
        const pairing = action === 'preview' || action === 'install';
        if (pairing && !validCode) return;
        if (action === 'install' && (!preview || !validSlots)) return;
        if ((action === 'share' && !canSave) || (action === 'start' && edited)) return;
        poll?.cancel();
        busy = true;
        issue = '';
        try {
            const payload = action === 'share' ? {
                fingerprint: status?.fingerprint, share_bots: refs(selected),
            } : pairing ? {
                address: address.trim(), code, fingerprint: preview?.fingerprint, source: preview?.source, slots, tasks,
                ...(action === 'install' && canEditBots ? { share_bots: refs(selected) } : {}),
            } : undefined;
            const result = await service(action, payload);
            if (action === 'preview') {
                if (!result?.source || !['host', 'worker', 'delegated'].includes(result.source) || !result.host ||
                    !/^[0-9a-f]{64}$/i.test(result.fingerprint ?? '')) throw new Error();
                if (preview) {
                    if (preview.fingerprint !== result.fingerprint || preview.source !== result.source || preview.host !== result.host) throw new Error();
                    preview = result;
                } else {
                    shareDraft = null;
                    preview = result;
                    tasks = 'models';
                    slots = result.slots ?? 1;
                    await tick();
                    reviewHeading?.focus();
                }
            } else {
                shareDraft = null;
                status = result;
                if (action === 'share' && active) {
                    pushToast(t($locale, 'remote.saved'), 'success');
                    await tick();
                    sharingSummary?.focus({ preventScroll: true });
                }
                if (action === 'install') {
                    closeForm();
                    try { status = await service('start'); }
                    catch { issue = 'workerStartFailed'; }
                }
            }
        } catch {
            issue = action === 'preview' ? 'workerPreviewFailed' : action === 'install' ? 'workerInstallFailed'
                : action === 'share' ? 'shareFailed' : 'workerChangeFailed';
            if (pairing) {
                code = '';
                preview = null;
                shareDraft = null;
                await tick();
                if (active) codeField?.focus();
            }
        } finally {
            busy = false;
        }
    }
</script>

{#snippet botInfo(bot: WorkerBot, note?: 'shareChanged' | 'shareMissing')}
    <span class="bot-info">
        <strong dir="auto">{bot.name}</strong>
        {#if note}<span class="bot-change">{t($locale, 'verifyRuntime.' + note)}</span>{/if}
        {#if bot.duty}<span class="bot-duty" dir="auto">{bot.duty}</span>{/if}
        <span class="bot-id" title={bot.id + ' · ' + bot.revision}>
            {#if Number.isFinite(new Date(bot.revision).getTime())}
                {t($locale, 'verifyRuntime.shareUpdated', { time: updatedTime.format(bot.revision) })}
            {:else}
                <bdi>{bot.id}</bdi>
            {/if}
        </span>
    </span>
{/snippet}

{#snippet botSharing()}
    {#if workerModel && info?.share_read_failed}
        <div class="problem" role="alert">
            <span>{t($locale, 'verifyRuntime.shareReadFailed')}</span>
            {#if edited}<button type="button" disabled={busy} onclick={discardEdits}>{t($locale, 'verifyRuntime.workerCancel')}</button>{/if}
            <button type="button" disabled={busy || readFailed} onclick={retrySharing}>{t($locale, 'verifyRuntime.refresh')}</button>
        </div>
    {/if}
    {#if canEditBots || (workerModel && !preview && Array.isArray(status?.shared_bots))}
        <details class="bot-share" data-testid="worker-bot-sharing" bind:open={sharingOpen}>
            <summary class="disclosure-toggle" bind:this={sharingSummary}>
                <span class="bot-title">
                    <strong>{t($locale, 'verifyRuntime.shareBots')}</strong>
                    {#if edited}<span>{t($locale, 'botEditor.unsaved')}</span>
                    {:else if changed.length}<span class="bot-change">{t($locale, changed.length === missing.length ? 'verifyRuntime.shareMissing' : 'verifyRuntime.shareChanged')}</span>{/if}
                </span>
                <span class="bot-count" aria-live="polite">
                    {selected.length || edited || changed.length ? `${selected.length} / ${shareLimit}` : t($locale, 'verifyRuntime.shareNone')}
                </span>
            </summary>
            <div class="bot-body">
                <p>{t($locale, 'verifyRuntime.shareBotsIntro')}</p>
                {#if !canEditBots && status?.desktop && (status.enabled || status.running)}
                    <p>{t($locale, 'verifyRuntime.shareStopHint')}</p>
                {/if}
                {#if canEditBots}
                    {#if !available.length}<p>{t($locale, 'verifyRuntime.shareUnavailable')}</p>{/if}
                    {#if selected.length >= shareLimit}
                        <p role="status">{t($locale, 'verifyRuntime.shareLimit')}</p>
                    {/if}
                {/if}
                <div class="bot-list">
                    {#if canEditBots}
                        {#each available as bot (bot.id)}
                            {@const checked = includesBot(selected, bot)}
                            <label class="bot-row">
                                <input type="checkbox" {checked} disabled={busy || readFailed || (!checked && selected.length >= shareLimit)}
                                    onchange={event => toggleBot(bot, event.currentTarget.checked)} />
                                {@render botInfo(bot, !checked && changed.some(old => old.id === bot.id) ? 'shareChanged' : undefined)}
                            </label>
                        {/each}
                        {#each missing as bot (bot.id)}
                            <div class="bot-row">{@render botInfo(bot, 'shareMissing')}</div>
                        {/each}
                    {:else}
                        {#each approved as bot (bot.id)}
                            <div class="bot-row">{@render botInfo(bot, bot.changed ? 'shareChanged' : undefined)}</div>
                        {/each}
                    {/if}
                </div>
            </div>
        </details>
        {#if canSave}
            <div class="actions">
                {#if edited}<button type="button" disabled={busy} onclick={discardEdits}>{t($locale, 'verifyRuntime.workerCancel')}</button>{/if}
                <button type="button" class="primary" disabled={busy || readFailed} onclick={() => run('share')}>
                    {t($locale, 'verifyRuntime.shareSave')}
                </button>
            </div>
        {/if}
    {/if}
{/snippet}

{#if service}
<section class="card worker" aria-busy={busy} data-testid="desktop-worker">
    <div class="heading">
        <h2><PrototypeIcon name="host" size={20} />{t($locale, 'verifyRuntime.workerTitle')}</h2>
        {#if busy || !status && !readFailed}<span role="status" class="muted">{t($locale, 'remote.loading')}</span>{/if}
    </div>
    {#if readFailed || (issue && !(issue === 'shareFailed' && info?.share_read_failed))}
        <div class="problem" role="alert">
            <span>{t($locale, 'verifyRuntime.' + (readFailed ? 'workerCheckFailed' : issue))}</span>
            {#if readFailed || issue === 'shareFailed'}
                <button type="button" onclick={retrySharing}>{t($locale, 'verifyRuntime.refresh')}</button>
            {/if}
        </div>
    {/if}
    {#if status?.installed}
        <label class="switch-row">
            <span class:connected={status.connected} class="connection">
                {t($locale, status.desktop === false ? 'verifyRuntime.workerManaged' : status.connected ? 'verifyRuntime.workerOnline' : status.enabled ? 'verifyRuntime.workerWaiting' : 'verifyRuntime.workerStopped')}
            </span>
            <input type="checkbox" role="switch" disabled={busy || readFailed || !status.desktop || edited} checked={status.enabled}
                onchange={event => { event.currentTarget.checked = !!status?.enabled; void run(status?.enabled ? 'stop' : 'start'); }} />
        </label>
    {:else if status && !preview}
        <p>{t($locale, 'verifyRuntime.workerIntro', {
            path: [t($locale, 'settings.connections.tabTitle'), t($locale, 'settings.connections.nav.workerPairing'),
                t($locale, 'settings.connections.share.kind.workerTitle')].join(' → '),
        })}</p>
        <div class="pair-inputs">
            <label>
                {t($locale, 'verifyRuntime.workerHost')}
                <input bind:this={addressField} maxlength="128" placeholder="192.168.1.2:42351" autocomplete="off"
                    autocapitalize="none" spellcheck="false" bind:value={address} disabled={busy} onkeydown={next}
                    oncompositionend={() => lastComposition = Date.now()} />
            </label>
            <label>
                {t($locale, 'verifyRuntime.codeLabel')}
                <input bind:this={codeField} type="password" inputmode="numeric" autocomplete="one-time-code"
                    placeholder="0000 0000" maxlength="20" value={code} disabled={busy} onkeydown={next}
                    oncompositionend={() => lastComposition = Date.now()}
                    oninput={e => { code = e.currentTarget.value = e.currentTarget.value.replace(/[^0-9]/g, '').slice(0, 8); }} />
            </label>
        </div>
        <div class="actions">
            <button type="button" class="primary" disabled={busy || readFailed || !validCode} onclick={() => run('preview')}>
                {t($locale, 'verifyRuntime.reviewPair')}
            </button>
        </div>
    {/if}

    {#if info?.source}
        <div class="worker-detail">
            <span>{t($locale, 'verifyRuntime.workerHost')}</span><b>{info.host}</b>
        </div>
        <div class="worker-detail">
            <span>{t($locale, 'verifyRuntime.modelSource')}</span>
            <b>{t($locale, 'verifyRuntime.' + info.source + 'Model')}</b>
        </div>
        <div class="fingerprint">
            <h3 tabindex="-1" bind:this={reviewHeading}>
                <PrototypeIcon name="shield" size={16} />{t($locale, 'verifyRuntime.workerPin')}
            </h3>
            <code dir="ltr">{info.fingerprint}</code>
            {#if preview}<p>{t($locale, 'verifyRuntime.checkPin')}</p>{/if}
        </div>
        {#if preview}
            <div class="pair-inputs">
                <label>
                    {t($locale, 'verifyRuntime.taskScope')}
                    <select bind:value={tasks} disabled={busy} onchange={e => {
                        if (e.currentTarget.value !== 'models') slots = 1;
                        if (e.currentTarget.value === 'commands') discardEdits();
                    }}>
                        <option value="models">{t($locale, 'verifyRuntime.modelsOnly')}</option>
                        <option value="commands">{t($locale, 'verifyRuntime.commandsOnly')}</option>
                        <option value="all">{t($locale, 'verifyRuntime.bothTasks')}</option>
                    </select>
                </label>
                <label>
                    {t($locale, 'verifyRuntime.workerSlots')}
                    <input type="number" min="1" max="32" disabled={busy || tasks !== 'models'} bind:value={slots} aria-invalid={!validSlots} />
                </label>
            </div>
            {#if tasks !== 'models'}<p>{t($locale, 'verifyRuntime.sandboxNote')}</p>{/if}
            {#if tasks !== 'commands'}
                <p class:warning={info.source === 'delegated'}>{t($locale, info.source === 'worker' ? 'verifyRuntime.workerNoteWindows' : 'verifyRuntime.' + info.source + 'Note')}</p>
            {/if}
            {@render botSharing()}
            <p>{t($locale, 'verifyRuntime.workerAuto')}</p>
            <div class="actions">
                <button type="button" disabled={busy} onclick={() => { closeForm(); void editAddress(); }}>
                    {t($locale, 'verifyRuntime.workerCancel')}
                </button>
                <button type="button" class="primary" disabled={busy || !validSlots || readFailed} onclick={() => run('install')}>
                    {t($locale, 'verifyRuntime.workerEnable')}
                </button>
            </div>
        {:else}
            <div class="worker-detail">
                <span>{t($locale, 'verifyRuntime.taskScope')}</span>
                <b>{t($locale, info.tasks === 'commands' ? 'verifyRuntime.commandsOnly' : info.tasks === 'all' ? 'verifyRuntime.bothTasks' : 'verifyRuntime.modelsOnly')}</b>
            </div>
            <div class="worker-detail">
                <span>{t($locale, 'verifyRuntime.workerSlots')}</span><b>{info.slots}</b>
            </div>
            {@render botSharing()}
            {#if info.desktop}
                <div class="actions">
                    <button type="button" class="danger" disabled={busy || readFailed} onclick={remove}>
                        {t($locale, 'verifyRuntime.workerRemove')}
                    </button>
                </div>
            {/if}
        {/if}
    {/if}
</section>
<ConfirmationDialog bind:this={confirmation} />
{/if}

<style>
    .worker { display: grid; padding: 18px; border-radius: var(--panel-radius); border: 0; background: var(--group-bg); container-type: inline-size; gap: 14px; grid-template-columns: minmax(0, 1fr); }
    .heading, .switch-row, .worker-detail, .actions, .problem {
        display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap;
    }
    h2, h3, .connection { display: flex; align-items: center; gap: 8px; }
    h3 { font-size: .9375rem; font-weight: 600; margin: 0; }
    h3:focus { outline: none; }
    p { margin: 0; line-height: 1.55; }
    .pair-inputs { display: grid; grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr); gap: 14px; }
    .pair-inputs label { display: grid; align-content: end; gap: 6px; min-width: 0; font-size: .9375rem; }
    input:not([type=checkbox]), select { min-width: 0; width: 100%; min-height: 44px; box-sizing: border-box; }
    input:not([type=checkbox]) { font-family: ui-monospace, Consolas, monospace; }
    input[type=password] { letter-spacing: 0.18em; }
    .actions { justify-content: flex-end; }
    .problem, .fingerprint { border-radius: 12px; padding: 12px 14px; }
    .problem { background: var(--danger-bg); color: var(--danger); }
    .problem span { flex: 1 1 200px; }
    .fingerprint { display: grid; gap: 8px; background: var(--input-bg); border: 1px solid var(--row-divider); }
    .fingerprint code { white-space: normal; overflow-wrap: anywhere; line-height: 1.5; user-select: text; font-size: .9375rem; }
    .worker-detail span { color: var(--content); font-size: .9375rem; }
    .worker-detail b { overflow-wrap: anywhere; font-weight: 550; }
    .connection::before { content: ''; width: 8px; height: 8px; border-radius: 50%; background: var(--muted); }
    .connection.connected::before { background: var(--success); }
    .warning { color: var(--content); background: color-mix(in srgb, var(--warning) 12%, var(--surface)); border-radius: 12px; padding: 12px; }
    .bot-share { min-width: 0; font-size: .9375rem; color: var(--content); overflow-wrap: anywhere; }
    .bot-share summary {
        width: 100%; display: flex; cursor: pointer; align-items: center; gap: 10px; box-sizing: border-box;
        min-height: 44px; padding: 10px 12px; border-radius: var(--field-radius); background: var(--input-bg);
    }
    .bot-share summary:hover, label.bot-row:hover { background: var(--row-hover); }
    .bot-title { display: flex; flex: 1; flex-wrap: wrap; gap: 4px 10px; }
    .bot-count { max-width: 44%; text-align: end; font-variant-numeric: tabular-nums; }
    .bot-body, .bot-info { display: grid; gap: 4px; min-width: 0; }
    .bot-body { padding-top: 10px; gap: 8px; }
    .bot-list { max-height: min(48vh, 26rem); overflow-y: auto; }
    .bot-row {
        display: flex; align-items: flex-start; gap: 10px; padding: 10px 6px;
        border-top: 1px solid var(--row-divider); line-height: 1.45;
    }
    label.bot-row { cursor: pointer; }
    .bot-row input[type=checkbox] { width: 17px; height: 17px; min-height: 0; margin: 2px 0 0; }
    .bot-duty { white-space: pre-wrap; }
    .bot-id { font-size: .8125rem; color: var(--muted); user-select: text; }
    .bot-change { font-weight: 550; color: var(--content); }
    @container (max-width: 445px) {
        .pair-inputs { grid-template-columns: minmax(0, 1fr); gap: 12px; }
        .actions button { flex: 1 0 auto; max-width: 100%; white-space: normal; }
    }
</style>
