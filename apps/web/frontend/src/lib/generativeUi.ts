import { api } from './api.ts';
/** Core-owned projections. No A2UI wire parsing or expression evaluation here. */
export interface UiSurfaceOwner {
    authority_id: string;
    conversation_id: string;
    participant_id: string;
    context_id: string;
    originating_run_id: string;
    message_id: string;
    part_id: string;
}
export interface UiSurfaceIdentity { owner: UiSurfaceOwner; surface_id: string; generation: number }
/** A `local` action changes only what the interface shows. The model is not asked. */
export interface UiActionRef { instance_id: string; action_id: string; local?: boolean }
export interface UiNodeSnapshot {
    instance_id: string;
    component_id: string;
    component: string;
    props: Record<string, unknown>;
    slots: Record<string, string[]>;
    bindings: Record<string, string>;
    actions: Record<string, UiActionRef>;
    validation_errors: string[];
}
export interface UiSnapshot {
    identity: UiSurfaceIdentity;
    revision: number;
    catalog_id: string;
    catalog_digest: string;
    phase: 'pending' | 'ready' | 'read_only' | 'deleted';
    root_instance_id: string | null;
    nodes: Record<string, UiNodeSnapshot>;
    summary: string;
    /** Where in its reply it was written. Only on the copy that is kept with the reply. */
    place?: { text_end_utf16: number; calls_before: number } | null;
}
export type UiEdit =
    | { type: 'set'; instance_id: string; binding: string; value: unknown }
    | { type: 'delete'; instance_id: string; binding: string };
export interface UiInteraction {
    identity: UiSurfaceIdentity;
    expected_surface_revision: number;
    edits: UiEdit[];
    action: UiActionRef | null;
}
export function uiIdentityKey(identity: UiSurfaceIdentity): string {
    const owner = identity.owner;
    return JSON.stringify([owner.authority_id, owner.conversation_id, owner.participant_id,
        owner.context_id, owner.originating_run_id, owner.message_id, owner.part_id,
        identity.surface_id, identity.generation]);
}

export type UiSubmissionOutcome =
    | { status: 'committed' }
    | { status: 'rejected' | 'conflict'; message: string }
    | { status: 'unknown'; message: string };

export interface UiDraftPreviewInput {
    identity: UiSurfaceIdentity;
    expected_surface_revision: number;
    edits: UiEdit[];
    draft_generation: number;
}
export interface UiDraftPreview {
    identity: UiSurfaceIdentity;
    base_revision: number;
    draft_generation: number;
    snapshot: UiSnapshot;
}
export function validateUiDraftPreview(input: UiDraftPreviewInput, preview: UiDraftPreview): UiSnapshot {
    if (uiIdentityKey(preview.identity) !== uiIdentityKey(input.identity)
        || uiIdentityKey(preview.snapshot.identity) !== uiIdentityKey(input.identity)
        || preview.base_revision !== input.expected_surface_revision
        || preview.snapshot.revision !== input.expected_surface_revision
        || preview.draft_generation !== input.draft_generation || preview.snapshot.phase !== 'ready') {
        throw new Error('UI draft preview owner or generation mismatch');
    }
    return preview.snapshot;
}
export async function previewUiSurface(input: UiDraftPreviewInput, signal?: AbortSignal): Promise<UiDraftPreview> {
    const {preview} = await api<{preview: UiDraftPreview}>(
        `/api/chat/conversations/${encodeURIComponent(input.identity.owner.conversation_id)}/ui-surface-preview`,
        {method:'POST', body:JSON.stringify(input), signal});
    validateUiDraftPreview(input, preview);
    return preview;
}
