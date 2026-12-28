<script lang="ts">
    import { workspaceDialog } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    import { onDestroy, tick } from 'svelte';
    import { ConfirmationGate } from '../lib/confirmation';
    import type { ConfirmationRequest } from '../lib/confirmation';
    import { locale, t } from '../lib/i18n';

    const gate = new ConfirmationGate();
    let request = $state<ConfirmationRequest>();
    let dialog: HTMLDialogElement;
    let cancelButton = $state<HTMLButtonElement>();
    let opener: HTMLElement | null = null;

    export async function ask(value: ConfirmationRequest): Promise<boolean> {
        const decision = gate.request();
        if (!decision) return false;
        opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        request = value;
        await tick();
        if (gate.pending) {
            try { dialog.showModal(); cancelButton?.focus(); }
            catch { finish(false); }
        }
        return decision;
    }

    // Owners may live inside a collapsed inspector. Modal content must not
    // inherit hidden/inert ancestors while showModal makes the page inert.
    function portal(node: HTMLDialogElement) {
        document.body.appendChild(node);
        return { destroy() { node.close(); node.remove(); } };
    }

    function finish(accepted: boolean) {
        if (dialog?.open) dialog.close();
        const target = opener;
        opener = null;
        gate.settle(accepted);
        if (target?.isConnected) target.focus({ preventScroll: true });
    }

    function handleClosed() {
        if (!gate.pending) request = undefined;
    }

    function cancel(event: Event) { event.preventDefault(); finish(false); }
    onDestroy(() => gate.settle(false));
</script>

<dialog use:ownDialog use:portal use:dialogBackdropDismiss={() => finish(false)} bind:this={dialog} aria-label={request?.title ?? t($locale, 'shell.confirm')} oncancel={cancel} onclose={handleClosed}>
    {#if request}
        <div class="confirmation" class:with-details={!!request.details?.length}>
            <h2>{request.title}</h2>
            <p class="muted confirmation-desc">{request.description}</p>
            {#if request.details?.length}
                <!-- svelte-ignore a11y_no_noninteractive_tabindex (The summary can scroll horizontally or vertically on a small screen.) -->
                <div class="confirmation-details" role="region" aria-label={request.title} tabindex="0">
                    <dl>
                        {#each request.details as detail}
                            <div><dt>{detail.label}</dt><dd>{detail.value}</dd></div>
                        {/each}
                    </dl>
                </div>
            {/if}
            <div class="actions">
                <button type="button" bind:this={cancelButton} onclick={() => finish(false)}>{request.cancelLabel ?? t($locale, 'shell.cancel')}</button>
                <button type="button" class:danger={request.destructive} class:primary={!request.destructive} onclick={() => finish(true)}>{request.confirmLabel}</button>
            </div>
        </div>
    {/if}
</dialog>

<style>
    dialog { max-width: 440px; }
    .confirmation { display: grid; gap: 16px; }
    h2 { margin: 0; font-size: 1.05rem; font-weight: 600; line-height: 1.35; overflow-wrap: anywhere; }
    .confirmation-desc { margin: 0; font-size: 0.92rem; line-height: 1.55; color: var(--content); overflow-wrap: anywhere; }
    .with-details { min-width: 0; grid-template-columns: minmax(0, 1fr); }
    .confirmation-details { max-height: min(42dvh, 340px); overflow: auto; overscroll-behavior: contain; border-radius: 12px; background: var(--surface-subtle); }
    dl { margin: 0; padding: 4px 14px; }
    dl div { display: grid; gap: 4px; padding-block: 10px; }
    dl div + div { border-top: 1px solid var(--hairline); }
    dt { font-size: 12px; font-weight: 550; color: var(--muted); }
    dd { margin: 0; font-size: 13px; white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.5; }
    .actions { padding-top: 4px; gap: 10px; flex-wrap: wrap; }
    .with-details .actions button { height: auto; min-height: 36px; padding-block: 6px; white-space: normal; }
    @media (pointer: coarse), (max-width: 760px) {
        .with-details .actions button { min-height: 44px; }
    }
    .actions button { border-radius: 999px; padding-inline: 18px; }
    .actions button:not(.primary):not(.danger) {
        background: var(--choice-bg);
        border-color: var(--choice-border);
        color: var(--content);
    }
    .actions button:not(.primary):not(.danger):hover:not(:disabled) {
        background: var(--choice-hover-bg);
        border-color: var(--choice-hover-border);
    }
</style>
