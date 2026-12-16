<script lang="ts">
    import { workspaceBeforeUnload, workspaceDialog } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    import { tick } from 'svelte';
    import { modelValidationText } from '../lib/modelValidation';
    import { endpointSnapshot, endpointDirty, endpointValidationError } from '../lib/modelEndpoints';
    import type { EndpointSnapshot, EndpointDraft } from '../lib/modelEndpoints';
    import type { RemoteProfile } from '../lib/modelProfiles';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { locale, t } from '../lib/i18n';
    let { onStage }: { onStage: (id: string, draft: EndpointDraft) => void } = $props();
    let confirmation: ConfirmationHandle;
    let dialog: HTMLDialogElement;
    let snapshot = $state<EndpointSnapshot>();
    let draft = $state<EndpointDraft>();
    const dirty = $derived(!!snapshot && !!draft && endpointDirty(snapshot, draft));
    const validation = $derived(snapshot && draft ? endpointValidationError(snapshot, draft) : null);

    export function open(profiles: RemoteProfile[], id: string) {
        snapshot = endpointSnapshot(profiles, id);
        draft = { ...snapshot.draft };
        const owner = snapshot;
        void tick().then(() => {
            if (snapshot !== owner || !dialog?.isConnected || dialog.open) return;
            dialog.showModal();
            dialog.querySelector<HTMLInputElement>('input:not(:disabled)')?.focus({preventScroll: true});
        });
    }
    async function discardConfirmed() {
        return !dirty || await confirmation.ask({ title: t($locale, 'remote.endpoint_discard_title'), description: t($locale, 'remote.endpoint_discard_body'), confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true });
    }
    async function close(event?: Event) {
        event?.preventDefault();
        if (!await discardConfirmed()) return;
        dialog.close(); snapshot = undefined; draft = undefined;
    }
    function save(event: SubmitEvent) {
        event.preventDefault();
        if (!snapshot || !draft || validation || !dirty) return;
        onStage(snapshot.id, { ...draft, name: draft.name.trim(), baseURL: draft.baseURL.trim() });
        dialog.close(); snapshot = undefined; draft = undefined;
    }
    const beforeUnload = workspaceBeforeUnload(() => dirty);
</script>

<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />
<dialog use:ownDialog use:dialogBackdropDismiss={() => { void close(); }} bind:this={dialog} oncancel={close} onkeydown={event => { if (event.key === 'Escape' && !event.defaultPrevented) { event.stopPropagation(); void close(event); } }} aria-labelledby="endpoint-editor-title">
    {#if snapshot && draft}<form onsubmit={save}>
        <header><h2 id="endpoint-editor-title">{t($locale, 'remote.edit_endpoint')}</h2><p class="muted">{t($locale, 'remote.endpoint_scope', { count: snapshot.profiles.length })}</p></header>
        <fieldset>
            <label>{t($locale, 'remote.endpoint_name')}<input bind:value={draft.name} maxlength="512" required /></label>
            <label>{t($locale, 'remote.base_url')}<input type="url" bind:value={draft.baseURL} placeholder="https://api.example.com/v1" autocomplete="off" required /></label>
            <label>{t($locale, 'remote.protocol')}<select bind:value={draft.wireProtocol}>
                <option value="chat_completions">Chat Completions</option><option value="responses">Responses</option>{#if snapshot.draft.wireProtocol === 'siwc_responses'}<option value="siwc_responses">ChatGPT Responses (SIWC)</option>{/if}<option value="anthropic">Anthropic Messages</option><option value="gemini">Google Gemini</option>
            </select></label>
            <label class="toggle"><input type="checkbox" role="switch" bind:checked={draft.enabled} />{t($locale, 'remote.enable_endpoint')}</label>
        </fieldset>
        <p class="muted">{t($locale, 'remote.endpoint_key_hint')}</p>
        {#if validation}<p class="error" role="alert">{modelValidationText($locale, validation)}</p>{/if}
        <div class="actions"><button type="button" onclick={() => close()}>{t($locale, 'shell.cancel')}</button><button class="primary" disabled={!dirty || !!validation}>{t($locale, 'remote.save_endpoint')}</button></div>
    </form>{/if}
</dialog>
<style>fieldset { display: grid; gap: 16px; border: 0; padding: 0; min-width: 0; } .toggle { display: flex; align-items: center; gap: 8px; } .toggle input { width: auto; }</style>
