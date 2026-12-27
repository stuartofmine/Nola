<script lang="ts">
    import { tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    type Info = {
        installed: boolean; enabled: boolean; connected: boolean; desktop?: boolean;
        host?: string; fingerprint?: string; source?: 'worker' | 'host' | 'delegated'; slots?: number; tasks?: string;
    };
    type WorkerBridge = (action: string, payload?: object) => Promise<Info>;
    type Action = 'preview' | 'install' | 'start' | 'stop' | 'uninstall';
    let { active }: {active: boolean} = $props();
    const service = (window as Window & {NolaDesktop?: {workerService?: WorkerBridge}}).NolaDesktop?.workerService;
    let status = $state<Info | null>(null);
    let preview = $state<Info | null>(null);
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

    function closeForm() {
        code = '';
        preview = null;
        issue = '';
    }

    $effect(() => {
        if (!active || !service || busy || preview || confirming) return;
        const current = pollWhileVisible<Info>({
            read: () => service('status'),
            update(value) {
                if (typeof value?.installed !== 'boolean') throw new Error();
                readFailed = false;
                status = value;
                if (status.installed && code) closeForm();
                if (issue === 'workerStartFailed' && status.connected) issue = '';
            },
            failed: () => { readFailed = true; },
            interval: () => readFailed ? 5000 : !status?.enabled ? 30000 : status.connected ? 10000 : 3000,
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
        poll?.cancel();
        busy = true;
        issue = '';
        try {
            const payload = pairing ? {
                address: address.trim(), code, fingerprint: preview?.fingerprint, source: preview?.source, slots, tasks,
            } : undefined;
            const result = await service(action, payload);
            if (action === 'preview') {
                if (!result?.source || !['host', 'worker', 'delegated'].includes(result.source) || !result.host ||
                    !/^[0-9a-f]{64}$/i.test(result.fingerprint ?? '')) throw new Error();
                preview = result;
                tasks = 'models';
                slots = result.slots ?? 1;
                await tick();
                reviewHeading?.focus();
            } else {
                status = result;
                if (action === 'install') {
                    closeForm();
                    try { status = await service('start'); }
                    catch { issue = 'workerStartFailed'; }
                }
            }
        } catch {
            issue = action === 'preview' ? 'workerPreviewFailed' : action === 'install' ? 'workerInstallFailed' : 'workerChangeFailed';
            if (pairing) {
                code = '';
                preview = null;
                await tick();
                if (active) codeField?.focus();
            }
        } finally {
            busy = false;
        }
    }
</script>

{#if service}
<section class="card worker" aria-busy={busy} data-testid="desktop-worker">
    <div class="heading">
        <h2><PrototypeIcon name="host" size={20} />{t($locale, 'verifyRuntime.workerTitle')}</h2>
        {#if busy || !status && !readFailed}<span role="status" class="muted">{t($locale, 'remote.loading')}</span>{/if}
    </div>
    {#if readFailed || issue}
        <div class="problem" role="alert">
            <span>{t($locale, 'verifyRuntime.' + (readFailed ? 'workerCheckFailed' : issue))}</span>
            {#if readFailed}
                <button type="button" onclick={() => void poll?.refresh()}>{t($locale, 'verifyRuntime.refresh')}</button>
            {/if}
        </div>
    {/if}
    {#if status?.installed}
        <label class="switch-row">
            <span class:connected={status.connected} class="connection">
                {t($locale, status.desktop === false ? 'verifyRuntime.workerManaged' : status.connected ? 'verifyRuntime.workerOnline' : status.enabled ? 'verifyRuntime.workerWaiting' : 'verifyRuntime.workerStopped')}
            </span>
            <input type="checkbox" role="switch" disabled={busy || readFailed || !status.desktop} checked={status.enabled}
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
                    <select bind:value={tasks} disabled={busy} onchange={e => { if (e.currentTarget.value !== 'models') slots = 1; }}>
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
                <p class:warning={info.source === 'delegated'}>{t($locale, 'verifyRuntime.' + info.source + 'Note')}</p>
            {/if}
            <p>{t($locale, 'verifyRuntime.workerAuto')}</p>
            <div class="actions">
                <button type="button" disabled={busy} onclick={() => { preview = null; code = ''; void editAddress(); }}>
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
    @container (max-width: 445px) {
        .pair-inputs { grid-template-columns: minmax(0, 1fr); gap: 12px; }
        .actions button { flex: 1 0 auto; max-width: 100%; white-space: normal; }
    }
</style>
