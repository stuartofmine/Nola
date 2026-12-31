<script lang="ts">
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { onDestroy, untrack, type Snippet } from 'svelte';
    import { errorMessage } from '../lib/api';
    import { localizedToolSummary } from '../lib/toolSummary';
    import { basenameOf } from '../lib/chatHelpers';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, localizedToolName, t } from '../lib/i18n';
    import { localizedKindLabel } from '../lib/inspectorLabels';
    import { pushToast } from '../lib/toast';
    import { listV2ConversationArtifacts, type V2Artifact, type V2Message } from '../lib/v2Chat';
    import { attachmentItemKey } from '../lib/interactionQueue';
    import { attachmentPreview, formatFileSize, previewSubtitle, type InspectorPreviewItem } from '../lib/inspectorPreview';

    let { conversationId, messages, active = true, streaming = false, actions, refreshToken = 0, onpreview }: {
        conversationId: string;
        messages: V2Message[];
        active?: boolean;
        actions?: Snippet<[boolean]>;
        streaming?: boolean;
        refreshToken?: number;
        onpreview?: (item: InspectorPreviewItem) => void;
    } = $props();

    let serverArtifacts = $state.raw<V2Artifact[]>([]);
    let loading = $state(true);
    let error = $state('');
    let copiedId = $state<string | null>(null);
    let disposed = false, loadToken = 0, loadedConversationId = '', settled = false;
    let controller: AbortController | null = null;

    interface ArtifactRow extends V2Artifact { rowKey: string; fromUser: boolean; duplicateIndex?: number }

    // Streaming text and reasoning are not inputs to file previews. The Core
    // supplies persisted records. Only merge attachments or tool results that
    // are present in the transcript before their next server refresh.
    const liveAttachmentKey = $derived.by(() => {
        if (!active || !streaming) return '';
        const last = messages.at(-1);
        return JSON.stringify([messages.length, messages[0]?.id, last?.id, last?.attachments?.length,
            last?.toolCalls?.filter(tool => tool.status === 'completed').map(tool => tool.callId)]);
    });
    const allArtifacts = $derived.by(() => {
        if (!active || !conversationId) return [];
        const persisted = serverArtifacts;
        const language = $locale;
        if (!streaming) return mergeArtifacts(persisted, language);
        liveAttachmentKey;
        return untrack(() => mergeArtifacts(persisted, language));
    });

    function mergeArtifacts(persisted: V2Artifact[], language: typeof $locale) {
        const rows: ArtifactRow[] = [];
        const byResource = new Map<string, ArtifactRow>();
        const rowKeys = new Set<string>();
        function append(artifact: V2Artifact, key: string, fromUser: boolean) {
            if (rowKeys.has(key)) return;
            rowKeys.add(key);
            const row = { ...artifact, rowKey: key, fromUser };
            rows.push(row);
            if (artifact.resource) byResource.set(artifact.id, row);
        }
        for (const art of persisted) {
            append(art, JSON.stringify([art.resource ? 'resource' : art.kind, art.seq, art.id]), !!art.resource);
        }
        for (const msg of messages) {
            for (const [index, att] of (msg.attachments ?? []).entries()) {
                const server = (att.id && byResource.get(att.id))
                    || (msg.seq != null ? byResource.get(`res-${msg.seq}-${index}`) : undefined);
                if (server) {
                    server.fromUser = msg.role === 'user';
                    if (att.text != null && server.content == null) server.content = att.text;
                    continue;
                }
                const key = attachmentItemKey(msg.id, index, att.name);
                const preview = attachmentPreview(att, conversationId);
                append({
                    id: att.id ?? key, title: att.name,
                    kind: att.mimeType.startsWith('image/') ? 'image' : 'attachment',
                    mimeType: att.mimeType, content: att.text,
                    size: att.byteCount, downloadUrl: preview.downloadUrl, imageUrl: preview.imageUrl,
                    videoUrl: preview.videoUrl, pdfUrl: preview.pdfUrl,
                    preview: att.text?.slice(0, 200), messageId: msg.id,
                }, JSON.stringify(['att', msg.id, att.id, index]), msg.role === 'user');
            }
            for (const tc of msg.toolCalls ?? []) {
                if (tc.status !== 'completed' || !tc.summary) continue;
                const args = tc.arguments && typeof tc.arguments === 'object' ? (tc.arguments as Record<string, unknown>) : null;
                const filePath = typeof args?.path === 'string' ? args.path : typeof args?.file_path === 'string' ? args.file_path : undefined;
                const write = tc.name === 'write_file';
                if (write && args?.dry_run === true) continue;
                const content = write ? (typeof args?.content === 'string' ? args.content : undefined) : localizedToolSummary(language, tc.name, tc.summary);
                if (filePath || tc.summary.length > 240) {
                    const title = filePath ? basenameOf(filePath) : localizedToolName(language, tc.name);
                    append({
                        id: tc.callId, title, kind: filePath ? 'file' : 'output', path: filePath,
                        content, preview: content?.slice(0, 220), messageId: msg.id,
                    }, JSON.stringify(['tool', msg.id, tc.callId]), false);
                }
            }
        }
        const sameTitle = new Map<string, ArtifactRow>();
        for (const row of rows) {
            const prior = sameTitle.get(row.title);
            if (prior) {
                prior.duplicateIndex ??= 1;
                row.duplicateIndex = prior.duplicateIndex + 1;
            }
            sameTitle.set(row.title, row);
        }
        return rows;
    }

    const generatedArtifacts = $derived(allArtifacts.filter(art => !art.fromUser));
    const userAttachments = $derived(allArtifacts.filter(art => art.fromUser));

    async function load(id: string) {
        controller?.abort();
        controller = new AbortController();
        const { signal } = controller;
        const token = ++loadToken;
        loading = !settled; error = '';
        try {
            const items = await listV2ConversationArtifacts(id, signal);
            if (!disposed && !signal.aborted && conversationId === id && loadToken === token) serverArtifacts = items;
        } catch (cause) {
            if (!disposed && !signal.aborted && conversationId === id && loadToken === token) error = errorMessage(cause);
        } finally {
            if (!disposed && loadToken === token) { loading = false; settled = true; }
        }
    }

    let copyTimer: ReturnType<typeof setTimeout> | undefined;
    async function copyArtifact(art: ArtifactRow) {
        const owner = conversationId;
        const copied = await copyTextToClipboard(art.content ?? art.preview ?? art.path ?? art.title);
        if (disposed || owner !== conversationId) return;
        if (!copied) {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        clearTimeout(copyTimer);
        copiedId = art.rowKey;
        copyTimer = setTimeout(() => { copiedId = null; }, 1600);
    }

    function displayTitle(art: ArtifactRow): string {
        return art.duplicateIndex ? art.title + ' · ' + art.duplicateIndex : art.title;
    }

    function openPreview(art: ArtifactRow) {
        const kind = art.imageUrl ? 'image' : art.videoUrl ? 'video' : art.pdfUrl ? 'pdf' : art.kind === 'file' ? 'file' : 'text';
        onpreview?.({
            title: displayTitle(art),
            subtitle: previewSubtitle(art.title, art.mimeType, art.size, art.path, localizedKindLabel($locale, art.kind)),
            downloadUrl: art.downloadUrl,
            kind, mimeType: art.mimeType, path: art.path,
            imageUrl: art.imageUrl, videoUrl: art.videoUrl, pdfUrl: art.pdfUrl,
            text: kind === 'image' || kind === 'video' ? undefined : art.content ?? art.preview ?? art.path ?? '',
        });
    }

    let lastRefresh = -1;
    let lastStreaming = false;
    $effect(() => {
        const id = conversationId;
        const visible = active && Boolean(id);
        if (!visible) {
            controller?.abort();
            lastRefresh = -1;
            return;
        }
        const switched = id !== loadedConversationId;
        if (switched) {
            loadedConversationId = id;
            settled = false;
            serverArtifacts = [];
            copiedId = null;
            error = '';
        }
        const refresh = switched || lastRefresh !== refreshToken || (lastStreaming && !streaming);
        lastRefresh = refreshToken;
        lastStreaming = streaming;
        if (refresh) void load(id);
    });

    onDestroy(() => {
        disposed = true;
        controller?.abort();
        clearTimeout(copyTimer);
    });
</script>

{#snippet artifactCard(art: ArtifactRow)}
    <li class="art-card">
        <div class="art-head">
            <strong class="art-title" title={art.path || art.title}>{art.title}</strong>
            {#if art.duplicateIndex}<span class="art-index" title={art.id}>· {art.duplicateIndex}</span>{/if}
            <span class="art-badge">{localizedKindLabel($locale, art.kind)}</span>
            {#if art.path || art.content || art.preview || (!art.downloadUrl && !art.resource)}
                <button type="button" class="art-copy-icon" class:copied={copiedId === art.rowKey} aria-label={t($locale, copiedId === art.rowKey ? 'chatInspector.copied' : 'chatInspector.copy')} title={t($locale, copiedId === art.rowKey ? 'chatInspector.copied' : 'chatInspector.copy')} onclick={() => void copyArtifact(art)}>
                    <PrototypeIcon name={copiedId === art.rowKey ? 'check' : 'copy'} size={14} />
                </button>
            {/if}
        </div>
        {#if art.path || art.size || art.createdAt}
            <div class="art-meta">
                {#if art.path && art.path !== art.title}<code>{art.path}</code>{/if}
                {#if art.size}<span>{formatFileSize(art.size)}</span>{/if}
                {#if art.createdAt}<span>{art.createdAt}</span>{/if}
            </div>
        {/if}
        {#if art.imageUrl}
            <button type="button" class="art-thumb-btn" onclick={() => openPreview(art)} aria-label={t($locale, 'chatResource.previewTitle', { name: displayTitle(art) })}>
                <img class="art-thumb" src={art.imageUrl} alt={art.title} loading="lazy" decoding="async" />
            </button>
        {:else if art.videoUrl}
            <!-- svelte-ignore a11y_media_has_caption -->
            <video class="art-thumb" src={art.videoUrl} controls playsinline preload="metadata"></video>
        {:else if art.preview || art.content}
            <pre class="art-preview">{(art.preview || art.content || '').slice(0, 240)}</pre>
        {/if}
        {#if art.resourceUnavailable}
            <p class="art-muted">{t($locale, 'chatResource.previewUnavailable')}</p>
        {/if}
        <div class="art-actions">
            {#if art.pdfUrl || art.imageUrl || art.videoUrl || art.content !== undefined || art.preview}
                <button type="button" class="art-btn art-open" aria-label={t($locale, 'chatResource.previewTitle', { name: displayTitle(art) })} onclick={() => openPreview(art)}>
                    {t($locale, art.pdfUrl ? 'chatResource.title' : art.imageUrl ? 'chatResource.imagePreview' : art.videoUrl ? 'chatResource.videoPreview' : 'chatPage.openTextReader')}
                </button>
            {/if}
            {#if art.downloadUrl}
                <a class="art-btn" href={art.downloadUrl} download={art.title} aria-label={t($locale, 'chatResource.downloadFile') + ' ' + displayTitle(art)}>{t($locale, 'chatResource.downloadFile')}</a>
            {/if}
        </div>
    </li>
{/snippet}

{#snippet artifactGroup(titleKey: string, items: ArtifactRow[], testId: string, first: boolean)}
    <div class="art-group" data-testid={testId}>
        <div class="art-group-head">
            <h3>{t($locale, titleKey)}</h3>
            <span class="art-count">{items.length}</span>
            {#if first}{@render actions?.(true)}{/if}
        </div>
        <ul class="art-list">{#each items as art (art.rowKey)}{@render artifactCard(art)}{/each}</ul>
    </div>
{/snippet}

<section class="artifacts-panel" aria-label={t($locale, 'chatInspector.artifacts')}>
    {#if error}<p class="art-error" role="alert">{error}</p>{/if}
    {#if allArtifacts.length === 0}
        <div class="art-group">
            <div class="art-group-head">
                <h3>{t($locale, 'chatInspector.generatedArtifacts')}</h3>
                {@render actions?.(true)}
            </div>
            {#if !error}<p class="art-muted">{t($locale, loading ? 'rooms.loading' : 'chatInspector.noArtifacts')}</p>{/if}
        </div>
    {:else}
        {#if generatedArtifacts.length > 0}
            {@render artifactGroup('chatInspector.generatedArtifacts', generatedArtifacts, 'inspector-generated-artifacts', true)}
        {/if}
        {#if userAttachments.length > 0}
            {@render artifactGroup('chatInspector.userAttachments', userAttachments, 'inspector-user-attachments', !generatedArtifacts.length)}
        {/if}
    {/if}
</section>

<style>
    .artifacts-panel, .art-group, .art-list, .art-card { display: flex; flex-direction: column; }
    .artifacts-panel { gap: 14px; }
    .art-group, .art-card { gap: 8px; }
    .art-group-head, .art-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .art-group-head h3 { margin-inline-end: auto; }
    .art-index { flex: none; font-variant-numeric: tabular-nums; color: var(--muted); }
    .art-count { font-size: var(--text-micro); color: var(--muted); font-variant-numeric: tabular-nums; }
    h3 { margin: 0; font-size: var(--text-detail); font-weight: 600; color: var(--content); overflow-wrap: anywhere; }
    .art-list { list-style: none; margin: 0; padding: 0 12px; border: 1px solid var(--row-divider); border-radius: var(--panel-radius); background: var(--surface); }
    .art-card { padding-block: 12px; font-size: var(--text-caption); }
    .art-card + .art-card { border-top: 1px solid var(--row-divider); }
    .art-title { min-width: 0; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; overflow-wrap: anywhere; font-size: var(--text-detail); }
    .art-badge { margin-inline-start: auto; flex: none; max-width: 38%; overflow-wrap: anywhere; padding: 2px 7px; border-radius: var(--field-radius); background: var(--row-selected); font-size: var(--text-micro); color: var(--muted); }
    .art-copy-icon { display: inline-grid; place-items: center; flex: none; width: 28px; min-width: 28px; height: 28px; min-height: 28px; padding: 0; border-radius: 7px; border: 1px solid transparent; background: transparent; box-shadow: none; color: var(--muted); cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    .art-copy-icon:hover, .art-copy-icon:focus-visible { color: var(--content); background: var(--composer-pill-hover-bg); }
    .art-copy-icon.copied { color: var(--success); }
    @media (pointer: coarse), (max-width: 760px) { .art-copy-icon { width: 44px; min-width: 44px; height: 44px; min-height: 44px; } }
    .art-meta { display: flex; flex-wrap: wrap; gap: 6px; font-size: var(--text-micro); color: var(--muted); }
    .art-meta code { overflow-wrap: anywhere; }
    .art-thumb-btn { display: block; width: 100%; padding: 0; border: 0; background: transparent; cursor: pointer; }
    .art-thumb {
        width: 100%; min-height: 72px; max-height: 150px; padding: 8px; object-fit: contain;
        border-radius: 12px; border: 1px solid var(--glass-rim); background-color: var(--surface-subtle);
        background-image:
            linear-gradient(45deg, color-mix(in srgb, var(--content) 5%, transparent) 25%, transparent 25%),
            linear-gradient(-45deg, color-mix(in srgb, var(--content) 5%, transparent) 25%, transparent 25%),
            linear-gradient(45deg, transparent 75%, color-mix(in srgb, var(--content) 5%, transparent) 75%),
            linear-gradient(-45deg, transparent 75%, color-mix(in srgb, var(--content) 5%, transparent) 75%);
        background-size: 14px 14px; background-position: 0 0, 0 7px, 7px -7px, -7px 0;
    }
    .art-preview { margin: 0; padding: 10px 12px; border-radius: var(--field-radius); background: var(--surface-subtle); font-family: var(--font-code); font-size: var(--text-caption); line-height: 1.48; max-height: 96px; overflow: hidden; white-space: pre-wrap; overflow-wrap: anywhere; color: var(--content); }
    .art-actions { display: flex; flex-wrap: wrap; gap: 6px; }
    .art-btn { display: inline-flex; justify-content: center; align-items: center; text-decoration: none;
        color: var(--content); background: var(--surface); border: 1px solid var(--glass-rim);
        min-height: var(--control-hit-size); min-width: 0; max-width: 100%; overflow-wrap: anywhere; padding: 4px 12px; font-size: var(--text-caption); border-radius: 999px; }
    .art-btn:hover { background: var(--control-hover-bg); border-color: var(--control-hover-border); }
    .art-open { font-weight: 550; background: var(--surface-subtle); }
    .art-muted { margin: 0; font-size: var(--text-caption); color: var(--muted); }
    .art-error { margin: 0; padding: 10px 12px; border-radius: 14px; border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger); font-size: var(--text-caption); }
</style>
