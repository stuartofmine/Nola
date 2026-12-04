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
        request = undefined;
        const target = opener;
        opener = null;
        gate.settle(accepted);
        if (target?.isConnected) target.focus({ preventScroll: true });
    }

    function cancel(event: Event) { event.preventDefault(); finish(false); }
    onDestroy(() => gate.settle(false));
</script>

<dialog use:ownDialog use:portal use:dialogBackdropDismiss={() => finish(false)} bind:this={dialog} aria-label={request?.title ?? t($locale, 'shell.confirm')} oncancel={cancel}>
    {#if request}
        <div class="confirmation">
            <h2>{request.title}</h2>
            <p class="muted">{request.description}</p>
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
    p { margin: 0; font-size: 0.9rem; line-height: 1.55; overflow-wrap: anywhere; }
    .actions { padding-top: 4px; gap: 10px; }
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
