<script lang="ts">
    import { api as unscopedApi } from '../lib/api';
    import { credentialPath, credentialSnapshot, type EndpointCredential } from '../lib/endpointCredentials';
    import { workspaceBeforeUnload, workspaceDialog, workspacePageApi } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { tick } from 'svelte';
    import { modelValidationText } from '../lib/modelValidation';
    import { endpointAddress, endpointSnapshot, endpointDirty, endpointValidationError, validEndpointURL } from '../lib/modelEndpoints';
    import type { EndpointSnapshot, EndpointDraft } from '../lib/modelEndpoints';
    import type { RemoteProfile } from '../lib/modelProfiles';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { locale, t } from '../lib/i18n';
    const api = workspacePageApi(unscopedApi);
    const ownDialog = workspaceDialog();
    let { onStage }: { onStage: (id: string, draft: EndpointDraft) => void } = $props();
    let confirmation: ConfirmationHandle;
    let dialog: HTMLDialogElement;
    let snapshot = $state<EndpointSnapshot>();
    let draft = $state<EndpointDraft>();
    const dirty = $derived(!!snapshot && !!draft && endpointDirty(snapshot, draft));
    const validation = $derived(snapshot && draft ? endpointValidationError(snapshot, draft) : null);
    const originalAddress = $derived(snapshot?.draft.baseURL ?? '');
    const protectedAddress = $derived(!!originalAddress && (originalAddress.includes('?') || !validEndpointURL(originalAddress)));

    function updateAddress(value: string) {
        if (!draft) return;
        // Keep the exact saved route on unrelated edits. The display address is
        // never an input value, even when the user clears a replacement.
        draft.baseURL = protectedAddress && !value ? originalAddress : value;
    }

    let savedURL = $state<string>();
    let binding = $state<'loading' | 'bound' | 'free' | 'failed'>('free');
    let retry = $state(0);
    const changeAddress = $derived(savedURL !== undefined && draft !== undefined &&
        draft.baseURL.trim().replace(/\/+$/, '') !== savedURL.replace(/\/+$/, ''));
    const checkingAddress = $derived(changeAddress && !validation);
    const addressBlocked = $derived(checkingAddress && binding !== 'free');

    // Only request metadata when the original address is about to change.
    // A stale response for a different dialog cannot unblock this edit.
    $effect(() => {
        if (!checkingAddress || !snapshot) return;
        const id = snapshot.id;
        void retry;
        const request = new AbortController();
        binding = 'loading';
        void api<EndpointCredential>(credentialPath(id), { signal: request.signal, cache: 'no-store' })
            .then(response => {
                if (request.signal.aborted) return;
                binding = credentialSnapshot(response, id).hasCredential ? 'bound' : 'free';
            })
            .catch(() => { if (!request.signal.aborted) binding = 'failed'; });
        return () => request.abort();
    });

    export function open(profiles: RemoteProfile[], id: string, savedAddress?: string) {
        savedURL = savedAddress;
        binding = savedAddress === undefined ? 'free' : 'loading';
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
        if (!snapshot || !draft || validation || addressBlocked || !dirty) return;
        onStage(snapshot.id, { ...draft, name: draft.name.trim(), baseURL: draft.baseURL.trim() });
        dialog.close(); snapshot = undefined; draft = undefined;
    }
    const beforeUnload = workspaceBeforeUnload(() => dirty);
</script>

<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />
<dialog data-testid="model-endpoint-edit" use:ownDialog use:dialogBackdropDismiss={() => { void close(); }} bind:this={dialog} oncancel={close} onkeydown={event => { if (event.key === 'Escape' && !event.defaultPrevented) { event.stopPropagation(); void close(event); } }} aria-labelledby="endpoint-editor-title">
    {#if snapshot && draft}<form onsubmit={save}>
        <header><h2 id="endpoint-editor-title">{t($locale, 'remote.edit_endpoint')}</h2><p class="muted">{t($locale, 'remote.endpoint_scope', { count: snapshot.profiles.length })}</p></header>
        <fieldset>
            <label>{t($locale, 'remote.endpoint_name')}<input bind:value={draft.name} maxlength="512" required /></label>
            <label>{t($locale, 'remote.base_url')}
                {#if protectedAddress}
                    <span class="saved-route" dir="ltr">{endpointAddress(originalAddress)}</span>
                    <span>{t($locale, 'remote.keep_private_address')}</span>
                {/if}
                <input type="url" value={protectedAddress && draft.baseURL === originalAddress ? '' : draft.baseURL}
                    oninput={event => updateAddress(event.currentTarget.value)}
                    placeholder="https://api.example.com/v1" autocomplete="off" required={!protectedAddress} />
            </label>
            <label>{t($locale, 'remote.protocol')}<select bind:value={draft.wireProtocol}>
                <option value="chat_completions">Chat Completions</option><option value="responses">Responses</option>{#if snapshot.draft.wireProtocol === 'siwc_responses'}<option value="siwc_responses">ChatGPT Responses (SIWC)</option>{/if}<option value="anthropic">Anthropic Messages</option><option value="gemini">Google Gemini</option>
            </select></label>
            <label class="toggle"><input type="checkbox" role="switch" bind:checked={draft.enabled} />{t($locale, 'remote.enable_endpoint')}</label>
        </fieldset>
        {#if checkingAddress && binding === 'bound'}
            <p class="notice" data-testid="endpoint-key-bound" role="status">{t($locale, 'remote.endpoint_key_hint')}</p>
        {:else if checkingAddress && binding === 'loading'}
            <p class="muted" role="status">{t($locale, 'credential.loading')}</p>
        {:else if checkingAddress && binding === 'failed'}
            <div class="notice error" role="alert">
                {t($locale, 'credential.loadFailed')}
                <button type="button" onclick={() => retry++}>{t($locale, 'credential.reload')}</button>
            </div>
        {/if}
        {#if validation}<p class="error" role="alert">{modelValidationText($locale, validation)}</p>{/if}
        <div class="actions"><button type="button" onclick={() => close()}>{t($locale, 'shell.cancel')}</button><button class="primary" disabled={!dirty || !!validation || addressBlocked}>{t($locale, 'remote.save_endpoint')}</button></div>
    </form>{/if}
</dialog>
<style>
    dialog { border-radius: var(--panel-radius); }
    header h2 { font-size: 1rem; }
    header p { margin: 4px 0 0; font-size: var(--text-panel); line-height: 1.5; }
    fieldset {
        display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px;
        border: 0; margin: 0; padding: 16px;
        background: var(--group-bg); border-radius: var(--panel-radius); min-width: 0;
    }
    fieldset label { gap: 6px; font-size: var(--text-panel); }
    .saved-route { overflow-wrap: anywhere; }
    fieldset input:not([role="switch"]), fieldset select { border-radius: var(--field-radius); }
    .toggle {
        display: flex; flex-direction: row-reverse; justify-content: space-between; align-items: center;
        min-height: 44px; gap: 8px; padding-top: 8px; border-top: 1px solid var(--row-divider); cursor: pointer;
    }
    .actions { border-top: 1px solid var(--row-divider); padding-top: 14px; }
    @media (max-width: 600px) { fieldset { padding: 12px; } }
</style>
