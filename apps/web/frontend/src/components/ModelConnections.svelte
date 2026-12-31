<script module lang="ts">
    let cachedGateway: { revision: number; enabled: boolean } = { revision: 0, enabled: false };
</script>

<script lang="ts">
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { onMount, tick } from 'svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import RefreshButton from './RefreshButton.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { api as unscopedApi } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import { pushToast } from '../lib/toast';
    import type { ConnectionInventory } from '../lib/modelConnections';
    let confirmation: ConfirmationHandle;
    let inventory = $state<ConnectionInventory>({connections: [], accounts: [], selections: []});
    let busy = $state(false);
    let failed = $state<'connections.failed' | 'connections.loadFailed' | null>(null);
    let gateway = $state({ ...cachedGateway });
    let gatewayToken = $state('');
    let tokenCopied = $state(false);
    let tokenCopyTimer: ReturnType<typeof setTimeout> | undefined;
    function attemptLabel(profileId: string) {
        const match = inventory.selections.find(item => `${item.connection_id}:${item.catalog_key}` === profileId);
        if (!match) return profileId;
        const conn = inventory.connections.find(item => item.document.connection.id === match.connection_id);
        const model = conn?.document.catalog?.models.find(item => `${item.protocol}:${item.model_id}` === match.catalog_key || item.model_id === match.catalog_key);
        return model?.display_name || conn?.document.connection.display_name || profileId;
    }
    async function copyGatewayToken() {
        if (!gatewayToken) return;
        const ok = await copyTextToClipboard(gatewayToken);
        if (!alive) return;
        if (!ok) {
            tokenCopied = false;
            pushToast(t($locale, 'diagnostics.copyFailed'), 'error');
            return;
        }
        tokenCopied = true;
        clearTimeout(tokenCopyTimer);
        tokenCopyTimer = setTimeout(() => { tokenCopyTimer = undefined; if (alive) tokenCopied = false; }, 2000);
    }
    let attempts = $state<{record: {id: string; profile_id: string; outcome: string; usage: {input_tokens?: number | null; output_tokens?: number | null} | null}}[]>([]);
    let alive = true;
    async function operation(action: () => Promise<void>) {
        if (busy) return;
        const trigger = document.activeElement;
        busy = true; failed = null;
        try { await action(); } catch { if (alive) failed = 'connections.failed'; }
        finally {
            if (alive) {
                busy = false;
                await tick();
                if (trigger instanceof HTMLElement && trigger.isConnected && document.activeElement === document.body) {
                    trigger.focus({preventScroll: true});
                }
            }
        }
    }
    async function configureGateway(revoke: boolean) {
        if (busy) return;
        if (revoke) {
            const approved = await confirmation.ask({
                title: t($locale, 'connections.revokeToken'),
                description: t($locale, 'connections.gatewayHint'),
                confirmLabel: t($locale, 'connections.revokeToken'),
                destructive: true,
            });
            if (!approved || !alive) return;
        }
        void operation(async () => {
            const value = await api<{revision: number; token?: string}>('/api/model-gateway/access', {method: 'POST', body: JSON.stringify({expected_revision: gateway.revision, revoke})});
            if (alive) { clearTimeout(tokenCopyTimer); tokenCopyTimer = undefined; gatewayToken = value.token ?? ''; tokenCopied = false; gateway = {revision: value.revision, enabled: !revoke}; cachedGateway = { ...gateway }; }
        });
    }
    function readAttempts() { void operation(async () => { inventory = await api<ConnectionInventory>('/api/model-connections'); const value = await api<typeof attempts>('/api/model-gateway/attempts'); if (alive) attempts = value; }); }
    onMount(() => { void api<typeof gateway>('/api/model-gateway/access').then(value => { if (alive) { gateway = value; cachedGateway = { ...value }; } }).catch(() => { if (alive) failed = 'connections.loadFailed'; }); return () => { alive = false; gatewayToken = ''; clearTimeout(tokenCopyTimer); tokenCopyTimer = undefined;  }; });
</script>

<ConfirmationDialog bind:this={confirmation} />
<section class="connections">
    {#if busy}<p role="status">{t($locale, 'rooms.saving')}</p>{/if}
    {#if failed}<p role="alert" class="error">{t($locale, failed)}</p>{/if}
    <section class="integrations" aria-label={t($locale, 'connections.manage')}>
        <h3>{t($locale, 'connections.manage')}</h3>
        <div class="integration-list">
            <details class="disclosure"><summary>{t($locale, 'connections.gateway')}</summary>
                <p>{t($locale, 'connections.gatewayHint')}</p><code>{typeof location === 'undefined' ? '' : location.origin}/gateway/v1</code>
                <p><button type="button" aria-label={t($locale, 'connections.issueToken')} disabled={busy} onclick={() => configureGateway(false)}>{t($locale, 'connections.issueToken')}</button>
                {#if gateway.enabled}<button type="button" class="danger" aria-label={t($locale, 'connections.revokeToken')} disabled={busy} onclick={() => configureGateway(true)}>{t($locale, 'connections.revokeToken')}</button>{/if}</p>
                {#if gatewayToken}<div class="gateway-token"><label>{t($locale, 'connections.tokenOnce')}<input readonly type="text" class="token-value" value={gatewayToken} onclick={event => event.currentTarget.select()} /></label><button type="button" aria-label={t($locale, tokenCopied ? 'shell.login.copied' : 'shell.markdown.copy')} onclick={copyGatewayToken}>{t($locale, tokenCopied ? 'shell.login.copied' : 'shell.markdown.copy')}</button></div>{/if}
            </details>
            <details class="disclosure"><summary>{t($locale, 'connections.gatewayUsage')}</summary>
                <div class="card-head"><p class="muted">{t($locale, 'connections.gatewayUsageHint')}</p><RefreshButton disabled={busy} refresh={readAttempts} /></div>
                {#each attempts as attempt (attempt.record.id)}<p>{attemptLabel(attempt.record.profile_id)} · {attempt.record.outcome} · {attempt.record.usage?.input_tokens ?? '—'} / {attempt.record.usage?.output_tokens ?? '—'}</p>{/each}
            </details>
        </div>
    </section>
</section>

<style>
    .connections { display: grid; gap: 20px; min-width: 0; }
    .integrations { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; }
    .integrations > h3 { font-size: var(--text-section); font-weight: 600; margin: 0;  }
    .integration-list {
        display: grid; grid-template-columns: minmax(0, 1fr); align-items: start;
        background: var(--group-bg); border-radius: var(--panel-radius); overflow-wrap: anywhere;
    }
    .integration-list > :global(details) { padding: 0 16px; min-width: 0; }
    .integration-list > :global(details[open]) { padding-bottom: 14px; }
    .integration-list > :global(details + details) { border-top: 1px solid var(--row-divider); }
    .integration-list > :global(details > summary) {
        display: flex; align-items: center; justify-content: space-between; gap: 10px;
        min-height: 48px; width: calc(100% + 32px); margin-inline: -16px; padding: 10px 16px;
        border-radius: var(--field-radius); background: transparent; border: 0; outline-offset: -2px;
        font-size: var(--text-panel); font-weight: 550; color: var(--content);
        transition: background-color var(--motion-fast) ease;
    }
    .integration-list > :global(details > summary:hover) { background: var(--row-hover); }
    .integration-list > :global(details > summary::after) { margin-inline-end: 2px; }
    .integration-list p { overflow-wrap: anywhere; line-height: 1.5; margin: 6px 0; }
    .integration-list p:has(button) { display: flex; flex-wrap: wrap; gap: 8px; }
    .integration-list code { user-select: text; font-size: var(--text-panel); }
    .gateway-token { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 10px; }
    .gateway-token label { flex: 1 1 240px; min-width: 0; }
    .token-value { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
</style>
