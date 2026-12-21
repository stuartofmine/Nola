<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import { errorMessage } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, localizedToolName, t } from '../lib/i18n';
    import { localizedKindLabel } from '../lib/inspectorLabels';
    import { pushToast } from '../lib/toast';
    import {
        listV2ConversationArtifacts,
        type V2Artifact,
        type V2Message,
    } from '../lib/v2Chat';
    import { attachmentItemKey } from '../lib/interactionQueue';
    import type { InspectorPreviewItem } from '../lib/inspectorPreview';

    let {
        conversationId,
        messages,
        refreshToken = 0,
        onpreview,
    }: {
        conversationId: string;
        messages: V2Message[];
        refreshToken?: number;
        onpreview?: (item: InspectorPreviewItem) => void;
    } = $props();

    let serverArtifacts = $state<V2Artifact[]>([]);
    let loading = $state(false);
    let error = $state('');
    let copiedId = $state<string | null>(null);
    let disposed = false;
    let controller: AbortController | null = null;
    let loadToken = 0;
    let loadedConversationId = '';

    // Structural key ignoring streaming content/reasoning deltas so allArtifacts
    // does not rebuild Sets and artifact lists at 60fps during active streaming.
    const transcriptArtifactKey = $derived.by(() => {
        let attCount = 0;
        let completedToolCount = 0;
        let lastAttKey = '';
        let lastToolKey = '';
        for (let i = 0; i < messages.length; i++) {
            const msg = messages[i];
            const atts = msg.attachments;
            if (atts && atts.length > 0) {
                attCount += atts.length;
                lastAttKey = `${msg.id}:${atts.length}:${atts[atts.length - 1].name}`;
            }
            const tcs = msg.toolCalls;
            if (tcs) {
                for (let j = 0; j < tcs.length; j++) {
                    const tc = tcs[j];
                    if (tc.status === 'completed' && tc.summary) {
                        completedToolCount++;
                        lastToolKey = `${msg.id}:${tc.callId}:${tc.summary.length}`;
                    }
                }
            }
        }
        return `${conversationId}:${messages.length}:${attCount}:${lastAttKey}:${completedToolCount}:${lastToolKey}`;
    });

    // Combine persisted server artifacts with attachment/tool outputs observed in the transcript
    const allArtifacts = $derived.by(() => {
        transcriptArtifactKey;
        const currentMessages = untrack(() => messages);
        const list: V2Artifact[] = [...serverArtifacts];
        const seen = new Set(list.map(a => `${a.title}:${a.path ?? a.id}`));
        for (const msg of currentMessages) {
            const msgAttachments = msg.attachments ?? [];
            for (let attIdx = 0; attIdx < msgAttachments.length; attIdx++) {
                const att = msgAttachments[attIdx];
                const attKey = attachmentItemKey(msg.id, attIdx, att.name);
                if (seen.has(attKey)) continue;
                seen.add(attKey);
                list.push({
                    id: `att:${attKey}`,
                    title: att.name,
                    kind: att.mimeType.startsWith('image/') ? 'image' : 'attachment',
                    mimeType: att.mimeType,
                    content: att.text,
                    preview: att.dataUrl || att.text?.slice(0, 200),
                    messageId: msg.id,
                });
            }
            for (const tc of msg.toolCalls ?? []) {
                if (tc.status !== 'completed' || !tc.summary) continue;
                const args = tc.arguments && typeof tc.arguments === 'object' ? (tc.arguments as Record<string, unknown>) : null;
                const filePath = typeof args?.path === 'string'
                    ? args.path
                    : typeof args?.file_path === 'string'
                      ? args.file_path
                      : undefined;
                const write = tc.name === 'write_file';
                if (write && args?.dry_run === true) continue;
                const content = write ? (typeof args?.content === 'string' ? args.content : undefined) : tc.summary;
                if (filePath || tc.summary.length > 240) {
                    const title = filePath || localizedToolName($locale, tc.name);
                    const key = `${title}:${tc.callId}`;
                    if (seen.has(key)) continue;
                    seen.add(key);
                    list.push({
                        id: `tc-${tc.callId}`,
                        title,
                        kind: filePath ? 'file' : 'output',
                        path: filePath,
                        content,
                        preview: content?.slice(0, 220),
                        messageId: msg.id,
                    });
                }
            }
        }
        return list;
    });

    const generatedArtifacts = $derived(
        allArtifacts.filter(art => !art.id.startsWith('att:')),
    );
    const userAttachments = $derived(
        allArtifacts.filter(art => art.id.startsWith('att:')),
    );

    async function load(id: string) {
        controller?.abort();
        controller = new AbortController();
        const signal = controller.signal;
        const token = ++loadToken;
        loading = true;
        error = '';
        try {
            const items = await listV2ConversationArtifacts(id, signal);
            if (!disposed && !signal.aborted && conversationId === id && loadToken === token) {
                serverArtifacts = items;
            }
        } catch (cause) {
            if (!disposed && !signal.aborted && conversationId === id && loadToken === token) {
                error = errorMessage(cause);
            }
        } finally {
            if (!disposed && loadToken === token) {
                loading = false;
            }
        }
    }

    async function copyArtifact(art: V2Artifact) {
        const text = art.content ?? art.preview ?? art.path ?? art.title;
        const ok = await copyTextToClipboard(text);
        if (!ok) {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        copiedId = art.id;
        setTimeout(() => {
            if (copiedId === art.id) copiedId = null;
        }, 1600);
    }

    function openPreview(art: V2Artifact) {
        const isImage = art.kind === 'image' && Boolean(art.preview?.startsWith('data:image/'));
        onpreview?.({
            title: art.title,
            subtitle: [localizedKindLabel($locale, art.kind), art.path, art.mimeType].filter(Boolean).join(' · '),
            kind: isImage ? 'image' : art.kind === 'file' ? 'file' : 'text',
            mimeType: art.mimeType,
            path: art.path,
            imageUrl: isImage ? art.preview : undefined,
            text: isImage ? undefined : art.content ?? art.preview ?? art.path ?? '',
        });
    }

    function formatSize(bytes?: number): string {
        if (!bytes) return '';
        if (bytes < 1024) return `${bytes} B`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
        return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    }

    $effect(() => {
        const id = conversationId;
        refreshToken;
        if (id !== loadedConversationId) {
            loadedConversationId = id;
            serverArtifacts = [];
            error = '';
        }
        if (id) {
            void load(id);
        } else {
            controller?.abort();
            controller = null;
            ++loadToken;
            loading = false;
        }
    });

    onDestroy(() => {
        disposed = true;
        controller?.abort();
    });
</script>

{#snippet artifactCard(art: V2Artifact)}
    <li class="art-card">
        <div class="art-head">
            <strong class="art-title" title={art.path || art.title}>{art.title}</strong>
            <span class="art-badge">{localizedKindLabel($locale, art.kind)}</span>
        </div>
        {#if art.path || art.size || art.createdAt}
            <div class="art-meta">
                {#if art.path && art.path !== art.title}<code>{art.path}</code>{/if}
                {#if art.size}<span>{formatSize(art.size)}</span>{/if}
                {#if art.createdAt}<span>{art.createdAt}</span>{/if}
            </div>
        {/if}
        {#if art.kind === 'image' && art.preview?.startsWith('data:image/')}
            <button type="button" class="art-thumb-btn" onclick={() => openPreview(art)} title={art.title}>
                <img class="art-thumb" src={art.preview} alt={art.title} />
            </button>
        {:else if art.preview || art.content}
            <pre class="art-preview">{(art.preview || art.content || '').slice(0, 240)}</pre>
        {/if}
        <div class="art-actions">
            <button type="button" class="art-btn" onclick={() => void copyArtifact(art)}>
                {copiedId === art.id ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')}
            </button>
            {#if art.content !== undefined || art.preview}
                <button type="button" class="art-btn" onclick={() => openPreview(art)}>
                    {t($locale, 'chatPage.openTextReader')}
                </button>
            {/if}
        </div>
    </li>
{/snippet}

<section class="artifacts-panel" aria-label={t($locale, 'chatInspector.artifacts')}>
    {#if error}<p class="art-error" role="alert">{error}</p>{/if}
    {#if loading && !allArtifacts.length}
        <p class="art-muted">{t($locale, 'rooms.loading')}</p>
    {:else if allArtifacts.length === 0}
        <div class="art-group">
            <h3>{t($locale, 'chatInspector.generatedArtifacts')}</h3>
            <p class="art-muted">{t($locale, 'chatInspector.noArtifacts')}</p>
        </div>
    {:else}
        <div class="art-group" data-testid="inspector-generated-artifacts">
            <div class="art-group-head">
                <h3>{t($locale, 'chatInspector.generatedArtifacts')}</h3>
                <span class="art-count">{generatedArtifacts.length}</span>
            </div>
            {#if generatedArtifacts.length === 0}
                <p class="art-muted">{t($locale, 'chatInspector.noArtifacts')}</p>
            {:else}
                <ul class="art-list">
                    {#each generatedArtifacts as art (art.id)}
                        {@render artifactCard(art)}
                    {/each}
                </ul>
            {/if}
        </div>

        {#if userAttachments.length > 0}
            <div class="art-group" data-testid="inspector-user-attachments">
                <div class="art-group-head">
                    <h3>{t($locale, 'chatInspector.userAttachments')}</h3>
                    <span class="art-count">{userAttachments.length}</span>
                </div>
                <ul class="art-list">
                    {#each userAttachments as art (art.id)}
                        {@render artifactCard(art)}
                    {/each}
                </ul>
            </div>
        {/if}
    {/if}
</section>

<style>
    .artifacts-panel {
        display: flex;
        flex-direction: column;
        gap: 14px;
    }
    .art-group {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .art-group-head {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .art-count {
        font-size: 11px;
        color: var(--muted);
        font-variant-numeric: tabular-nums;
    }
    h3 {
        margin: 0;
        font-size: 12px;
        font-weight: 600;
        text-transform: uppercase;
        letter-spacing: 0.03em;
        color: var(--muted);
    }
    .art-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .art-card {
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 14px 16px;
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--surface);
        font-size: 12px;
    }
    .art-head {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .art-title {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: 12px;
    }
    .art-badge {
        flex: none;
        padding: 2px 8px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        font-size: 10px;
        color: var(--muted);
    }
    .art-meta {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
        font-size: 11px;
        color: var(--muted);
    }
    .art-meta code {
        overflow-wrap: anywhere;
    }
    .art-thumb-btn {
        display: block;
        width: 100%;
        padding: 0;
        border: 0;
        background: transparent;
        cursor: pointer;
    }
    .art-thumb {
        width: 100%;
        min-height: 72px;
        max-height: 150px;
        padding: 8px;
        object-fit: contain;
        border-radius: 12px;
        border: 1px solid var(--glass-rim);
        background-color: var(--surface-subtle);
        background-image:
            linear-gradient(45deg, color-mix(in srgb, var(--content) 5%, transparent) 25%, transparent 25%),
            linear-gradient(-45deg, color-mix(in srgb, var(--content) 5%, transparent) 25%, transparent 25%),
            linear-gradient(45deg, transparent 75%, color-mix(in srgb, var(--content) 5%, transparent) 75%),
            linear-gradient(-45deg, transparent 75%, color-mix(in srgb, var(--content) 5%, transparent) 75%);
        background-size: 14px 14px;
        background-position: 0 0, 0 7px, 7px -7px, -7px 0;
    }
    .art-preview {
        margin: 0;
        padding: 10px 12px;
        border-radius: 12px;
        background: var(--panel);
        border: 1px solid var(--glass-rim);
        font-family: var(--font-code);
        font-size: 11px;
        line-height: 1.48;
        max-height: 96px;
        overflow: hidden;
        white-space: pre;
        color: var(--muted);
    }
    .art-actions {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }
    .art-btn {
        min-height: 28px;
        min-width: 0;
        padding: 4px 12px;
        font-size: 11.5px;
        border-radius: 999px;
    }
    .art-muted {
        margin: 0;
        font-size: 12px;
        color: var(--muted);
    }
    .art-error {
        margin: 0;
        padding: 10px 12px;
        border-radius: 14px;
        border: 1px solid var(--danger-border);
        background: var(--danger-bg);
        color: var(--danger);
        font-size: 12px;
    }
    @media (pointer: coarse), (max-width: 760px) {
        .art-btn {
            min-height: 44px;
        }
    }
</style>
