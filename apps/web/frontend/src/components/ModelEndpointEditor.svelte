<script lang="ts">
    import { api as unscopedApi } from '../lib/api';
    import { credentialPath, credentialSnapshot, isValidCredentialToken, type EndpointCredential } from '../lib/endpointCredentials';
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
    /** Name, address, key and protocol of one connection. They are saved in one step. */
    let { onSave }: { onSave: (id: string, draft: EndpointDraft, key: { apiKey?: string; clearApiKey?: boolean }) => Promise<string | null> } = $props();
    const keyFieldId = $props.id();
    let confirmation: ConfirmationHandle;
    let dialog: HTMLDialogElement;
    let snapshot = $state<EndpointSnapshot>();
    let draft = $state<EndpointDraft>();
    let secret = $state(''), showSecret = $state(false), removeKey = $state(false), busy = $state(false), error = $state('');
    /** Whether a key is saved, or undefined while that is not known. */
    let hasKey = $state<boolean>();
    let keyFailed = $state(false), retry = $state(0);
    const changesKey = $derived(!!secret.trim() || removeKey);
    const dirty = $derived(!!snapshot && !!draft && (endpointDirty(snapshot, draft) || changesKey));
    const validation = $derived(snapshot && draft ? endpointValidationError(snapshot, draft) : null);
    const keyInvalid = $derived(!!secret.trim() && !isValidCredentialToken(secret));
    const originalAddress = $derived(snapshot?.draft.baseURL ?? '');
    const protectedAddress = $derived(!!originalAddress && (originalAddress.includes('?') || !validEndpointURL(originalAddress)));
    const movesAddress = $derived(draft !== undefined && !validation && draft.baseURL.trim().replace(/\/+$/, '') !== originalAddress.replace(/\/+$/, ''));
    // The saved key belongs to the old address. It is never sent to another server.
    const needsKey = $derived(movesAddress && hasKey !== false && !changesKey);

    function updateAddress(value: string) {
        if (!draft) return;
        // Keep the exact saved route on unrelated edits. The display address is
        // never an input value, even when the user clears a replacement.
        draft.baseURL = protectedAddress && !value ? originalAddress : value;
    }
    $effect(() => {
        const id = snapshot?.id;
        if (!id) return;
        void retry;
        const request = new AbortController();
        hasKey = undefined; keyFailed = false;
        void api<EndpointCredential>(credentialPath(id), { signal: request.signal, cache: 'no-store' })
            .then(response => { if (!request.signal.aborted) hasKey = credentialSnapshot(response, id).hasCredential; })
            .catch(() => { if (!request.signal.aborted) keyFailed = true; });
        return () => request.abort();
    });

    export function open(profiles: RemoteProfile[], id: string) {
        snapshot = endpointSnapshot(profiles, id);
        draft = { ...snapshot.draft };
        secret = error = ''; showSecret = removeKey = busy = false;
        const owner = snapshot;
        void tick().then(() => {
            if (snapshot !== owner || !dialog?.isConnected || dialog.open) return;
            dialog.showModal();
            dialog.querySelector<HTMLInputElement>('input:not(:disabled)')?.focus({preventScroll: true});
        });
    }
    function finish() { dialog.close(); snapshot = undefined; draft = undefined; secret = ''; }
    async function close(event?: Event) {
        event?.preventDefault();
        if (busy) return;
        if (!dirty || await confirmation.ask({ title: t($locale, 'remote.endpoint_discard_title'), description: t($locale, 'remote.endpoint_discard_body'), confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true })) finish();
    }
    async function save(event: SubmitEvent) {
        event.preventDefault();
        if (!snapshot || !draft || busy || validation || keyInvalid || needsKey || !dirty) return;
        busy = true; error = '';
        const key = secret.trim() ? { apiKey: secret.trim() } : removeKey ? { clearApiKey: true } : {};
        error = await onSave(snapshot.id, { ...draft, name: draft.name.trim(), baseURL: draft.baseURL.trim() }, key) ?? '';
        busy = false;
        // Another window may have saved a key meanwhile. Look again, so the dialog asks for what is missing.
        if (error) retry++; else finish();
    }
    const beforeUnload = workspaceBeforeUnload(() => dirty);
</script>

<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />
<dialog class="form-dialog" data-testid="model-endpoint-edit" use:ownDialog use:dialogBackdropDismiss={() => { void close(); }} bind:this={dialog} oncancel={close} onkeydown={event => { if (event.key === 'Escape' && !event.defaultPrevented) { event.stopPropagation(); void close(event); } }} aria-labelledby="endpoint-editor-title">
    {#if snapshot && draft}<form onsubmit={save} aria-busy={busy}>
        <header class="dialog-head"><h2 id="endpoint-editor-title">{t($locale, 'remote.edit_endpoint')}</h2></header>
        <div class="dialog-body">
        <fieldset disabled={busy}>
            <label>{t($locale, 'remote.endpoint_name')}<input bind:value={draft.name} maxlength="512" required /></label>
            <label>{t($locale, 'remote.base_url')}
                {#if protectedAddress}
                    <span class="saved-route" dir="ltr">{endpointAddress(originalAddress)}</span>
                    <span>{t($locale, 'remote.keep_private_address')}</span>
                {/if}
                <input type="url" value={protectedAddress && draft.baseURL === originalAddress ? '' : draft.baseURL}
                    oninput={event => updateAddress(event.currentTarget.value)}
                    placeholder="https://api.example.com/v1" autocomplete="off" autocapitalize="none" spellcheck="false" required={!protectedAddress} />
            </label>
            <div class="key">
                <label for={keyFieldId}>{t($locale, 'remote.api_key')}</label>
                <div class="key-row">
                    <input id={keyFieldId} type={showSecret ? 'text' : 'password'} bind:value={secret} oninput={() => { removeKey = false; }}
                        autocomplete="new-password" autocapitalize="none" spellcheck="false" aria-describedby={keyFieldId + '-info'}
                        placeholder={t($locale, removeKey || hasKey === false ? 'remote.key_none' : 'remote.key_saved')} />
                    {#if secret}<button type="button" onclick={() => (showSecret = !showSecret)}>{t($locale, showSecret ? 'shell.login.hide' : 'shell.login.show')}</button>
                    {:else if hasKey}<button type="button" data-testid="endpoint-key-remove" onclick={() => (removeKey = !removeKey)}>{t($locale, removeKey ? 'shell.undo' : 'remote.key_remove')}</button>{/if}
                </div>
                <p id={keyFieldId + '-info'} class:needs-key={needsKey} data-testid={needsKey ? 'endpoint-key-bound' : undefined} role="status">
                    {t($locale, needsKey ? 'remote.endpoint_key_hint' : removeKey ? 'remote.key_removed_hint' : 'remote.api_key_placeholder')}
                </p>
                {#if keyFailed}<p class="error" role="alert">{t($locale, 'credential.loadFailed')} <button type="button" onclick={() => retry++}>{t($locale, 'credential.reload')}</button></p>{/if}
            </div>
            <label>{t($locale, 'remote.protocol')}<select bind:value={draft.wireProtocol}>
                <option value="chat_completions">Chat Completions</option><option value="responses">Responses</option>{#if snapshot.draft.wireProtocol === 'siwc_responses'}<option value="siwc_responses">ChatGPT Responses (SIWC)</option>{/if}<option value="anthropic">Anthropic Messages</option><option value="gemini">Google Gemini</option>
            </select></label>
        </fieldset>
        </div>
        <div class="dialog-foot">
            {#if error || validation || keyInvalid}<p class="error" role="alert">{error || (validation ? modelValidationText($locale, validation) : t($locale, 'credential.invalidToken'))}</p>{/if}
            <div class="actions"><button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'shell.cancel')}</button><button class="primary" disabled={busy || !dirty || !!validation || keyInvalid || needsKey}>{t($locale, busy ? 'models.saving' : 'models.save')}</button></div>
        </div>
    </form>{/if}
</dialog>
<style>
    fieldset { display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; border: 0; margin: 0; padding: 0; min-width: 0; }
    fieldset label { gap: 6px; font-size: var(--text-panel); }
    .saved-route { overflow-wrap: anywhere; }
    fieldset input, fieldset select { border-radius: var(--field-radius); }
    .key { display: grid; gap: 6px; min-width: 0; }
    .key-row { display: flex; align-items: center; gap: 8px; } .key-row input { flex: 1; min-width: 0; } .key-row button { flex: none; white-space: nowrap; }
    .key p { margin: 0; color: var(--muted); font-size: var(--text-detail); line-height: 1.45; }
    .key p.needs-key { color: var(--warning); } .key p.error { color: var(--danger); }
    .dialog-foot p { margin: 0; }
</style>
