<script lang="ts">
    import { onMount } from 'svelte';
    import { locale, t } from '../lib/i18n';

    type Info = {
        installed: boolean; enabled: boolean; connected: boolean; desktop?: boolean;
        host?: string; fingerprint?: string; source?: 'worker' | 'host' | 'delegated'; slots?: number; tasks?: string;
    };
    type WorkerBridge = (action: string, payload?: object) => Promise<Info>;
    const service = (window as Window & {NolaDesktop?: {workerService?: WorkerBridge}}).NolaDesktop?.workerService;
    let status = $state<Info | null>(null);
    let preview = $state<Info | null>(null);
    let address = $state('');
    let code = $state('');
    let tasks = $state('models');
    let slots = $state(1);
    let busy = $state(false);
    let revision = 0;
    let removing = $state(false);
    let issue = $state('');
    const info = $derived(preview ?? status);

    async function run(action: string) {
        if (!service || busy) return;
        const request = ++revision;
        if (action !== 'status') { busy = true; issue = ''; }
        try {
            const payload = ['preview','install'].includes(action)
                ? {address, code, fingerprint: preview?.fingerprint, source: preview?.source, slots, tasks} : undefined;
            const result = await service(action, payload);
            if (request !== revision) return;
            if (action === 'preview') {
                preview = result;
                tasks = 'models';
                slots = result.slots ?? 1;
            } else {
                status = result;
                if (action === 'install') {
                    code = '';
                    preview = null;
                    status = await service('start');
                }
            }
        } catch {
            if (request !== revision) return;
            issue = 'workerError';
            if (action === 'preview') { code = ''; preview = null; }
        } finally { if (action !== 'status') { busy = false; removing = false; } }
    }

    onMount(() => {
        void run('status');
        const id = setInterval(() => { if (!preview && !removing && !document.hidden) void run('status'); }, 5000);
        return () => { clearInterval(id); };
    });
</script>

{#if service}
<section class="card worker" aria-busy={busy}>
    <h2>{t($locale, 'verifyRuntime.workerTitle')}</h2>
    {#if status?.installed}
        <label>
            {t($locale, status.desktop === false ? 'verifyRuntime.workerManaged' : status.connected ? 'verifyRuntime.workerOnline' : status.enabled ? 'verifyRuntime.workerWaiting' : 'verifyRuntime.workerStopped')}
            <input type="checkbox" role="switch" disabled={busy || !status.desktop} checked={status.enabled}
                onchange={event => { event.currentTarget.checked = !!status?.enabled; void run(status?.enabled ? 'stop' : 'start'); }} />
        </label>
    {:else if !preview}
        <p class="muted">{t($locale, 'verifyRuntime.workerIntro')}</p>
        <label>{t($locale,'verifyRuntime.workerHost')}<input maxlength="80" placeholder="192.168.1.2:42351" bind:value={address} disabled={busy}/></label>
        <label>{t($locale,'verifyRuntime.codeLabel')}<input type="password" inputmode="numeric" autocomplete="one-time-code" maxlength="8" value={code} disabled={busy}
            oninput={e => { code = e.currentTarget.value = e.currentTarget.value.replace(/[^0-9]/g,''); }}/></label>
        <div class="actions">
            <button type="button" disabled={busy || !address.trim() || code.length !== 8} onclick={() => run('preview')}>{t($locale,'verifyRuntime.reviewPair')}</button>
        </div>
    {/if}
    {#if info?.source}
        <div class="worker-detail">{t($locale,'verifyRuntime.workerHost')}<b>{info.host}</b></div>
        <div class="worker-detail">{t($locale,'verifyRuntime.workerPin')}<code>{info.fingerprint}</code></div>
        <div class="worker-detail">{t($locale,'verifyRuntime.modelSource')}<b>{t($locale, `verifyRuntime.${info.source}Model`)}</b></div>
        {#if preview}
            <label>{t($locale,'verifyRuntime.taskScope')}
                <select bind:value={tasks} disabled={busy} onchange={e => { if (e.currentTarget.value !== 'models') slots = 1; }}>
                    <option value="models">{t($locale,'verifyRuntime.modelsOnly')}</option>
                    <option value="commands">{t($locale,'verifyRuntime.commandsOnly')}</option>
                    <option value="all">{t($locale,'verifyRuntime.bothTasks')}</option>
                </select>
            </label>
            {#if tasks !== 'models'}<p class="muted">{t($locale,'verifyRuntime.sandboxNote')}</p>{/if}
            <label>{t($locale,'verifyRuntime.workerSlots')}<input type="number" min="1" max="32" disabled={tasks !== 'models'} bind:value={slots}/></label>
            {#if info.source !== 'host'}<p class="muted">{t($locale,`verifyRuntime.${info.source}Note`)}</p>{/if}
            <p class="muted">{t($locale,'verifyRuntime.workerAuto')}</p>
            <div class="actions">
                <button type="button" disabled={busy} onclick={() => {preview=null; code='';}}>{t($locale,'verifyRuntime.workerCancel')}</button>
                <button type="button" disabled={busy || !Number.isInteger(slots) || slots<1 || slots>32} onclick={() => run('install')}>{t($locale,'verifyRuntime.workerEnable')}</button>
            </div>
        {:else if info.desktop}
            <div class="worker-detail">{t($locale,'verifyRuntime.taskScope')}<b>{t($locale,info.tasks === 'commands' ? 'verifyRuntime.commandsOnly' : info.tasks === 'all' ? 'verifyRuntime.bothTasks' : 'verifyRuntime.modelsOnly')}</b></div>
            <div class="worker-detail">{t($locale,'verifyRuntime.workerSlots')}<b>{info.slots}</b></div>
            <div class="actions">
                {#if removing}<button type="button" onclick={() => removing=false}>{t($locale,'verifyRuntime.workerCancel')}</button>{/if}
                <button type="button" disabled={busy} onclick={() => removing ? run('uninstall') : removing=true}>{t($locale,removing ? 'verifyRuntime.confirmRevoke' : 'verifyRuntime.workerRemove')}</button>
            </div>
        {/if}
    {/if}
    {#if issue}<p role="alert" class="error">{t($locale,`verifyRuntime.${issue}`)}</p>{/if}
</section>
{/if}
<style>
    .worker { display: grid; gap: 12px; }
    label, .worker-detail, .actions { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .actions { justify-content: flex-end; }

    code { overflow-wrap: anywhere; max-width: min(36ch, 100%); }
    input[type="number"] { width: 80px; }
    b { overflow-wrap: anywhere; font-weight: 500; }
</style>
