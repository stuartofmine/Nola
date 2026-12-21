<script lang="ts">
    import { untrack } from 'svelte';
    import { locale, t } from '../../../lib/i18n';
    import type { UiSnapshot, UiInteraction, UiActionRef, UiEdit, UiSubmissionOutcome } from '../../../lib/generativeUi';
    import { readUiDraftState, saveUiDraftState, restoreUiAttempt, persistUiAttempt, retireUiAttempt, draftStateFromAttempt } from '../../../lib/uiDraftSession';
    import { uiIdentityKey, previewUiSurface, validateUiDraftPreview } from '../../../lib/generativeUi';
    import { randomId } from '../../../lib/randomId';
    import type { UiDraftPreviewInput, UiDraftPreview } from '../../../lib/generativeUi';
    import { provideProjection } from './context';
    import Node from './Node.svelte';
    import '../catalog/basic/theme.css';
    let { snapshot, oninteraction, onrefresh, onpreview = previewUiSurface, readOnly = false, streaming = false }: {
        snapshot: UiSnapshot;
        readOnly?: boolean;
        streaming?: boolean;
        onpreview?: (input: UiDraftPreviewInput, signal?: AbortSignal) => Promise<UiDraftPreview>;
        onrefresh: () => Promise<void>;
        oninteraction: (input: UiInteraction, requestId: string, submittedAtMs: number) => Promise<UiSubmissionOutcome>;
    } = $props();
    const mountedIdentity = untrack(() => uiIdentityKey(snapshot.identity));
    const rememberEdits = untrack(() => !readOnly && snapshot.phase !== 'read_only' && snapshot.phase !== 'deleted');
    const restored = rememberEdits ? readUiDraftState(mountedIdentity) : undefined;
    let drafts = $state<Record<string, UiEdit>>(restored?.drafts ?? {});
    let draftRevision = $state<number | null>(restored?.revision ?? null);
    let pending = $state(false);
    let restoring = $state(rememberEdits);
    let restoreFailed = $state(false);
    let restoreRetry = $state(0);
    let composing = $state(false);
    let interacting = $state(false);
    let failure = $state('');
    let draftGeneration = $state(1);
    let validatedGeneration = $state(0);
    let previewSnapshot = $state<UiSnapshot | null>(null);
    let previewFailure = $state('');
    const draftBaseValues = new Map<string, unknown>();
    function valuesEqual(a: unknown, b: unknown): boolean {
        if (Object.is(a, b)) return true;
        if (typeof a !== 'object' || typeof b !== 'object' || !a || !b) return false;
        try { return JSON.stringify(a) === JSON.stringify(b); } catch { return false; }
    }
    const hasDrafts = $derived(Object.keys(drafts).length > 0);
    const staleDraft = $derived(hasDrafts && draftRevision !== snapshot.revision);
    const previewReady = () => !readOnly && snapshot.phase === 'ready' && (!hasDrafts || (
        draftRevision === snapshot.revision && (
            Boolean(previewFailure) ||
            (validatedGeneration === draftGeneration && previewSnapshot?.revision === snapshot.revision)
        )
    ));
    const renderedSnapshot = () => hasDrafts && !previewFailure && validatedGeneration === draftGeneration && previewSnapshot?.revision === snapshot.revision && draftRevision === snapshot.revision && previewSnapshot ? previewSnapshot : snapshot;
    const renderedRootId = $derived(renderedSnapshot().root_instance_id);
    // Drafts remain local. Only Core evaluates checks; no action or edit is
    // committed by this cancellable projection request.
    $effect(() => {
        const generation = draftGeneration;
        const revision = snapshot.revision;
        const identity = snapshot.identity;
        const edits = Object.values(drafts);
        if (!edits.length || composing || restoring || pending || unresolved || snapshot.phase !== 'ready'
            || draftRevision !== revision || uiIdentityKey(identity) !== mountedIdentity) return;
        const controller = new AbortController();
        let deadline: ReturnType<typeof setTimeout> | undefined;
        const timer = setTimeout(() => {
            previewFailure = '';
            deadline = setTimeout(() => {
                controller.abort();
                if (draftGeneration === generation && active()) {
                    validatedGeneration = 0;
                    previewFailure = t($locale, 'a2ui.previewTimeout');
                }
            }, 15000);
            const input = {identity, expected_surface_revision: revision, edits, draft_generation: generation};
            void onpreview(input, controller.signal).then(result => {
                const projected = validateUiDraftPreview(input, result);
                if (projected.catalog_digest !== snapshot.catalog_digest || projected.catalog_id !== snapshot.catalog_id) {
                    throw new Error('UI draft preview catalog mismatch');
                }
                if (!controller.signal.aborted && draftGeneration === generation && snapshot.revision === revision
                    && active() && !composing) {
                    previewSnapshot = projected;
                    validatedGeneration = generation;
                }
            }).catch(error => {
                if (!controller.signal.aborted && draftGeneration === generation) {
                    previewFailure = error instanceof Error ? error.message : String(error);
                    validatedGeneration = 0;
                }
            }).finally(() => clearTimeout(deadline));
        }, 60);
        return () => { clearTimeout(timer); clearTimeout(deadline); controller.abort(); };
    });
    let unresolved = $state<{ input: UiInteraction; requestId: string; submittedAtMs: number } | null>(restored?.unresolved ?? null);
    // Surface is keyed by the full authority identity at its mounting boundary.
    $effect(() => {
        if (rememberEdits) saveUiDraftState(mountedIdentity, {drafts, revision: draftRevision, unresolved});
    });
    $effect(() => {
        if (!rememberEdits) return;
        restoreRetry;
        let mounted = true;
        restoring = true;
        restoreFailed = false;
        void restoreUiAttempt(mountedIdentity).then(value => {
            if (!mounted) return;
            if (value) {
                const recovered = draftStateFromAttempt(value);
                drafts = recovered.drafts;
                draftRevision = recovered.revision;
                unresolved = recovered.unresolved;
            }
            failure = '';
        }).catch(error => {
            if (mounted) {
                restoreFailed = true;
                failure = error instanceof Error ? error.message : String(error);
            }
        }).finally(() => {
            if (mounted) restoring = false;
        });
        return () => { mounted = false; };
    });
    const active = () => uiIdentityKey(snapshot.identity) === mountedIdentity;
    // Anti Snap-back: when streaming snapshots advance revision for the same
    // mountedIdentity while the user is actively interacting (or while drafted
    // bindings were not overwritten by the incoming snapshot), rebase
    // draftRevision without wiping in-progress edits or snapping back controls.
    $effect(() => {
        const rev = snapshot.revision;
        const phase = snapshot.phase;
        const isInteracting = interacting || composing;
        const currentDrafts = untrack(() => drafts);
        const currentDraftRev = untrack(() => draftRevision);
        const isPending = untrack(() => pending);
        const hasUnresolved = untrack(() => unresolved !== null);
        if (
            readOnly ||
            phase !== 'ready' ||
            isPending ||
            hasUnresolved ||
            uiIdentityKey(snapshot.identity) !== mountedIdentity ||
            currentDraftRev === null ||
            currentDraftRev === rev
        ) {
            return;
        }
        const entries = Object.entries(currentDrafts);
        if (entries.length === 0) return;
        const allBindingsPresent = entries.every(([, edit]) =>
            Object.hasOwn(snapshot.nodes[edit.instance_id]?.bindings ?? {}, edit.binding)
        );
        if (!allBindingsPresent) return;
        const draftedFieldsUnchanged = entries.every(([key, edit]) =>
            draftBaseValues.has(key) &&
            valuesEqual(snapshot.nodes[edit.instance_id]?.props[edit.binding], draftBaseValues.get(key))
        );
        if (isInteracting || draftedFieldsUnchanged) {
            for (const [key, edit] of entries) {
                draftBaseValues.set(key, snapshot.nodes[edit.instance_id]?.props[edit.binding]);
            }
            draftRevision = rev;
            previewFailure = '';
            validatedGeneration = 0;
            draftGeneration++;
        }
    });
    const disabled = () => readOnly || restoring || pending || unresolved !== null || !active() || snapshot.phase !== 'ready';
    const editKey = (id: string, binding: string) => JSON.stringify([id, binding]);
    provideProjection({
        snapshot: renderedSnapshot,
        actionsDisabled: () => composing || !previewReady(),
        disabled,
        value: (id, binding, committed) => {
            if (readOnly || snapshot.phase !== 'ready') return committed;
            const draft = drafts[editKey(id, binding)];
            return draft?.type === 'set' ? draft.value : committed;
        },
        edit: (id, binding, value) => {
            if (disabled()) return;
            const key = editKey(id, binding);
            if (!draftBaseValues.has(key)) {
                draftBaseValues.set(key, snapshot.nodes[id]?.props[binding]);
            }
            draftGeneration++;
            validatedGeneration = 0;
            draftRevision ??= snapshot.revision;
            drafts = { ...drafts, [key]: { type: 'set', instance_id: id, binding, value } };
        },
        dispatch: action => { void submit(action); }
    });
    function revalidateDrafts() {
        if (disabled() || composing) return;
        const valid = Object.values(drafts).every(edit =>
            Object.hasOwn(snapshot.nodes[edit.instance_id]?.bindings ?? {}, edit.binding));
        if (!valid) {
            previewFailure = t($locale, 'a2ui.fieldsRemoved');
            return;
        }
        // The user explicitly confirms the new revision. Keep all values;
        // only Core may decide whether they are valid for this version.
        for (const [key, edit] of Object.entries(drafts)) {
            draftBaseValues.set(key, snapshot.nodes[edit.instance_id]?.props[edit.binding]);
        }
        draftRevision = snapshot.revision;
        previewFailure = '';
        previewSnapshot = null;
        validatedGeneration = 0;
        draftGeneration++;
    }
    function discardDrafts() {
        if (pending || unresolved || !active()) return;
        drafts = {};
        draftBaseValues.clear();
        draftRevision = null;
        failure = '';
        previewFailure = '';
        previewSnapshot = null;
        draftGeneration++;
        validatedGeneration = 0;
    }
    async function refresh() {
        if (pending || unresolved || !active()) return;
        pending = true;
        try { await onrefresh(); }
        catch (error) { failure = error instanceof Error ? error.message : String(error); }
        finally { pending = false; }
    }
    async function submit(action: UiActionRef) {
        if (disabled() || !previewReady()) return;
        if (composing) { failure = t($locale, 'a2ui.finishComposition'); return; }
        if (draftRevision !== null && draftRevision !== snapshot.revision) {
            failure = t($locale, 'a2ui.staleDraft');
            return;
        }
        const edits = Object.values(drafts);
        const input: UiInteraction = { identity: snapshot.identity,
            expected_surface_revision: draftRevision ?? snapshot.revision, edits, action };
        await deliver({ input, requestId: randomId(), submittedAtMs: Date.now() });
    }
    async function deliver(attempt: { input: UiInteraction; requestId: string; submittedAtMs: number }) {
        if (pending || !active()) return;
        const identity = uiIdentityKey(attempt.input.identity);
        pending = true;
        failure = '';
        unresolved = attempt;
        if (rememberEdits) saveUiDraftState(mountedIdentity, {drafts, revision: draftRevision, unresolved});
        try {
            await persistUiAttempt(mountedIdentity, attempt);
            const outcome = await oninteraction(attempt.input, attempt.requestId, attempt.submittedAtMs);
            if (identity !== uiIdentityKey(snapshot.identity) || !active()) return;
            if (outcome.status === 'committed') {
                drafts = {};
                draftBaseValues.clear();
                draftRevision = null;
                unresolved = null;
            } else {
                failure = outcome.message;
                unresolved = outcome.status === 'unknown' ? attempt : null;
            }
            if (outcome.status !== 'unknown') {
                try {
                    await retireUiAttempt(mountedIdentity, attempt);
                } catch {
                    // Best-effort cleanup; committed/rejected state is already finalized.
                }
            }
        } catch (error) {
            if (identity === uiIdentityKey(snapshot.identity) && active()) {
                failure = error instanceof Error ? error.message : String(error);
                // Lost acknowledgement: preserve the identical request and
                // payload until its receipt is reconciled, never resubmit anew.
                unresolved = attempt;
            }
        } finally {
            pending = false;
            if (rememberEdits) saveUiDraftState(mountedIdentity, {drafts, revision: draftRevision, unresolved});
        }
    }

    function trackInteraction(el: HTMLElement) {
        const start = () => { interacting = true; };
        const endPointer = () => {
            if (!el.contains(document.activeElement)) {
                interacting = false;
            }
        };
        el.addEventListener('pointerdown', start, { passive: true });
        window.addEventListener('pointerup', endPointer, { passive: true });
        window.addEventListener('pointercancel', endPointer, { passive: true });
        return {
            destroy() {
                el.removeEventListener('pointerdown', start);
                window.removeEventListener('pointerup', endPointer);
                window.removeEventListener('pointercancel', endPointer);
            }
        };
    }

</script>
<section
    use:trackInteraction
    oncompositionstart={() => (composing = true)}
    oncompositionend={() => (composing = false)}
    onfocusin={() => (interacting = true)}
    onfocusout={(e) => {
        composing = false;
        const next = e.relatedTarget;
        if (!(next instanceof globalThis.Node) || !e.currentTarget.contains(next)) {
            interacting = false;
        }
    }}
    class="nola-generative-surface a2ui-surface"
    class:a2ui-streaming={streaming || snapshot.phase === 'pending'}
    class:a2ui-settled={!streaming && !interacting && !composing && !pending && !hasDrafts && snapshot.phase !== 'pending'}
    aria-busy={pending || snapshot.phase === 'pending'}
    data-ui-surface={snapshot.identity.surface_id}
>
    {#if snapshot.phase === 'pending'}
        <p role="status">{t($locale, 'a2ui.pending')}</p>
    {:else if snapshot.phase === 'deleted'}
        <p role="status">{t($locale, 'a2ui.deleted')}</p>
    {:else if renderedRootId}
        <Node id={renderedRootId} />
    {:else if snapshot.summary}<p>{snapshot.summary}</p>{/if}
    {#if failure}<p role="alert">{failure}</p>{/if}
    {#if !readOnly && restoreFailed}<button type="button" onclick={() => restoreRetry++}>{t($locale, 'a2ui.restoreRetry')}</button>{/if}
    {#if !readOnly && snapshot.phase === 'ready' && staleDraft}<p role="status">{t($locale, 'a2ui.staleDraft')}</p>{/if}
    {#if previewFailure}<p role="alert">{t($locale, 'a2ui.previewFailed', {message: previewFailure})}</p>{/if}
    {#if !readOnly && snapshot.phase === 'ready' && (previewFailure || staleDraft)}
        <button type="button" disabled={disabled() || composing} onclick={revalidateDrafts}>{t($locale, 'a2ui.revalidate')}</button>
    {/if}
    {#if !readOnly && snapshot.phase === 'ready' && !restoring && !unresolved && (failure || draftRevision !== null && draftRevision !== snapshot.revision)}
        <div class="recovery-actions">
            <button type="button" disabled={pending} onclick={() => void refresh()}>{t($locale, 'a2ui.refresh')}</button>
            {#if Object.keys(drafts).length}
                <button type="button" disabled={pending} onclick={discardDrafts}>{t($locale, 'a2ui.discardEdits')}</button>
            {/if}
        </div>
    {/if}
    {#if !readOnly && unresolved && (snapshot.phase === 'ready' || snapshot.phase === 'pending')}<button type="button" disabled={pending} onclick={() => { if (unresolved) void deliver(unresolved); }}>{t($locale, 'a2ui.checkSubmission')}</button>{/if}
</section>
<style>
    .nola-generative-surface {
        contain: layout style paint;
        min-width: 0;
        max-width: 100%;
        --a2ui-control-height: 44px;
        --a2ui-color-surface: var(--surface);
        --a2ui-color-surface-raised: var(--panel);
        --a2ui-color-text: var(--content);
        --a2ui-color-text-muted: var(--muted);
        --a2ui-color-primary: var(--primary);
        --a2ui-color-on-primary: var(--on-accent);
        --a2ui-color-accent: var(--accent);
        --a2ui-color-border: var(--border);
        --a2ui-color-danger: var(--danger);
    }
    .nola-generative-surface.a2ui-settled {
        content-visibility: auto;
        contain-intrinsic-block-size: auto 240px;
    }
    .nola-generative-surface [role="alert"] {
        margin: 8px 0 0;
        padding: 8px 12px;
        border-radius: 10px;
        border: 1px solid var(--danger-border, color-mix(in srgb, var(--danger) 30%, transparent));
        background: var(--danger-bg, color-mix(in srgb, var(--danger) 10%, transparent));
        color: var(--a2ui-color-danger, var(--danger));
        font-size: 0.875rem;
    }
    .recovery-actions {
        display: flex;
        flex-wrap: wrap;
        gap: 8px;
        margin-top: 8px;
    }
</style>
