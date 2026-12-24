<script lang="ts">
    import { onMount } from 'svelte';
    import { api, errorMessage } from '../lib/api';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { expertAccentPalette, expertBubbleColor, expertBubbleColors } from '../lib/expertBubbleColors';
    import { locale } from '../lib/i18n';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import BotCapabilities, { type Capabilities } from './BotCapabilities.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';

    const pageLocation = workspacePageLocation();
    let tagCompositionEndMs = 0;
    let selectRequestSeq = 0;

    interface BotRecord {
        id: string;
        name: string;
        description: string;
        avatar_color?: string | null;
        avatar_image?: string | null;
        workspace_path: string;
        execution_backend?: string | null;
        model_override?: string | null;
        reasoning_effort?: string | null;
        permission_profile?: string | null;
        enabled: boolean;
        mobile_accessible?: boolean;
        tags?: string[];
        capabilities?: Capabilities;
        created_at_ms: number;
        updated_at_ms: number;
    }

    interface BotWorkspaceDocs {
        soul_md: string;
        agents_md: string;
        memory_md: string;
    }

    interface BotRecentConversation {
        conversation_id?: string;
        conversationId?: string;
        title: string;
        updated_at_ms?: number;
    }

    type ActiveTab = 'overview' | 'soul.md' | 'agents.md' | 'memory.md';

    let confirmation = $state<ConfirmationHandle>();
    let bots = $state<BotRecord[]>([]);
    let selectedBot = $state<BotRecord | null>(null);
    let docs = $state<BotWorkspaceDocs>({ soul_md: '', agents_md: '', memory_md: '' });
    let docDrafts = $state<BotWorkspaceDocs>({ soul_md: '', agents_md: '', memory_md: '' });
    let recentConversations = $state<BotRecentConversation[]>([]);
    let conversationCount = $state(0);
    let activeTab = $state<ActiveTab>('overview');
    let creating = $state(false);
    let loading = $state(false);
    let saving = $state(false);
    let notice = $state('');
    let error = $state('');
    let searchQuery = $state('');

    let formName = $state('');
    let formDescription = $state('');
    let formColor = $state<string>('blue');
    let formAvatarImage = $state<string>('');
    let avatarInputEl = $state<HTMLInputElement | null>(null);
    let cropSrc = $state<string>('');
    let cropImgW = $state(1);
    let cropImgH = $state(1);
    let cropZoom = $state(1);
    let cropOffsetX = $state(0);
    let cropOffsetY = $state(0);
    let cropDragging = $state(false);
    let cropDragStartX = 0;
    let cropDragStartY = 0;
    let cropDragOriginX = 0;
    let cropDragOriginY = 0;
    const CROP_STAGE = 240;
    let formWorkspace = $state('');
    let formBackend = $state('');
    let formModel = $state('');
    let formReasoningEffort = $state('');
    let formPermissionProfile = $state('');
    let formEnabled = $state(true);
    let formMobileAccessible = $state(false);
    let formCapabilities = $state<Capabilities>({});
    let formTags = $state<string[]>([]);
    let tagInput = $state('');
    let filterMobileOnly = $state(false);
    let filterTag = $state('');
    let advancedOpen = $state(false);

    const isZh = $derived($locale.startsWith('zh'));
    const advancedSummary = $derived.by(() => {
        const parts: string[] = [];
        if (formBackend) parts.push(formBackend);
        if (formModel.trim()) parts.push(formModel.trim());
        if (formReasoningEffort) parts.push(formReasoningEffort);
        if (formPermissionProfile) parts.push(formPermissionProfile);
        if (formTags.length) parts.push(`${formTags.length} ${isZh ? '标签' : 'tags'}`);
        if (!formEnabled) parts.push(isZh ? '已暂停' : 'paused');
        return parts.join(' · ');
    });
    const allTags = $derived.by(() => {
        const set = new Set<string>();
        for (const bot of bots) {
            for (const tag of bot.tags ?? []) {
                if (tag.trim()) set.add(tag.trim());
            }
        }
        return Array.from(set).sort((a, b) => a.localeCompare(b));
    });
    const visibleBots = $derived.by(() => {
        const q = searchQuery.trim().toLowerCase();
        return bots.filter(b => {
            if (filterMobileOnly && !b.mobile_accessible) return false;
            if (filterTag && !(b.tags ?? []).some(t => t.toLowerCase() === filterTag.toLowerCase())) return false;
            if (q) {
                const hay = `${b.name} ${b.description ?? ''} ${(b.tags ?? []).join(' ')}`.toLowerCase();
                if (!hay.includes(q)) return false;
            }
            return true;
        });
    });
    const accentFor = (bot: Pick<BotRecord, 'id' | 'name' | 'avatar_color'>) =>
        expertAccentPalette[expertBubbleColor('local', bot.id || bot.name || 'bot', bot.avatar_color ?? undefined)];

    const soulDirty = $derived(docDrafts.soul_md !== docs.soul_md);
    const agentsDirty = $derived(docDrafts.agents_md !== docs.agents_md);
    const memoryDirty = $derived(docDrafts.memory_md !== docs.memory_md);
    const activeDocDirty = $derived(
        activeTab === 'soul.md' ? soulDirty : activeTab === 'agents.md' ? agentsDirty : activeTab === 'memory.md' ? memoryDirty : false,
    );
    const activeDocText = $derived(
        activeTab === 'soul.md' ? docDrafts.soul_md : activeTab === 'agents.md' ? docDrafts.agents_md : activeTab === 'memory.md' ? docDrafts.memory_md : '',
    );
    const activeDocStats = $derived.by(() => {
        const text = activeDocText;
        const lines = text ? text.split('\n').length : 0;
        return { lines, chars: text.length };
    });

    function hydrateForm(bot: BotRecord | null) {
        tagInput = '';
        if (!bot) {
            formName = '';
            formDescription = '';
            formColor = 'blue';
            formAvatarImage = '';
            formWorkspace = '';
            formBackend = '';
            formModel = '';
            formReasoningEffort = '';
            formPermissionProfile = '';
            formEnabled = true;
            formMobileAccessible = false;
            formCapabilities = {};
            formTags = [];
            return;
        }
        formName = bot.name;
        formDescription = bot.description ?? '';
        formColor = bot.avatar_color || expertBubbleColor('local', bot.id || bot.name);
        formAvatarImage = bot.avatar_image ?? '';
        formWorkspace = bot.workspace_path ?? '';
        formBackend = bot.execution_backend ?? '';
        formModel = bot.model_override ?? '';
        formReasoningEffort = bot.reasoning_effort ?? '';
        formPermissionProfile = bot.permission_profile ?? '';
        formEnabled = bot.enabled !== false;
        formMobileAccessible = Boolean(bot.mobile_accessible);
        formCapabilities = { ...bot.capabilities };
        formTags = [...(bot.tags ?? [])];
    }

    function addTagFromInput() {
        const parts = tagInput.split(/[,，]/).map(s => s.trim()).filter(Boolean);
        if (!parts.length) return;
        const next = [...formTags];
        for (const p of parts) {
            if (!next.some(t => t.toLowerCase() === p.toLowerCase())) {
                next.push(p.slice(0, 32));
            }
        }
        formTags = next;
        tagInput = '';
    }

    function removeTag(tag: string) {
        formTags = formTags.filter(t => t !== tag);
    }

    async function loadBots(preferId?: string) {
        loading = true;
        error = '';
        try {
            const res = await api<{ bots: BotRecord[] }>('/api/bots');
            bots = res.bots ?? [];
            const target = preferId
                ? bots.find(b => b.id === preferId) ?? null
                : selectedBot
                  ? bots.find(b => b.id === selectedBot?.id) ?? bots[0] ?? null
                  : bots[0] ?? null;
            if (target && !creating) {
                await selectBot(target.id);
            } else if (!target) {
                selectedBot = null;
            }
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            loading = false;
        }
    }

    async function selectBot(botId: string) {
        const reqSeq = ++selectRequestSeq;
        creating = false;
        error = '';
        notice = '';
        try {
            const res = await api<{
                bot: BotRecord;
                docs: BotWorkspaceDocs;
                conversation_count?: number;
                recent_conversations?: BotRecentConversation[];
            }>(`/api/bots/${encodeURIComponent(botId)}`);
            if (reqSeq !== selectRequestSeq) return;
            selectedBot = res.bot;
            docs = res.docs ?? { soul_md: '', agents_md: '', memory_md: '' };
            docDrafts = { ...docs };
            recentConversations = res.recent_conversations ?? [];
            conversationCount = res.conversation_count ?? recentConversations.length;
            hydrateForm(res.bot);
        } catch (cause) {
            if (reqSeq !== selectRequestSeq) return;
            error = errorMessage(cause);
        }
    }

    function startCreate() {
        ++selectRequestSeq;
        creating = true;
        selectedBot = null;
        activeTab = 'overview';
        notice = '';
        error = '';
        hydrateForm(null);
    }

    function clampCropOffsets(zoom: number, x: number, y: number): { x: number; y: number } {
        const baseScale = Math.max(CROP_STAGE / Math.max(1, cropImgW), CROP_STAGE / Math.max(1, cropImgH));
        const dispW = cropImgW * baseScale * zoom;
        const dispH = cropImgH * baseScale * zoom;
        const maxX = Math.max(0, (dispW - CROP_STAGE) / 2);
        const maxY = Math.max(0, (dispH - CROP_STAGE) / 2);
        return {
            x: Math.min(Math.max(x, -maxX), maxX),
            y: Math.min(Math.max(y, -maxY), maxY),
        };
    }

    function handleAvatarFileChange(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const file = input.files?.[0];
        input.value = '';
        if (!file || !file.type.startsWith('image/')) return;
        const reader = new FileReader();
        reader.onload = () => {
            const dataUrl = String(reader.result ?? '');
            const img = new Image();
            img.onload = () => {
                cropImgW = Math.max(1, img.naturalWidth || img.width);
                cropImgH = Math.max(1, img.naturalHeight || img.height);
                cropZoom = 1;
                cropOffsetX = 0;
                cropOffsetY = 0;
                cropSrc = dataUrl;
            };
            img.src = dataUrl;
        };
        reader.readAsDataURL(file);
    }

    function onCropPointerDown(event: PointerEvent) {
        cropDragging = true;
        cropDragStartX = event.clientX;
        cropDragStartY = event.clientY;
        cropDragOriginX = cropOffsetX;
        cropDragOriginY = cropOffsetY;
        (event.currentTarget as HTMLElement)?.setPointerCapture?.(event.pointerId);
    }

    function onCropPointerMove(event: PointerEvent) {
        if (!cropDragging) return;
        const clamped = clampCropOffsets(
            cropZoom,
            cropDragOriginX + (event.clientX - cropDragStartX),
            cropDragOriginY + (event.clientY - cropDragStartY),
        );
        cropOffsetX = clamped.x;
        cropOffsetY = clamped.y;
    }

    function onCropPointerUp() {
        cropDragging = false;
    }

    function onCropZoomChange(nextZoom: number) {
        const z = Math.min(Math.max(nextZoom, 1), 4);
        const clamped = clampCropOffsets(z, cropOffsetX, cropOffsetY);
        cropZoom = z;
        cropOffsetX = clamped.x;
        cropOffsetY = clamped.y;
    }

    function confirmAvatarCrop() {
        if (!cropSrc) return;
        const img = new Image();
        img.onload = () => {
            const outSide = 200;
            const canvas = document.createElement('canvas');
            canvas.width = outSide;
            canvas.height = outSide;
            const ctx = canvas.getContext('2d');
            if (!ctx) return;
            const baseScale = Math.max(CROP_STAGE / Math.max(1, img.width), CROP_STAGE / Math.max(1, img.height));
            const totalScale = baseScale * cropZoom;
            const ratio = outSide / CROP_STAGE;
            const drawW = img.width * totalScale * ratio;
            const drawH = img.height * totalScale * ratio;
            const drawX = (outSide - drawW) / 2 + cropOffsetX * ratio;
            const drawY = (outSide - drawH) / 2 + cropOffsetY * ratio;
            ctx.drawImage(img, drawX, drawY, drawW, drawH);
            formAvatarImage = canvas.toDataURL('image/jpeg', 0.86);
            cropSrc = '';
        };
        img.src = cropSrc;
    }

    async function saveBot() {
        if (!formName.trim() || saving) return;
        saving = true;
        error = '';
        notice = '';
        try {
            const payload = {
                ...(selectedBot ? { id: selectedBot.id } : {}),
                name: formName.trim(),
                description: formDescription.trim(),
                avatar_color: formColor,
                avatar_image: formAvatarImage.trim(),
                ...(formWorkspace.trim() ? { workspace_path: formWorkspace.trim() } : {}),
                execution_backend: formBackend.trim() || null,
                model_override: formModel.trim() || null,
                reasoning_effort: formReasoningEffort.trim() || null,
                permission_profile: formPermissionProfile.trim() || null,
                enabled: formEnabled,
                mobile_accessible: formMobileAccessible,
                tags: formTags,
                capabilities: formCapabilities,
            };
            const res = await api<{ bot: BotRecord; docs: BotWorkspaceDocs }>('/api/bots', {
                method: 'POST',
                body: JSON.stringify(payload),
            });
            creating = false;
            selectedBot = res.bot;
            docs = res.docs ?? { soul_md: '', agents_md: '', memory_md: '' };
            docDrafts = { ...docs };
            hydrateForm(res.bot);
            await loadBots(res.bot.id);
            notice = isZh ? 'Bot 已保存，独立工作区与三份核心文档已就绪。' : 'Bot saved and dedicated workspace docs initialized.';
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            saving = false;
        }
    }

    async function saveActiveDoc() {
        if (!selectedBot || activeTab === 'overview' || saving) return;
        saving = true;
        error = '';
        notice = '';
        const docName = activeTab;
        const content =
            docName === 'soul.md'
                ? docDrafts.soul_md
                : docName === 'agents.md'
                  ? docDrafts.agents_md
                  : docDrafts.memory_md;
        try {
            await api(`/api/bots/${encodeURIComponent(selectedBot.id)}/docs/${encodeURIComponent(docName)}`, {
                method: 'PUT',
                body: JSON.stringify({ content }),
            });
            if (docName === 'soul.md') docs.soul_md = content;
            else if (docName === 'agents.md') docs.agents_md = content;
            else docs.memory_md = content;
            notice = isZh ? `已保存 ${docName}` : `Saved ${docName}`;
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            saving = false;
        }
    }

    async function startBotChat(bot: BotRecord) {
        if (saving) return;
        saving = true;
        error = '';
        try {
            const res = await api<{ conversationId?: string; conversation_id?: string }>(
                `/api/bots/${encodeURIComponent(bot.id)}/conversations`,
                { method: 'POST', body: JSON.stringify({}) },
            );
            const convId = res.conversationId || res.conversation_id;
            if (convId) {
                navigateWorkspace(`/chat?conversation=${encodeURIComponent(convId)}`);
            }
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            saving = false;
        }
    }

    function revertActiveDoc() {
        if (activeTab === 'soul.md') docDrafts.soul_md = docs.soul_md;
        else if (activeTab === 'agents.md') docDrafts.agents_md = docs.agents_md;
        else if (activeTab === 'memory.md') docDrafts.memory_md = docs.memory_md;
    }

    function handleKeydown(event: KeyboardEvent) {
        if (!pageLocation.active()) return;
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
            if (!creating && !selectedBot) return;
            event.preventDefault();
            if (activeTab === 'overview' || creating) {
                void saveBot();
            } else if (activeDocDirty) {
                void saveActiveDoc();
            }
        }
    }

    async function removeBot(bot: BotRecord) {
        if (saving) return;
        if (confirmation) {
            const ok = await confirmation.ask({
                title: isZh ? `移除 Bot「${bot.name}」？` : `Remove Bot "${bot.name}"?`,
                description: isZh
                    ? '仅移除 Bot 注册记录，不会删除其独立工作区目录中的 soul.md / agents.md / memory.md 文件。'
                    : 'Only unregisters this Bot. Its dedicated workspace files (soul.md, agents.md, memory.md) remain intact on disk.',
                confirmLabel: isZh ? '确认移除' : 'Remove Bot',
                destructive: true,
            });
            if (!ok) return;
        }
        saving = true;
        error = '';
        notice = '';
        try {
            await api(`/api/bots/${encodeURIComponent(bot.id)}`, { method: 'DELETE' });
            selectedBot = null;
            recentConversations = [];
            conversationCount = 0;
            notice = isZh ? `已移除 Bot「${bot.name}」（其独立工作区目录已保留）` : `Removed Bot "${bot.name}" (workspace directory preserved).`;
            await loadBots();
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            saving = false;
        }
    }

    onMount(() => {
        void loadBots();
    });
</script>

<svelte:window onkeydown={handleKeydown} />
<ConfirmationDialog bind:this={confirmation} />

<div class="bot-mgr">
    <header class="bot-header">
        <div class="bot-title-group">
            <div>
                <div class="bot-title-line">
                    <h2>{isZh ? 'Bot' : 'Bots'}</h2>
                    <span class="bot-count-badge">{bots.length}</span>
                </div>
                <p class="bot-subtitle">
                    {isZh ? '长期智能体 · 独立工作区与 soul.md / agents.md / memory.md' : 'Long-lived agents with dedicated workspaces and persistent memory'}
                </p>
            </div>
        </div>
        <div class="bot-header-actions">
            <button type="button" class="primary compact-btn" onclick={startCreate}>
                {isZh ? '+ 新建 Bot' : '+ New Bot'}
            </button>
            <button type="button" class="compact-btn" onclick={() => void loadBots()} disabled={loading}>
                {isZh ? '刷新' : 'Refresh'}
            </button>
        </div>
    </header>

    {#if notice}<p class="bot-notice" role="status">{notice}</p>{/if}
    {#if error}<p class="bot-error" role="alert">{error}</p>{/if}

    <div class="bot-layout">
        <aside class="bot-sidebar">
            {#if bots.length > 0}
                <input
                    type="search"
                    class="bot-search"
                    bind:value={searchQuery}
                    placeholder={isZh ? '搜索 Bot 名称、职责或标签…' : 'Search Bots by name, role, or tag…'}
                    aria-label={isZh ? '搜索 Bot' : 'Search Bots'}
                />
                <div class="bot-filters">
                    <button
                        type="button"
                        class="bot-filter-pill"
                        class:active={filterMobileOnly}
                        onclick={() => (filterMobileOnly = !filterMobileOnly)}
                    >
                        {isZh ? '仅看移动端可访问' : 'Mobile-accessible'}
                    </button>
                    {#each allTags as tag (tag)}
                        <button
                            type="button"
                            class="bot-filter-pill"
                            class:active={filterTag === tag}
                            onclick={() => (filterTag = filterTag === tag ? '' : tag)}
                        >
                            #{tag}
                        </button>
                    {/each}
                </div>
            {/if}
            {#if loading && bots.length === 0}
                <p class="bot-muted">{isZh ? '加载中…' : 'Loading…'}</p>
            {:else if visibleBots.length === 0 && !creating}
                <div class="bot-empty">
                    <p class="bot-muted">
                        {bots.length === 0
                            ? (isZh ? '还没有长期 Bot。创建一个拥有独立工作区与记忆的专属 Bot。' : 'No long-lived Bots yet. Create one with its own workspace and memory.')
                            : (isZh ? '当前筛选条件下没有匹配的 Bot。' : 'No Bots match the current filter.')}
                    </p>
                    {#if bots.length === 0}
                        <button type="button" class="primary compact-btn" onclick={startCreate}>
                            {isZh ? '创建第一个 Bot' : 'Create first Bot'}
                        </button>
                    {/if}
                </div>
            {:else}
                <ul class="bot-list">
                    {#each visibleBots as bot (bot.id)}
                        {@const accent = accentFor(bot)}
                        <li>
                            <button
                                type="button"
                                class="bot-item"
                                class:selected={!creating && selectedBot?.id === bot.id}
                                style:--bot-accent={accent}
                                onclick={() => void selectBot(bot.id)}
                            >
                                <span class="bot-avatar" aria-hidden="true">
                                    {#if bot.avatar_image}<img class="bot-avatar-img" src={bot.avatar_image} alt="" />{:else}{(bot.name.trim() || 'B').slice(0, 1).toUpperCase()}{/if}
                                </span>
                                <span class="bot-item-copy">
                                    <span class="bot-item-title-row">
                                        <strong>{bot.name}</strong>
                                        {#if bot.mobile_accessible}
                                            <span class="bot-mobile-badge">{isZh ? '移动端' : 'Mobile'}</span>
                                        {/if}
                                    </span>
                                    <small>{bot.description || bot.workspace_path}</small>
                                    {#if bot.tags?.length}
                                        <span class="bot-item-tags">
                                            {#each bot.tags.slice(0, 3) as t (t)}
                                                <span class="bot-tag-chip">#{t}</span>
                                            {/each}
                                        </span>
                                    {/if}
                                </span>
                            </button>
                        </li>
                    {/each}
                </ul>
            {/if}
        </aside>

        <section class="bot-detail">
            {#if creating || selectedBot}
                {@const detailAccent = expertAccentPalette[expertBubbleColor('local', selectedBot?.id || formName || 'bot', formColor)]}
                <div class="bot-detail-head" style:--bot-accent={detailAccent}>
                    <span class="bot-avatar lg" aria-hidden="true">
                        {#if formAvatarImage}<img class="bot-avatar-img" src={formAvatarImage} alt="" />{:else}{(formName.trim() || 'B').slice(0, 1).toUpperCase()}{/if}
                    </span>
                    <div class="bot-detail-title">
                        <div class="bot-detail-title-row">
                            <h3>{creating ? (isZh ? '新建长期 Bot' : 'New Long-lived Bot') : formName || selectedBot?.name}</h3>
                            {#if selectedBot}
                                <span class="bot-scope-badge" class:mobile={selectedBot.mobile_accessible}>
                                    {selectedBot.mobile_accessible ? (isZh ? '移动端可访问' : 'Mobile Enabled') : (isZh ? '仅宿主机' : 'Host Only')}
                                </span>
                                {#if conversationCount > 0}
                                    <span class="bot-meta-pill">{isZh ? `${conversationCount} 个会话` : `${conversationCount} chats`}</span>
                                {/if}
                            {/if}
                        </div>
                        {#if selectedBot}
                            <code class="bot-ws-path" title={selectedBot.workspace_path}>{selectedBot.workspace_path}</code>
                        {:else}
                            <small class="bot-muted">{isZh ? '创建后自动生成独立工作区与 soul.md / agents.md / memory.md' : 'Automatically initializes a dedicated workspace with soul.md, agents.md, and memory.md'}</small>
                        {/if}
                    </div>
                    {#if selectedBot}
                        <button type="button" class="primary compact-btn" disabled={saving} onclick={() => selectedBot && void startBotChat(selectedBot)}>
                            {isZh ? '开启 Bot 对话' : 'Start Bot Chat'}
                        </button>
                    {/if}
                </div>

                {#if !creating && selectedBot}
                    <div class="bot-tabs" role="tablist">
                        <button type="button" role="tab" class="bot-tab" class:active={activeTab === 'overview'} aria-selected={activeTab === 'overview'} onclick={() => (activeTab = 'overview')}>
                            {isZh ? '基础配置' : 'Overview'}
                        </button>
                        <button type="button" role="tab" class="bot-tab" class:active={activeTab === 'soul.md'} aria-selected={activeTab === 'soul.md'} onclick={() => (activeTab = 'soul.md')}>
                            soul.md{#if soulDirty}<span class="tab-dirty-dot" aria-hidden="true"></span>{/if}
                        </button>
                        <button type="button" role="tab" class="bot-tab" class:active={activeTab === 'agents.md'} aria-selected={activeTab === 'agents.md'} onclick={() => (activeTab = 'agents.md')}>
                            agents.md{#if agentsDirty}<span class="tab-dirty-dot" aria-hidden="true"></span>{/if}
                        </button>
                        <button type="button" role="tab" class="bot-tab" class:active={activeTab === 'memory.md'} aria-selected={activeTab === 'memory.md'} onclick={() => (activeTab = 'memory.md')}>
                            memory.md{#if memoryDirty}<span class="tab-dirty-dot" aria-hidden="true"></span>{/if}
                        </button>
                    </div>
                {/if}

                {#if creating || activeTab === 'overview'}
                    <form class="bot-form" onsubmit={e => { e.preventDefault(); void saveBot(); }}>
                        <label class="bot-field">
                            <span>{isZh ? 'Bot 名称' : 'Bot Name'}</span>
                            <input type="text" bind:value={formName} required maxlength="80" placeholder={isZh ? '例如：研发搭档 / 个人助理' : 'e.g. Research Partner'} disabled={saving} />
                        </label>
                        <label class="bot-field">
                            <span>{isZh ? '长期职责与定位' : 'Long-term Role & Purpose'}</span>
                            <input type="text" bind:value={formDescription} maxlength="240" placeholder={isZh ? '描述这个 Bot 长期负责的领域与目标' : 'Describe this Bot’s ongoing responsibilities'} disabled={saving} />
                        </label>
                        <div class="bot-field">
                            <span>{isZh ? '头像与主题色' : 'Avatar & Accent Color'}</span>
                            <div class="bot-avatar-upload-row">
                                <input bind:this={avatarInputEl} type="file" accept="image/*" hidden onchange={handleAvatarFileChange} />
                                <button type="button" class="secondary compact-btn" disabled={saving} onclick={() => avatarInputEl?.click()}>
                                    {formAvatarImage ? (isZh ? '更换头像' : 'Change Avatar') : (isZh ? '上传头像' : 'Upload Avatar')}
                                </button>
                                {#if formAvatarImage}
                                    <button type="button" class="secondary compact-btn" disabled={saving} onclick={() => (formAvatarImage = '')}>
                                        {isZh ? '移除' : 'Remove'}
                                    </button>
                                {/if}
                            </div>
                            <div class="bot-swatches">
                                {#each expertBubbleColors as color (color)}
                                    <button
                                        type="button"
                                        class="bot-swatch"
                                        class:selected={formColor === color}
                                        style:background={expertAccentPalette[color]}
                                        aria-label={color}
                                        aria-pressed={formColor === color}
                                        onclick={() => (formColor = color)}
                                    ></button>
                                {/each}
                            </div>
                        </div>
                        <label class="bot-mobile-toggle-card">
                            <input type="checkbox" bind:checked={formMobileAccessible} disabled={saving} />
                            <span class="bot-mobile-toggle-copy">
                                <strong>{isZh ? '允许移动端访问（宿主机授权）' : 'Allow paired mobile access'}</strong>
                                <small>{isZh ? '开启后，配对的 iOS / Android 客户端可发现并与此 Bot 对话。' : 'When enabled, paired iOS / Android clients can discover and chat with this Bot.'}</small>
                            </span>
                        </label>
                        {#key selectedBot?.id}
                            <BotCapabilities bind:value={formCapabilities} botId={selectedBot?.id} {saving} />
                        {/key}
                        <details class="bot-advanced" bind:open={advancedOpen}>
                            <summary class="bot-advanced-summary">
                                <span>{isZh ? '高级设置' : 'Advanced Settings'}</span>
                                {#if advancedSummary}
                                    <small class="bot-advanced-meta">{advancedSummary}</small>
                                {/if}
                            </summary>
                            <div class="bot-advanced-body">
                                <div class="bot-field">
                                    <span>{isZh ? '标签（Tags）' : 'Tags'}</span>
                                    <div class="bot-tags-editor">
                                        {#each formTags as tag (tag)}
                                            <span class="bot-tag-pill">
                                                #{tag}
                                                <button type="button" class="bot-tag-remove" aria-label={`Remove ${tag}`} onclick={() => removeTag(tag)}>×</button>
                                            </span>
                                        {/each}
                                        <input
                                            type="text"
                                            class="bot-tag-input"
                                            bind:value={tagInput}
                                            placeholder={isZh ? '输入标签后按回车…' : 'Add tag and press Enter…'}
                                            disabled={saving}
                                            oncompositionend={() => { tagCompositionEndMs = Date.now(); }}
                                            onkeydown={e => {
                                                if ((e.key === 'Enter' || e.key === ',') && !isImeComposingKeyEvent(e, tagCompositionEndMs)) {
                                                    e.preventDefault();
                                                    addTagFromInput();
                                                }
                                            }}
                                            onblur={addTagFromInput}
                                        />
                                    </div>
                                </div>
                                <label class="bot-field">
                                    <span>{isZh ? '独有工作区路径（留空自动生成）' : 'Dedicated Workspace Path (auto-created if blank)'}</span>
                                    <input type="text" bind:value={formWorkspace} placeholder="~/.nola/bots/..." disabled={saving} />
                                </label>
                                <div class="bot-form-row">
                                    <label class="bot-field">
                                        <span>{isZh ? '执行引擎' : 'Execution Engine'}</span>
                                        <select bind:value={formBackend} disabled={saving}>
                                            <option value="">Nola (Default)</option>
                                            <option value="codex">Codex</option>
                                            <option value="claude_code">Claude Code</option>
                                            <option value="antigravity">Antigravity</option>
                                            <option value="opencode">OpenCode</option>
                                        </select>
                                    </label>
                                    <label class="bot-field">
                                        <span>{isZh ? '模型覆盖' : 'Model Override'}</span>
                                        <input type="text" bind:value={formModel} placeholder={isZh ? '留空继承全局默认' : 'Inherit default'} disabled={saving} />
                                    </label>
                                </div>
                                <div class="bot-form-row">
                                    <label class="bot-field">
                                        <span>{isZh ? '推理强度' : 'Reasoning Effort'}</span>
                                        <select bind:value={formReasoningEffort} disabled={saving}>
                                            <option value="">{isZh ? '自动（继承默认）' : 'Automatic'}</option>
                                            <option value="none">none</option>
                                            <option value="minimal">minimal</option>
                                            <option value="low">low</option>
                                            <option value="medium">medium</option>
                                            <option value="high">high</option>
                                            <option value="xhigh">xhigh</option>
                                            <option value="max">max</option>
                                        </select>
                                    </label>
                                    <label class="bot-field">
                                        <span>{isZh ? '默认权限模式' : 'Default Permission Profile'}</span>
                                        <select bind:value={formPermissionProfile} disabled={saving}>
                                            <option value="">{isZh ? '继承宿主机默认' : 'Inherit host default'}</option>
                                            <option value="workspace_auto">workspace_auto</option>
                                            <option value="cautious">cautious</option>
                                            <option value="allow_all">allow_all</option>
                                        </select>
                                    </label>
                                </div>
                                <label class="bot-enabled-row">
                                    <input type="checkbox" bind:checked={formEnabled} disabled={saving} />
                                    <span>{isZh ? '启用此 Bot（暂停后不会出现在移动端列表中）' : 'Enabled (paused Bots are hidden from mobile clients)'}</span>
                                </label>
                            </div>
                        </details>
                        <div class="bot-form-actions">
                            <button type="submit" class="primary compact-btn" disabled={saving || !formName.trim()}>
                                {saving ? (isZh ? '保存中…' : 'Saving…') : (isZh ? '保存 Bot' : 'Save Bot')}
                            </button>
                            {#if selectedBot}
                                <button type="button" class="compact-btn danger" disabled={saving} onclick={() => selectedBot && void removeBot(selectedBot)}>
                                    {isZh ? '移除 Bot' : 'Remove Bot'}
                                </button>
                            {/if}
                        </div>
                    </form>
                    {#if selectedBot && recentConversations.length > 0}
                        <div class="bot-recent-chats">
                            <h4>{isZh ? '该 Bot 的历史会话' : 'Recent Conversations'}</h4>
                            <div class="bot-recent-list">
                                {#each recentConversations as conv (conv.conversationId || conv.conversation_id)}
                                    {@const cid = conv.conversationId || conv.conversation_id || ''}
                                    <button
                                        type="button"
                                        class="bot-recent-item"
                                        onclick={() => cid && navigateWorkspace(`/chat?conversation=${encodeURIComponent(cid)}`)}
                                    >
                                        <span>{conv.title || selectedBot.name}</span>
                                        <span class="bot-recent-arrow" aria-hidden="true">→</span>
                                    </button>
                                {/each}
                            </div>
                        </div>
                    {/if}
                {:else}
                    <div class="bot-doc-editor">
                        <div class="bot-doc-bar">
                            <span class="bot-doc-hint">
                                {#if activeTab === 'soul.md'}
                                    {isZh ? '定义该 Bot 的灵魂、性格、价值观与长期对话风格' : 'Defines this Bot’s identity, tone, and core values'}
                                {:else if activeTab === 'agents.md'}
                                    {isZh ? '定义该 Bot 的工作准则、边界与协作规范' : 'Defines operating procedures, boundaries, and collaboration rules'}
                                {:else}
                                    {isZh ? '沉淀该 Bot 跨会话的长期记忆与关键结论（Bot 也会在对话中持续更新）' : 'Durable cross-session facts and decisions (also updated by the Bot during conversations)'}
                                {/if}
                            </span>
                            <div class="bot-doc-actions">
                                <span class="bot-doc-stats">{activeDocStats.lines} {isZh ? '行' : 'L'} · {activeDocStats.chars} {isZh ? '字' : 'ch'}</span>
                                {#if activeDocDirty}
                                    <span class="bot-dirty-pill">{isZh ? '未保存' : 'Unsaved'}</span>
                                    <button type="button" class="compact-btn" disabled={saving} onclick={revertActiveDoc}>
                                        {isZh ? '还原' : 'Revert'}
                                    </button>
                                {/if}
                                <button type="button" class="primary compact-btn" disabled={saving || !activeDocDirty} onclick={() => void saveActiveDoc()}>
                                    {saving ? (isZh ? '保存中…' : 'Saving…') : (isZh ? `保存 ${activeTab}` : `Save ${activeTab}`)}
                                </button>
                            </div>
                        </div>
                        {#if activeTab === 'soul.md'}
                            <textarea class="bot-md-area" rows="16" bind:value={docDrafts.soul_md} disabled={saving}></textarea>
                        {:else if activeTab === 'agents.md'}
                            <textarea class="bot-md-area" rows="16" bind:value={docDrafts.agents_md} disabled={saving}></textarea>
                        {:else}
                            <textarea class="bot-md-area" rows="16" bind:value={docDrafts.memory_md} disabled={saving}></textarea>
                        {/if}
                    </div>
                {/if}
            {:else}
                <div class="bot-empty">
                    <p class="bot-muted">{isZh ? '在左侧选择一个 Bot，或点击「+ 新建 Bot」。' : 'Select a Bot on the left, or click "+ New Bot".'}</p>
                </div>
            {/if}
        </section>
    </div>
</div>

{#if cropSrc}
    {@const baseScale = Math.max(CROP_STAGE / Math.max(1, cropImgW), CROP_STAGE / Math.max(1, cropImgH))}
    {@const dispW = cropImgW * baseScale}
    {@const dispH = cropImgH * baseScale}
    {@const previewRatio = 44 / CROP_STAGE}
    <div class="bot-crop-backdrop" role="dialog" aria-modal="true" aria-label={isZh ? '裁剪头像' : 'Crop Avatar'}>
        <div class="bot-crop-dialog">
            <div class="bot-crop-head">
                <strong>{isZh ? '裁剪头像' : 'Crop Avatar'}</strong>
                <button type="button" class="secondary compact-btn" onclick={() => (cropSrc = '')}>{isZh ? '取消' : 'Cancel'}</button>
            </div>
            <div
                class="bot-crop-stage"
                role="application"
                aria-label={isZh ? '头像裁剪区域' : 'Avatar crop area'}
                onpointerdown={onCropPointerDown}
                onpointermove={onCropPointerMove}
                onpointerup={onCropPointerUp}
                onpointercancel={onCropPointerUp}
                onwheel={(e) => { e.preventDefault(); onCropZoomChange(cropZoom - e.deltaY * 0.002); }}
            >
                <img
                    class="bot-crop-img"
                    src={cropSrc}
                    alt=""
                    draggable="false"
                    style:width={`${dispW}px`}
                    style:height={`${dispH}px`}
                    style:transform={`translate(${cropOffsetX}px, ${cropOffsetY}px) scale(${cropZoom})`}
                />
                <div class="bot-crop-ring" aria-hidden="true"></div>
            </div>
            <div class="bot-crop-controls">
                <div class="bot-crop-preview" aria-label={isZh ? '实时预览' : 'Live Preview'}>
                    <img
                        src={cropSrc}
                        alt=""
                        style:width={`${dispW * previewRatio}px`}
                        style:height={`${dispH * previewRatio}px`}
                        style:transform={`translate(${cropOffsetX * previewRatio}px, ${cropOffsetY * previewRatio}px) scale(${cropZoom})`}
                    />
                </div>
                <label class="bot-crop-slider">
                    <span>{isZh ? '拖动调整区域 · 缩放' : 'Drag to pan · Zoom'} ({cropZoom.toFixed(1)}x)</span>
                    <input
                        type="range"
                        min="1"
                        max="4"
                        step="0.05"
                        value={cropZoom}
                        oninput={(e) => onCropZoomChange(Number((e.currentTarget as HTMLInputElement).value))}
                    />
                </label>
            </div>
            <div class="bot-crop-actions">
                <button type="button" class="secondary compact-btn" onclick={() => { cropZoom = 1; cropOffsetX = 0; cropOffsetY = 0; }}>
                    {isZh ? '重置' : 'Reset'}
                </button>
                <button type="button" class="primary compact-btn" onclick={confirmAvatarCrop}>
                    {isZh ? '使用头像' : 'Use Avatar'}
                </button>
            </div>
        </div>
    </div>
{/if}

<style>
    .bot-mgr { display: flex; flex-direction: column; gap: 14px; width: 100%; min-width: 0; }
    .bot-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding-bottom: 10px; border-bottom: 1px solid var(--border); }
    .bot-title-group { display: flex; align-items: center; gap: 10px; }
    .bot-title-line { display: flex; align-items: center; gap: 8px; }
    .bot-title-group h2 { margin: 0; font-size: var(--text-title, 18px); letter-spacing: -0.02em; }
    .bot-subtitle { margin: 3px 0 0; font-size: 12.5px; color: var(--muted); }
    .bot-count-badge { padding: 2px 10px; border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--canvas); color: var(--muted); font-size: 12px; font-weight: 500; }
    .bot-header-actions { display: flex; gap: 8px; }
    .bot-advanced { border: 1px solid var(--glass-rim); border-radius: 14px; background: var(--canvas); overflow: hidden; }
    .bot-advanced-summary { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; font-size: 12.5px; font-weight: 600; color: var(--content); cursor: pointer; user-select: none; }
    .bot-advanced-meta { font-size: 11.5px; font-weight: 450; color: var(--muted); }
    .bot-advanced-body { display: flex; flex-direction: column; gap: 12px; padding: 4px 14px 14px; border-top: 1px solid var(--border); }
    .bot-enabled-row { display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--content); cursor: pointer; padding-top: 2px; }
    .bot-notice, .bot-error { margin: 0; padding: 10px 14px; border-radius: 12px; font-size: 12.5px; }
    .bot-notice { border: 1px solid var(--glass-rim); background: var(--canvas); color: var(--content); }
    .bot-error { border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger); }
    .bot-layout { display: grid; grid-template-columns: minmax(220px, 270px) minmax(0, 1fr); gap: 16px; align-items: start; }
    .bot-sidebar { display: flex; flex-direction: column; gap: 8px; }
    .bot-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
    .bot-item { width: 100%; display: flex; align-items: center; gap: 10px; padding: 10px 12px; border-radius: 12px; border: 1px solid transparent; background: var(--surface); color: var(--content); text-align: left; cursor: pointer; transition: border-color 140ms ease, background-color 140ms ease; }
    .bot-item:hover { border-color: color-mix(in srgb, var(--bot-accent, var(--primary)) 40%, var(--glass-rim)); }
    .bot-item.selected { border-color: color-mix(in srgb, var(--bot-accent, var(--primary)) 55%, var(--glass-rim)); background: color-mix(in srgb, var(--bot-accent, var(--primary)) 8%, var(--surface)); }
    .bot-avatar { width: 32px; height: 32px; flex: none; border-radius: 50%; display: inline-flex; align-items: center; justify-content: center; font-size: 13px; font-weight: 650; color: var(--bot-accent, var(--primary)); background: color-mix(in srgb, var(--bot-accent, var(--primary)) 14%, transparent); border: 1px solid color-mix(in srgb, var(--bot-accent, var(--primary)) 30%, transparent); overflow: hidden; }
    .bot-avatar.lg { width: 42px; height: 42px; border-radius: 50%; font-size: 16px; }
    .bot-avatar-img { width: 100%; height: 100%; object-fit: cover; display: block; }
    .bot-avatar-upload-row { display: flex; align-items: center; gap: 8px; margin-bottom: 6px; }
    .bot-item-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
    .bot-item-copy strong { font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .bot-item-copy small { font-size: 11.5px; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .bot-detail { display: flex; flex-direction: column; gap: 14px; padding: 16px; border-radius: var(--radius-card, 16px); border: 1px solid var(--glass-rim); background: var(--surface); min-width: 0; }
    .bot-detail-head { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; }
    .bot-detail-title { display: flex; flex-direction: column; gap: 3px; flex: 1; min-width: 180px; }
    .bot-detail-title h3 { margin: 0; font-size: 16px; }
    .bot-ws-path { font-family: var(--font-mono, ui-monospace, monospace); font-size: 11px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .bot-tabs { display: flex; flex-wrap: wrap; gap: 6px; padding-bottom: 10px; border-bottom: 1px solid var(--border); }
    .bot-tab { padding: 6px 12px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--canvas); color: var(--muted); font-size: 12px; font-weight: 550; cursor: pointer; }
    .bot-tab.active { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); }
    .bot-form { display: flex; flex-direction: column; gap: 12px; }
    .bot-form-row { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; }
    .bot-field { display: flex; flex-direction: column; gap: 5px; font-size: 12px; }
    .bot-field span { font-weight: 600; color: var(--muted); }
    .bot-field :is(input, select) { width: 100%; padding: 8px 12px; border-radius: var(--radius-control, 10px); border: 1px solid var(--input-border); background: var(--input-bg); color: var(--content); font-size: 12.5px; box-sizing: border-box; }
    .bot-swatches { display: flex; flex-wrap: wrap; gap: 8px; }
    .bot-swatch { width: 24px; height: 24px; border-radius: 999px; border: 2px solid transparent; cursor: pointer; padding: 0; }
    .bot-swatch.selected { box-shadow: 0 0 0 2px var(--surface), 0 0 0 4px var(--content); }
    .bot-form-actions { display: flex; flex-wrap: wrap; gap: 8px; padding-top: 4px; }
    .bot-doc-editor { display: flex; flex-direction: column; gap: 10px; }
    .bot-doc-bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; }
    .bot-doc-hint { font-size: 12px; color: var(--muted); }
    .bot-doc-actions { display: flex; align-items: center; gap: 8px; }
    .bot-dirty-pill { font-size: 11px; padding: 2px 8px; border-radius: 999px; background: color-mix(in srgb, #e59326 16%, transparent); color: #e59326; font-weight: 600; }
    .bot-md-area { width: 100%; min-height: 320px; padding: 12px 14px; border-radius: 12px; border: 1px solid var(--input-border); background: var(--input-bg); color: var(--content); font-family: var(--font-mono, ui-monospace, monospace); font-size: 12.5px; line-height: 1.55; resize: vertical; box-sizing: border-box; }
    .bot-empty { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; padding: 28px 16px; border: 1px dashed var(--glass-rim); border-radius: 14px; text-align: center; }
    .bot-search { width: 100%; padding: 7px 12px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--surface); color: var(--content); font-size: 12px; box-sizing: border-box; }
    .bot-detail-title-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .bot-scope-badge { padding: 2px 8px; border-radius: 999px; font-size: 10.5px; font-weight: 600; background: var(--canvas); color: var(--muted); border: 1px solid var(--border); }
    .bot-scope-badge.mobile { background: color-mix(in srgb, #2e8b57 16%, transparent); color: #2e8b57; border-color: color-mix(in srgb, #2e8b57 35%, transparent); }
    .bot-meta-pill { padding: 2px 8px; border-radius: 999px; font-size: 10.5px; color: var(--muted); background: var(--canvas); border: 1px solid var(--border); }
    .tab-dirty-dot { display: inline-block; width: 6px; height: 6px; border-radius: 999px; background: #e59326; margin-inline-start: 5px; vertical-align: middle; }
    .bot-doc-stats { font-size: 11px; color: var(--muted); font-variant-numeric: tabular-nums; }
    .bot-recent-chats { display: flex; flex-direction: column; gap: 8px; padding-top: 12px; border-top: 1px solid var(--border); }
    .bot-recent-chats h4 { margin: 0; font-size: 12.5px; font-weight: 600; color: var(--muted); }
    .bot-recent-list { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 220px), 1fr)); gap: 6px; }
    .bot-recent-item { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 8px 12px; border-radius: 10px; border: 1px solid var(--glass-rim); background: var(--canvas); color: var(--content); font-size: 12px; text-align: left; cursor: pointer; }
    .bot-recent-item:hover { border-color: var(--primary); }
    .bot-recent-arrow { color: var(--muted); }
    .bot-filters { display: flex; flex-wrap: wrap; gap: 5px; }
    .bot-filter-pill { padding: 4px 10px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--canvas); color: var(--muted); font-size: 11px; cursor: pointer; }
    .bot-filter-pill.active { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); font-weight: 600; }
    .bot-item-title-row { display: flex; align-items: center; gap: 6px; min-width: 0; }
    .bot-mobile-badge { padding: 1px 6px; border-radius: 999px; font-size: 10px; font-weight: 600; background: color-mix(in srgb, #2e8b57 16%, transparent); color: #2e8b57; flex: none; }
    .bot-item-tags { display: flex; flex-wrap: wrap; gap: 4px; margin-top: 2px; }
    .bot-tag-chip { font-size: 10px; color: var(--muted); background: var(--canvas); padding: 1px 6px; border-radius: 999px; border: 1px solid var(--border); }
    .bot-tags-editor { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; padding: 6px 8px; border-radius: var(--radius-control, 10px); border: 1px solid var(--input-border); background: var(--input-bg); }
    .bot-tag-pill { display: inline-flex; align-items: center; gap: 4px; padding: 2px 8px; border-radius: 999px; background: var(--accent-subtle); color: var(--content); font-size: 11.5px; font-weight: 550; }
    .bot-tag-remove { border: 0; background: transparent; color: var(--muted); cursor: pointer; padding: 0 2px; font-size: 13px; line-height: 1; }
    .bot-tag-input { border: 0 !important; background: transparent !important; padding: 2px 4px !important; flex: 1; min-width: 110px; outline: none; }
    .bot-mobile-toggle-card { display: flex; align-items: flex-start; gap: 10px; padding: 10px 12px; border-radius: 12px; border: 1px solid var(--glass-rim); background: var(--canvas); cursor: pointer; }
    .bot-mobile-toggle-card input { margin-top: 2px; }
    .bot-mobile-toggle-copy { display: flex; flex-direction: column; gap: 2px; }
    .bot-mobile-toggle-copy strong { font-size: 12.5px; color: var(--content); }
    .bot-mobile-toggle-copy small { font-size: 11.5px; color: var(--muted); line-height: 1.45; }
    .bot-muted { margin: 0; font-size: 12.5px; color: var(--muted); }
    .compact-btn { min-height: 30px; padding: 4px 12px; font-size: 12px; border-radius: 999px; }
    .bot-crop-backdrop { position: fixed; inset: 0; z-index: 1200; background: rgba(0, 0, 0, 0.62); display: flex; align-items: center; justify-content: center; padding: 16px; }
    .bot-crop-dialog { width: min(100%, 340px); border-radius: 18px; border: 1px solid var(--glass-rim); background: var(--surface); padding: 16px; display: flex; flex-direction: column; gap: 12px; box-shadow: 0 20px 50px rgba(0, 0, 0, 0.35); }
    .bot-crop-head { display: flex; align-items: center; justify-content: space-between; }
    .bot-crop-stage { position: relative; width: 240px; height: 240px; margin: 0 auto; border-radius: 14px; overflow: hidden; background: #0b0c10; cursor: grab; touch-action: none; display: flex; align-items: center; justify-content: center; user-select: none; }
    .bot-crop-stage:active { cursor: grabbing; }
    .bot-crop-img { max-width: none; pointer-events: none; will-change: transform; }
    .bot-crop-ring { position: absolute; inset: 0; border-radius: 50%; box-shadow: 0 0 0 999px rgba(0, 0, 0, 0.56); border: 1.5px solid rgba(255, 255, 255, 0.85); pointer-events: none; }
    .bot-crop-controls { display: flex; align-items: center; gap: 12px; }
    .bot-crop-preview { width: 44px; height: 44px; flex: none; border-radius: 50%; overflow: hidden; border: 1px solid var(--glass-rim); background: #0b0c10; display: flex; align-items: center; justify-content: center; }
    .bot-crop-preview img { max-width: none; pointer-events: none; }
    .bot-crop-slider { flex: 1; display: flex; flex-direction: column; gap: 4px; font-size: 11.5px; color: var(--muted); }
    .bot-crop-slider input { width: 100%; }
    .bot-crop-actions { display: flex; justify-content: flex-end; gap: 8px; }
    @media (max-width: 760px) { .bot-layout { grid-template-columns: minmax(0, 1fr); } }
</style>
