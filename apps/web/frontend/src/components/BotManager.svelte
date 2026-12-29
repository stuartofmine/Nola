<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { onDestroy, onMount, tick } from 'svelte';
    import { api as webApi, ApiError, errorMessage } from '../lib/api';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { botAvatarInitial, expertAccentPalette, expertBubbleColor, expertBubbleColors } from '../lib/expertBubbleColors';
    import { locale, t } from '../lib/i18n';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import { workspacePageApi, workspaceDialog, workspacePageLocation } from '../lib/workspacePageLocation';
    import { getV2ExecutionBackendsUsage, listV2ModelChoices, type V2ExecutionBackendUsageItem, type V2ModelChoice } from '../lib/v2Chat';
    import { slideTabs } from '../lib/slideTabs';
    import SearchField from './SearchField.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import BotCapabilities, { type Capabilities } from './BotCapabilities.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';

    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';

    const ownDialog = workspaceDialog();
    const api = workspacePageApi(webApi);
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
        /** Core reports a chosen model that was removed or turned off. */
        model_missing?: boolean;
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
    let conflicts = $state<Partial<BotWorkspaceDocs>>({});
    let recentConversations = $state<BotRecentConversation[]>([]);
    let conversationCount = $state(0);
    let activeTab = $state<ActiveTab>('overview');
    let creating = $state(false);
    /** On a phone the list and one bot are separate steps; wider pages show both. */
    let showingDetail = $state(false);
    let nameInput: HTMLInputElement | undefined = $state();
    const firstBot = $derived(!bots.length && !selectedBot && !creating);
    let loading = $state(true);
    let selecting = $state(false);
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

    // The model page, a local model or another client can change these at any time.
    let modelChoices = $state<V2ModelChoice[]>([]);
    let backends = $state<V2ExecutionBackendUsageItem[]>([]);
    const backendOptions = $derived.by(() => {
        const rows = backends.filter(item => item.id !== 'nola' && (item.available || item.id === formBackend))
            .map(item => ({ id: item.id, label: item.display_name }));
        return formBackend && !rows.some(item => item.id === formBackend) ? [{ id: formBackend, label: formBackend }, ...rows] : rows;
    });
    const modelOptions = $derived(formBackend
        ? (backends.find(item => item.id === formBackend)?.models ?? []).map(item => ({ id: item.id, label: item.display_name || item.id }))
        : modelChoices.map(item => ({ id: item.id, label: item.displayName })));
    const modelMissing = $derived(selectedBot?.model_missing === true && !formBackend && formModel === selectedBot.model_override);
    async function loadModelOptions() {
        const [models, engines] = await Promise.allSettled([listV2ModelChoices(), getV2ExecutionBackendsUsage()]);
        if (models.status === 'fulfilled') modelChoices = models.value;
        if (engines.status === 'fulfilled') backends = engines.value;
    }
    onCoreChange(['models', 'capabilities'], loadModelOptions);

    const reasoningChoices = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const;
    const permissionChoices = ['workspace_auto', 'cautious', 'allow_all'] as const;
    const advancedSummary = $derived.by(() => {
        const parts: string[] = [];
        if (formBackend) parts.push(backendOptions.find(item => item.id === formBackend)?.label ?? formBackend);
        if (formModel) parts.push(modelOptions.find(item => item.id === formModel)?.label ?? formModel);
        if (formReasoningEffort) parts.push(reasoningChoices.some(value => value === formReasoningEffort)
            ? t($locale, 'modelDisplay.effort.' + formReasoningEffort) : formReasoningEffort);
        if (formPermissionProfile) parts.push(t($locale, 'securityPolicy.mode.' + formPermissionProfile));
        if (formTags.length) parts.push(`${formTags.length} ${t($locale, 'botEditor.tagsLabel')}`);
        if (!formEnabled) parts.push(t($locale, 'botEditor.paused'));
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

    const activeKey = $derived(activeTab === 'soul.md' ? 'soul_md' : activeTab === 'agents.md' ? 'agents_md' : activeTab === 'memory.md' ? 'memory_md' : null);
    const latest = $derived(activeKey ? conflicts[activeKey] : undefined);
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
        for (const part of parts) {
            const tag = Array.from(part).slice(0, 32).join('');
            if (!next.some(existing => existing.toLowerCase() === tag.toLowerCase())) next.push(tag);
        }
        formTags = next;
        tagInput = '';
    }

    function removeTag(tag: string) {
        formTags = formTags.filter(t => t !== tag);
    }

    const docKeys = ['soul_md', 'agents_md', 'memory_md'] as const;
    const dirtyDocs = $derived(soulDirty || agentsDirty || memoryDirty);
    function hasSettingsEdits() {
        const bot = selectedBot;
        if (!bot && !creating) return false;
        return formName !== (bot?.name ?? '') || formDescription !== (bot?.description ?? '')
            || formColor !== (bot ? bot.avatar_color || expertBubbleColor('local', bot.id || bot.name) : 'blue')
            || formAvatarImage !== (bot?.avatar_image ?? '') || formWorkspace !== (bot?.workspace_path ?? '')
            || formBackend !== (bot?.execution_backend ?? '') || formModel !== (bot?.model_override ?? '')
            || formReasoningEffort !== (bot?.reasoning_effort ?? '')
            || formPermissionProfile !== (bot?.permission_profile ?? '')
            || formEnabled !== (bot?.enabled !== false) || formMobileAccessible !== Boolean(bot?.mobile_accessible)
            || Boolean(tagInput.trim()) || JSON.stringify(formTags) !== JSON.stringify(bot?.tags ?? [])
            || JSON.stringify(formCapabilities) !== JSON.stringify(bot?.capabilities ?? {});
    }

    async function canLeaveEditor() {
        if (!dirtyDocs && !hasSettingsEdits() && latest === undefined) return true;
        return confirmation?.ask({
            title: t($locale, 'botEditor.discardTitle'),
            description: t($locale, 'botEditor.discardHint'),
            confirmLabel: t($locale, 'botEditor.discard'),
            cancelLabel: t($locale, 'botEditor.cancel'),
            destructive: true,
        }) ?? false;
    }

    function clearEditor() {
        ++selectRequestSeq;
        selecting = false;
        selectedBot = null;
        activeTab = 'overview';
        docs = { soul_md: '', agents_md: '', memory_md: '' };
        docDrafts = { ...docs };
        conflicts = {};
        recentConversations = [];
        conversationCount = 0;
        hydrateForm(null);
    }

    // A refresh nobody asked for keeps the message about the user's last action.
    let readFailed = false;
    // A save retires reads that began before it.
    let readVersion = 0;
    const retired = (version: number, quiet: boolean) =>
        quiet && (version !== readVersion || saving || selecting || creating || dirtyDocs || hasSettingsEdits());
    async function loadBots(quiet = false) {
        if (saving || selecting) return;
        const version = ++readVersion;
        if (!quiet) loading = true;
        if (!quiet || readFailed) error = '';
        readFailed = false;
        try {
            const res = await api<{ bots: BotRecord[] }>('/api/bots', { cache: 'no-store' });
            if (retired(version, quiet)) return;
            bots = res.bots ?? [];
            if (creating || dirtyDocs || hasSettingsEdits()) return;
            const target = bots.find(bot => bot.id === selectedBot?.id) ?? bots[0];
            if (target) await selectBot(target.id, true, quiet);
            else clearEditor();
        } catch (cause) {
            readFailed = true;
            error = errorMessage(cause);
        } finally {
            if (!quiet) loading = false;
        }
    }

    onCoreChange(['agents', 'models'], () => loadBots(true), () => loading || saving || selecting || creating || dirtyDocs || hasSettingsEdits());

    async function selectBot(botId: string, refresh = false, quiet = false) {
        if (!refresh && botId === selectedBot?.id) showingDetail = true;
        if (saving || (!refresh && (loading || botId === selectedBot?.id && !selecting))) return;
        if (!refresh && !(await canLeaveEditor())) return;
        if (!refresh) showingDetail = true;
        const reqSeq = ++selectRequestSeq;
        const version = readVersion;
        if (!quiet) selecting = true;
        if (!quiet) error = notice = '';
        try {
            const res = await api<{
                bot: BotRecord;
                docs: BotWorkspaceDocs;
                conversation_count?: number;
                recent_conversations?: BotRecentConversation[];
            }>(`/api/bots/${encodeURIComponent(botId)}`, { cache: 'no-store' });
            if (reqSeq !== selectRequestSeq || retired(version, quiet)) return;
            if (!refresh || botId !== selectedBot?.id) activeTab = 'overview';
            creating = false;
            selectedBot = res.bot;
            docs = res.docs;
            docDrafts = { ...docs };
            conflicts = {};
            recentConversations = res.recent_conversations ?? [];
            conversationCount = res.conversation_count ?? recentConversations.length;
            hydrateForm(res.bot);
        } catch (cause) {
            if (reqSeq !== selectRequestSeq) return;
            error = errorMessage(cause);
        } finally {
            if (reqSeq === selectRequestSeq) selecting = false;
        }
    }

    async function startCreate() {
        if (saving || loading || creating || !(await canLeaveEditor())) return;
        clearEditor();
        creating = showingDetail = true;
        notice = '';
        error = '';
        await tick();
        nameInput?.focus();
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

    let avatarRead = 0;
    let cropImage: HTMLImageElement | null = null;
    let avatarLoading = $state(false);

    function releaseCrop() {
        ++avatarRead;
        if (cropSrc) URL.revokeObjectURL(cropSrc);
        cropSrc = '';
        cropImage = null;
        avatarLoading = false;
        cropDragging = false;
    }

    async function handleAvatarFileChange(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const file = input.files?.[0];
        input.value = '';
        if (!file || saving || selecting) return;
        error = '';
        const owner = ++avatarRead;
        const selection = selectRequestSeq;
        avatarLoading = true;
        const url = URL.createObjectURL(file);
        try {
            const image = new Image();
            image.src = url;
            await image.decode();
            if (owner !== avatarRead || selection !== selectRequestSeq || !pageLocation.active()) return;
            cropImgW = image.naturalWidth;
            cropImgH = image.naturalHeight;
            cropZoom = 1;
            cropOffsetX = 0;
            cropOffsetY = 0;
            cropImage = image;
            cropSrc = url;
        } catch {
            if (owner === avatarRead && selection === selectRequestSeq) error = t($locale, 'botEditor.photoFailed');
        } finally {
            if (owner === avatarRead) avatarLoading = false;
            if (cropSrc !== url) URL.revokeObjectURL(url);
        }
    }

    function openCrop(node: HTMLDialogElement) {
        node.showModal();
        return { destroy: () => node.close() };
    }

    function adjustCrop(event: KeyboardEvent) {
        const steps: Record<string, [number, number]> = {
            ArrowUp: [0, -1], ArrowDown: [0, 1], ArrowLeft: [-1, 0], ArrowRight: [1, 0],
        };
        const step = steps[event.key];
        if (!step) return;
        event.preventDefault();
        const size = event.shiftKey ? 10 : 2;
        const offset = clampCropOffsets(cropZoom, cropOffsetX + step[0] * size, cropOffsetY + step[1] * size);
        cropOffsetX = offset.x;
        cropOffsetY = offset.y;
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
        const img = cropImage;
        if (!img) return;
        try {
            const outSide = 200;
            const canvas = document.createElement('canvas');
            canvas.width = outSide;
            canvas.height = outSide;
            const ctx = canvas.getContext('2d');
            if (!ctx) throw new Error();
            const baseScale = Math.max(CROP_STAGE / Math.max(1, img.width), CROP_STAGE / Math.max(1, img.height));
            const totalScale = baseScale * cropZoom;
            const ratio = outSide / CROP_STAGE;
            const drawW = img.width * totalScale * ratio;
            const drawH = img.height * totalScale * ratio;
            const drawX = (outSide - drawW) / 2 + cropOffsetX * ratio;
            const drawY = (outSide - drawH) / 2 + cropOffsetY * ratio;
            ctx.drawImage(img, drawX, drawY, drawW, drawH);
            formAvatarImage = canvas.toDataURL('image/jpeg', 0.86);
        } catch {
            error = t($locale, 'botEditor.photoFailed');
        } finally {
            releaseCrop();
        }
    }

    /** Edits stay in place behind the list; only an unsaved new bot is given up. */
    async function backToList() {
        if (creating) {
            if (!(await canLeaveEditor())) return;
            clearEditor();
            creating = false;
            void loadBots();
        }
        showingDetail = false;
    }

    async function saveBot() {
        if (!hasSettingsEdits() || !formName.trim() || saving || selecting || loading || avatarLoading || cropSrc) return;
        if (selectedBot && dirtyDocs && formWorkspace.trim() && formWorkspace.trim() !== selectedBot.workspace_path) {
            error = t($locale, 'botEditor.docWorkspace');
            return;
        }
        addTagFromInput();
        saving = true; ++readVersion;
        error = '';
        notice = '';
        try {
            const payload = {
                ...(selectedBot ? { id: selectedBot.id, expected_updated_at_ms: selectedBot.updated_at_ms } : {}),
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
            // A settings receipt does not acknowledge edits on the document tabs.
            for (const key of docKeys) {
                if (docDrafts[key] !== docs[key] || conflicts[key] !== undefined) continue;
                docs[key] = res.docs[key];
                docDrafts[key] = res.docs[key];
            }
            hydrateForm(res.bot);
            bots = [res.bot, ...bots.filter(bot => bot.id !== res.bot.id)];
            notice = t($locale, 'botEditor.savedBotNotice');
            if (typeof window !== 'undefined') window.dispatchEvent(new CustomEvent('nola:bots-updated', { detail: { bot: res.bot } }));
        } catch (cause) {
            error = cause instanceof ApiError && cause.status === 409
                ? t($locale, 'botEditor.settingsChanged') : errorMessage(cause);
        } finally {
            saving = false;
        }
    }

    async function saveActiveDoc() {
        if (!selectedBot || !activeKey || latest !== undefined || saving || selecting || loading || !activeDocDirty) return;
        saving = true; ++readVersion;
        error = '';
        notice = '';
        const docName = activeTab;
        const owner = selectedBot.id;
        const key = activeKey;
        const content = docDrafts[key];
        try {
            await api(`/api/bots/${encodeURIComponent(owner)}/docs/${encodeURIComponent(docName)}`, {
                method: 'PUT',
                body: JSON.stringify({ content, expected_content: docs[key] }),
            });
            if (selectedBot?.id !== owner) return;
            docs[key] = content;
            notice = t($locale, 'botEditor.savedDocNotice', { doc: docName });
        } catch (cause) {
            if (cause instanceof ApiError && cause.status === 409) {
                try {
                    const current = await api<{ content: string }>(
                        `/api/bots/${encodeURIComponent(owner)}/docs/${encodeURIComponent(docName)}`, { cache: 'no-store' },
                    );
                    if (selectedBot?.id === owner) conflicts[key] = current.content;
                } catch {
                    error = t($locale, 'botEditor.docConflict', { doc: docName });
                }
            } else {
                error = errorMessage(cause);
            }
        } finally {
            saving = false;
        }
    }

    async function resolveConflict(keepDraft: boolean) {
        const key = activeKey;
        const current = latest;
        if (!key || current === undefined) return;
        if (!keepDraft && !(await canLeaveEditor())) return;
        if (key !== activeKey || latest !== current) return;
        docs[key] = current;
        if (!keepDraft) docDrafts[key] = current;
        delete conflicts[key];
    }

    async function startBotChat(bot: BotRecord) {
        if (saving || loading || selecting || avatarLoading || !bot.enabled || !(await canLeaveEditor())) return;
        saving = true; ++readVersion;
        error = '';
        try {
            const res = await api<{ conversationId?: string; conversation_id?: string }>(
                `/api/bots/${encodeURIComponent(bot.id)}/conversations`,
                { method: 'POST', body: JSON.stringify({}) },
            );
            const convId = res.conversationId || res.conversation_id;
            if (!convId) error = t($locale, 'botEditor.createFailed');
            else {
                navigateWorkspace(`/chat?conversation=${encodeURIComponent(convId)}`);
            }
        } catch (cause) {
            error = errorMessage(cause) === 'bot_paused'
                ? t($locale, 'botEditor.paused') : errorMessage(cause) === 'bot_settings_changed'
                    ? t($locale, 'botEditor.createFailed') : errorMessage(cause);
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
        if (!pageLocation.active() || isImeComposingKeyEvent(event, tagCompositionEndMs)) return;
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
            if (cropSrc || selecting || loading || (!creating && !selectedBot)) return;
            event.preventDefault();
            if (activeTab === 'overview' || creating) {
                void saveBot();
            } else if (activeDocDirty) {
                void saveActiveDoc();
            }
        }
    }

    async function removeBot(bot: BotRecord) {
        if (saving || selecting || loading || !confirmation) return;
        {
            const ok = await confirmation.ask({
                title: t($locale, 'botEditor.removeNamed', { name: bot.name }),
                description: t($locale, 'botEditor.removeConfirmMessage'),
                confirmLabel: t($locale, 'botEditor.removeBot'),
                destructive: true,
            });
            if (!ok) return;
        }
        saving = true; ++readVersion;
        error = '';
        notice = '';
        try {
            await api(`/api/bots/${encodeURIComponent(bot.id)}`, { method: 'DELETE' });
            clearEditor();
            bots = bots.filter(item => item.id !== bot.id);
            if (typeof window !== 'undefined') window.dispatchEvent(new CustomEvent('nola:bots-updated', { detail: { deletedBotId: bot.id } }));
            notice = t($locale, 'botEditor.removedBotNotice', { name: bot.name });
            saving = false;
            if (bots[0]) await selectBot(bots[0].id);
            showingDetail = false;
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            saving = false;
        }
    }

    onDestroy(releaseCrop);
    onMount(() => {
        void loadBots();
        void loadModelOptions();
    });
</script>

<svelte:window onkeydown={handleKeydown} />
<ConfirmationDialog bind:this={confirmation} />

<div class="bot-mgr" class:showing-detail={showingDetail}>
    <header class="bot-header" class:first-bot={firstBot}>
        <div class="bot-title-group">
            {#if firstBot}
                <span class="bot-start-icon" aria-hidden="true"><PrototypeIcon name={conceptIcons.bots} size={24} /></span>
                <h2>{t($locale, 'botEditor.title')}</h2>
                <p class="bot-subtitle">{t($locale, 'botEditor.summary')}</p>
            {:else if pageLocation.key}
                <span class="bot-muted">{t($locale, 'botEditor.botCount', { n: bots.length })}</span>
            {:else}
                <div class="bot-title-line">
                    <h2>{t($locale, 'botEditor.title')}</h2>
                    <span class="bot-count-badge">{bots.length}</span>
                </div>
                <p class="bot-subtitle">
                    {t($locale, 'botEditor.summary')}
                </p>
            {/if}
        </div>
        <div class="bot-header-actions">
            {#if firstBot && loading}
                <span class="bot-muted" role="status">{t($locale, 'botEditor.loading')}</span>
            {:else if !creating}
                <button type="button" class="primary compact-btn" onclick={startCreate} disabled={saving || loading}>
                    <PrototypeIcon name="plus" size={15} />
                    {t($locale, 'botEditor.newBot')}
                </button>
            {/if}
            {#if error}
                <button type="button" class="compact-btn" onclick={() => void loadBots()} disabled={loading || saving || selecting}>
                    {t($locale, 'rooms.refresh')}
                </button>
            {/if}
        </div>
    </header>

    {#if showingDetail}
        <button type="button" class="mobile-back bot-back" disabled={saving} onclick={backToList}><PrototypeIcon name="back" size={18} />{t($locale, 'botEditor.title')}</button>
    {/if}
    {#if notice}<p class="bot-notice" role="status">{notice}</p>{/if}
    {#if error}<p class="bot-error" role="alert">{error}</p>{/if}

    <div class="bot-layout" hidden={firstBot} class:single={!bots.length}>
        <aside class="bot-sidebar" hidden={!bots.length}>
            {#if bots.length > 0}
                <SearchField bind:value={searchQuery} label={t($locale, 'botEditor.searchBots')} />
                <div class="bot-filters">
                    <button
                        type="button"
                        class="bot-filter-pill"
                        class:active={filterMobileOnly}
                        aria-pressed={filterMobileOnly}
                        onclick={() => (filterMobileOnly = !filterMobileOnly)}
                    >
                        {t($locale, 'botEditor.mobileEnabled')}
                    </button>
                    {#each allTags as tag (tag)}
                        <button
                            type="button"
                            class="bot-filter-pill"
                            class:active={filterTag === tag}
                            aria-pressed={filterTag === tag}
                            onclick={() => (filterTag = filterTag === tag ? '' : tag)}
                        >
                            #{tag}
                        </button>
                    {/each}
                </div>
            {/if}
            {#if !visibleBots.length && bots.length}
                <div class="bot-empty">
                    <p role="status">{t($locale, 'botEditor.emptyFiltered')}</p>
                    <button type="button" class="compact-btn" onclick={() => {
                        searchQuery = '';
                        filterMobileOnly = false;
                        filterTag = '';
                    }}>{t($locale, 'activity.clear_filters')}</button>
                </div>
            {:else}
                <ul class="bot-list">
                    {#each visibleBots as bot (bot.id)}
                        {@const accent = accentFor(bot)}
                        <li>
                            <button
                                type="button"
                                class="bot-item"
                                aria-current={!creating && selectedBot?.id === bot.id}
                                style:--bot-accent={accent}
                                disabled={loading || saving} onclick={() => void selectBot(bot.id)}
                            >
                                <span class="bot-avatar" aria-hidden="true">
                                    {#if bot.avatar_image}<img class="bot-avatar-img" src={bot.avatar_image} alt="" />{:else}{botAvatarInitial(bot.name)}{/if}
                                </span>
                                <span class="bot-item-copy">
                                    <span class="bot-item-title-row">
                                        <strong>{bot.name}</strong>
                                        {#if bot.mobile_accessible}
                                            <span class="bot-mobile-badge">{t($locale, 'botEditor.mobileFilter')}</span>
                                        {/if}
                                    </span>
                                    {#if bot.model_missing}<small class="bot-model-missing">{t($locale, 'botEditor.missingModel')}</small>
                                    {:else}<small>{bot.description || bot.workspace_path}</small>{/if}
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

        <section class="bot-detail" aria-busy={selecting} inert={selecting || loading || Boolean(cropSrc)}>
            {#if creating || selectedBot}
                {@const detailAccent = expertAccentPalette[expertBubbleColor('local', selectedBot?.id || formName || 'bot', formColor)]}
                <div class="bot-detail-head" style:--bot-accent={detailAccent}>
                    <span class="bot-avatar lg" aria-hidden="true">
                        {#if formAvatarImage}<img class="bot-avatar-img" src={formAvatarImage} alt="" />{:else}{(formName.trim() || 'B').slice(0, 1).toUpperCase()}{/if}
                    </span>
                    <div class="bot-detail-title">
                        <div class="bot-detail-title-row">
                            <h3>{creating ? (t($locale, 'botEditor.newLongLivedBot')) : formName || selectedBot?.name}</h3>
                            {#if selectedBot}
                                <span class="bot-scope-badge" class:mobile={selectedBot.mobile_accessible}>
                                    {selectedBot.mobile_accessible ? (t($locale, 'botEditor.mobileEnabled')) : (t($locale, 'botEditor.hostOnly'))}
                                </span>
                                {#if conversationCount > 0}
                                    <span class="bot-meta-pill">{t($locale, 'botEditor.chatsCount', { n: conversationCount })}</span>
                                {/if}
                            {/if}
                        </div>
                        {#if selectedBot}
                            <code class="bot-ws-path" title={selectedBot.workspace_path}>{selectedBot.workspace_path}</code>
                        {:else}
                            <small class="bot-muted">{t($locale, 'botEditor.summary')}</small>
                        {/if}
                    </div>
                    {#if selectedBot}
                        <button type="button" class="primary compact-btn" disabled={saving || !selectedBot.enabled} onclick={() => selectedBot && void startBotChat(selectedBot)}>
                            {t($locale, 'botEditor.startChat')}
                        </button>
                    {/if}
                </div>

                {#if !creating && selectedBot}
                    <div class="tabs bot-tabs" use:slideTabs={activeTab} role="tablist">
                        <button type="button" role="tab" class="bot-tab" class:active={activeTab === 'overview'} aria-selected={activeTab === 'overview'} onclick={() => (activeTab = 'overview')}>
                            {t($locale, 'botEditor.overview')}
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
                            <span>{t($locale, 'botEditor.botName')}</span>
                            <input type="text" bind:this={nameInput} bind:value={formName} required maxlength="80" placeholder={t($locale, 'botEditor.botNamePlaceholder')} disabled={saving} />
                        </label>
                        <label class="bot-field">
                            <span>{t($locale, 'botEditor.botRole')}</span>
                            <textarea
                                bind:value={formDescription}
                                placeholder={t($locale, 'botEditor.roleExample')}
                                rows="2"
                                maxlength="240"
                                disabled={saving}
                            ></textarea>
                            <small>{t($locale, 'botEditor.roleHint')}</small>
                        </label>
                        <div class="bot-field">
                            <span>{t($locale, 'botEditor.accentColor')}</span>
                            <div class="bot-avatar-upload-row">
                                <input bind:this={avatarInputEl} type="file" accept="image/*" hidden onchange={handleAvatarFileChange} />
                                <button type="button" class="secondary compact-btn" disabled={saving || avatarLoading} aria-busy={avatarLoading} onclick={() => avatarInputEl?.click()}>
                                    {formAvatarImage ? (t($locale, 'botEditor.changeAvatar')) : (t($locale, 'botEditor.uploadAvatar'))}
                                </button>
                                {#if formAvatarImage}
                                    <button type="button" class="secondary compact-btn" disabled={saving} onclick={() => (formAvatarImage = '')}>
                                        {t($locale, 'botEditor.clearAvatar')}
                                    </button>
                                {/if}
                            </div>
                            <div class="bot-swatches">
                                {#each expertBubbleColors as color (color)}
                                    <button
                                        type="button"
                                        class="bot-swatch"
                                        class:selected={formColor === color}
                                        style:--swatch={expertAccentPalette[color]}
                                        aria-label={t($locale, 'botEditor.color.' + color)} disabled={saving}
                                        aria-pressed={formColor === color}
                                        onclick={() => (formColor = color)}
                                    ></button>
                                {/each}
                            </div>
                        </div>
                        <label class="bot-mobile-toggle-card">
                            <input type="checkbox" role="switch" bind:checked={formMobileAccessible} disabled={saving} />
                            <span class="bot-mobile-toggle-copy">
                                <strong>{t($locale, 'botEditor.allowMobileToggle')}</strong>
                                <small>{t($locale, 'botEditor.allowMobileHint')}</small>
                            </span>
                        </label>
                        {#key selectedBot?.id}
                            <BotCapabilities bind:value={formCapabilities} botId={selectedBot?.id} {saving} />
                        {/key}
                        <details class="bot-advanced" bind:open={advancedOpen}>
                            <summary class="disclosure-toggle bot-advanced-summary">
                                <span>{t($locale, 'botEditor.advancedSettings')}</span>
                                {#if advancedSummary}
                                    <small class="bot-advanced-meta">{advancedSummary}</small>
                                {/if}
                            </summary>
                            <div class="bot-advanced-body">
                                <div class="bot-field">
                                    <span>{t($locale, 'botEditor.tagsLabel')}</span>
                                    <div class="bot-tags-editor">
                                        {#each formTags as tag (tag)}
                                            <span class="bot-tag-pill">
                                                #{tag}
                                                <button type="button" class="bot-tag-remove" aria-label={t($locale, 'chatTextAttachment.remove', { name: tag })} onclick={() => removeTag(tag)}><PrototypeIcon name="close" size={11} /></button>
                                            </span>
                                        {/each}
                                        <input
                                            type="text"
                                            class="bot-tag-input"
                                            bind:value={tagInput}
                                            placeholder={t($locale, 'botEditor.addTagPlaceholder')}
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
                                    <span>{t($locale, 'botEditor.workspacePath')}</span>
                                    <input type="text" bind:value={formWorkspace} placeholder="~/.nola/bots/..." disabled={saving} />
                                </label>
                                <div class="bot-form-row">
                                    <label class="bot-field">
                                        <span>{t($locale, 'botEditor.executionEngine')}</span>
                                        <select bind:value={formBackend} disabled={saving} onchange={() => { formModel = formBackend === (selectedBot?.execution_backend ?? '') ? selectedBot?.model_override ?? '' : ''; }}>
                                            <option value="">Nola ({t($locale, 'remote.default_active')})</option>
                                            {#each backendOptions as backend (backend.id)}
                                                <option value={backend.id}>{backend.label}</option>
                                            {/each}
                                        </select>
                                    </label>
                                    <label class="bot-field">
                                        <span>{t($locale, 'botEditor.model')}</span>
                                        <select bind:value={formModel} disabled={saving} aria-describedby={modelMissing ? 'bot-model-missing' : undefined}>
                                            <option value="">{t($locale, 'botEditor.inheritHostDefault')}</option>
                                            {#if formModel && !modelOptions.some(item => item.id === formModel)}
                                                <option value={formModel}>{formModel}</option>
                                            {/if}
                                            {#each modelOptions as item (item.id)}
                                                <option value={item.id}>{item.label}</option>
                                            {/each}
                                        </select>
                                        {#if modelMissing}<small id="bot-model-missing" class="bot-model-missing" role="status">{t($locale, 'botEditor.missingModel')}</small>{/if}
                                    </label>
                                </div>
                                <div class="bot-form-row">
                                    <label class="bot-field">
                                        <span>{t($locale, 'botEditor.reasoningEffort')}</span>
                                        <select bind:value={formReasoningEffort} disabled={saving}>
                                            <option value="">{t($locale, 'botEditor.automatic')}</option>
                                            {#each reasoningChoices as value (value)}
                                                <option {value}>{t($locale, 'modelDisplay.effort.' + value)}</option>
                                            {/each}
                                        </select>
                                    </label>
                                    <label class="bot-field">
                                        <span>{t($locale, 'botEditor.permissionProfile')}</span>
                                        <select bind:value={formPermissionProfile} disabled={saving}>
                                            <option value="">{t($locale, 'botEditor.inheritHostDefault')}</option>
                                            {#each permissionChoices as value (value)}
                                                <option {value}>{t($locale, 'securityPolicy.mode.' + value)}</option>
                                            {/each}
                                        </select>
                                    </label>
                                </div>
                                <label class="bot-enabled-row">
                                    <input type="checkbox" role="switch" bind:checked={formEnabled} disabled={saving} />
                                    <span>{t($locale, 'botEditor.enabled')}</span>
                                </label>
                            </div>
                        </details>
                        <div class="bot-form-actions">
                            <button type="submit" class="primary compact-btn" disabled={saving || avatarLoading || !formName.trim() || !hasSettingsEdits()}>
                                {saving ? (t($locale, 'rooms.saving')) : (t($locale, 'botEditor.saveBot'))}
                            </button>
                            {#if selectedBot}
                                <button type="button" class="compact-btn danger" disabled={saving} onclick={() => selectedBot && void removeBot(selectedBot)}>
                                    {t($locale, 'botEditor.removeBot')}
                                </button>
                            {/if}
                        </div>
                    </form>
                    {#if selectedBot && recentConversations.length > 0}
                        <div class="bot-recent-chats">
                            <h4>{t($locale, 'botEditor.recentConversations')}</h4>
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
                                    {t($locale, 'botEditor.soulPlaceholder')}
                                {:else if activeTab === 'agents.md'}
                                    {t($locale, 'botEditor.agentsPlaceholder')}
                                {:else}
                                    {t($locale, 'botEditor.memoryPlaceholder')}
                                {/if}
                            </span>
                            <div class="bot-doc-actions">
                                <span class="bot-doc-stats">{t($locale, 'botEditor.linesChars', activeDocStats)}</span>
                                {#if activeDocDirty && latest === undefined}
                                    <span class="bot-dirty-pill">{t($locale, 'botEditor.unsaved')}</span>
                                    <button type="button" class="compact-btn" disabled={saving} onclick={revertActiveDoc}>
                                        {t($locale, 'botEditor.revert')}
                                    </button>
                                {/if}
                                <button type="button" class="primary compact-btn" disabled={saving || !activeDocDirty || latest !== undefined} onclick={() => void saveActiveDoc()}>
                                    {saving ? t($locale, 'rooms.saving') : t($locale, 'botEditor.saveDoc', { doc: activeTab })}
                                </button>
                            </div>
                        </div>
                        {#if latest !== undefined}
                            <div class="bot-conflict">
                                <p role="alert" class="bot-error">{t($locale, 'botEditor.reviewConflict', { doc: activeTab })}</p>
                                <strong>{t($locale, 'botEditor.latest')}</strong>
                                <pre>{latest}</pre>
                                <div class="bot-doc-actions">
                                    <button type="button" class="compact-btn" onclick={() => void resolveConflict(false)}>{t($locale, 'botEditor.useLatest')}</button>
                                    <button type="button" class="primary compact-btn" onclick={() => void resolveConflict(true)}>{t($locale, 'botEditor.continueEditing')}</button>
                                </div>
                            </div>
                        {/if}
                        {#if activeTab === 'soul.md'}
                            <textarea class="bot-md-area" aria-label={activeTab} rows="16" bind:value={docDrafts.soul_md} disabled={saving}></textarea>
                        {:else if activeTab === 'agents.md'}
                            <textarea class="bot-md-area" aria-label={activeTab} rows="16" bind:value={docDrafts.agents_md} disabled={saving}></textarea>
                        {:else}
                            <textarea class="bot-md-area" aria-label={activeTab} rows="16" bind:value={docDrafts.memory_md} disabled={saving}></textarea>
                        {/if}
                    </div>
                {/if}
            {:else if bots.length && !loading && !error}
                <div class="bot-empty">
                    <p class="bot-muted">{t($locale, 'botEditor.selectPrompt')}</p>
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
    <dialog use:ownDialog use:openCrop use:dialogBackdropDismiss={releaseCrop}
            class="bot-crop-modal" oncancel={releaseCrop} aria-label={t($locale, 'botEditor.crop')}>
        <div class="bot-crop-dialog">
            <div class="bot-crop-head">
                <strong>{t($locale, 'botEditor.crop')}</strong>
                <button type="button" class="secondary compact-btn" onclick={releaseCrop}>{t($locale, 'botEditor.cancel')}</button>
            </div>
            <button
                type="button"
                class="bot-crop-stage"
                onclick={event => { if (event.detail === 0) { cropOffsetX = 0; cropOffsetY = 0; } }}
                onkeydown={adjustCrop}
                aria-label={t($locale, 'botEditor.cropArea')}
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
                <span class="bot-crop-ring" aria-hidden="true"></span>
            </button>
            <div class="bot-crop-controls">
                <div class="bot-crop-preview" aria-label={t($locale, 'botEditor.preview')}>
                    <img
                        src={cropSrc}
                        alt=""
                        style:width={`${dispW * previewRatio}px`}
                        style:height={`${dispH * previewRatio}px`}
                        style:transform={`translate(${cropOffsetX * previewRatio}px, ${cropOffsetY * previewRatio}px) scale(${cropZoom})`}
                    />
                </div>
                <label class="bot-crop-slider">
                    <span>{t($locale, 'botEditor.cropHint')} ({cropZoom.toFixed(1)}x)</span>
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
                    {t($locale, 'botEditor.reset')}
                </button>
                <button type="button" class="primary compact-btn" onclick={confirmAvatarCrop}>
                    {t($locale, 'botEditor.useAvatar')}
                </button>
            </div>
        </div>
    </dialog>
{/if}

<style>
    .bot-mgr { box-sizing: border-box; padding: clamp(12px, 2vw, 24px); max-width: var(--page-width); margin-inline: auto; container: bots / inline-size; display: flex; flex-direction: column; gap: 14px; width: 100%; min-width: 0; }
    .bot-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding-bottom: 4px; }
    .bot-title-group { display: grid; gap: 2px; }
    .bot-title-line { display: flex; align-items: center; gap: 8px; }
    .bot-title-group h2 { margin: 0; font-size: var(--text-title); letter-spacing: -0.02em; }
    .bot-subtitle { margin: 3px 0 0; font-size: var(--text-detail); color: var(--muted); }
    .bot-count-badge { font-size: var(--text-detail); font-weight: 500; color: var(--muted); font-variant-numeric: tabular-nums; }
    .bot-header-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
    .bot-header-actions .primary { display: inline-flex; align-items: center; justify-content: center; gap: 5px; }
    .bot-header.first-bot {
        align-self: center;
        width: min(100%, 520px);
        flex-direction: column;
        text-align: center;
        gap: 18px;
        padding-block: clamp(32px, 12dvh, 108px) 16px;
    }
    .first-bot .bot-title-group { justify-items: center; gap: 8px; }
    .first-bot .bot-subtitle { margin: 0; text-wrap: pretty; color: var(--content); font-size: 1rem; }
    .first-bot .bot-header-actions { justify-content: center; }
    .bot-start-icon {
        display: grid;
        place-items: center;
        width: 48px;
        height: 48px;
        background: var(--group-bg);
        border-radius: var(--panel-radius);
        color: var(--content);
    }
    .bot-layout.single { grid-template-columns: minmax(0, 1fr); max-width: 880px; width: 100%; margin-inline: auto; }
    .bot-layout[hidden], .bot-sidebar[hidden] { display: none; }
    .bot-advanced { border: 0; border-radius: var(--field-radius); background: var(--glass-track-bg); }
    .bot-advanced-summary { display: flex; align-items: center; justify-content: space-between; gap: 10px; width: 100%; min-height: 44px; padding: 10px 14px; font-size: var(--text-panel); font-weight: 600; cursor: pointer; user-select: none; overflow-wrap: anywhere; }
    .bot-advanced-meta { font-size: var(--text-caption); font-weight: 450; color: var(--muted); }
    .bot-advanced-body { display: flex; flex-direction: column; gap: 12px; padding: 4px 14px 14px; }
    .bot-enabled-row { display: flex; flex-direction: row-reverse; align-items: center; justify-content: space-between; gap: 12px; padding-inline: 0; font-size: var(--text-panel); color: var(--content); cursor: pointer; min-height: var(--control-hit-size); }
    .bot-notice, .bot-error { margin: 0; padding: 10px 14px; border-radius: 12px; font-size: var(--text-detail); }
    .bot-notice { background: var(--group-bg); color: var(--content); }
    .bot-error { border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger); }
    .bot-layout { display: grid; grid-template-columns: minmax(220px, 270px) minmax(0, 1fr); gap: 16px; align-items: start; }
    .bot-sidebar { min-width: 0; display: flex; flex-direction: column; gap: 8px; }
    .bot-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; }
    .bot-item {
        width: 100%;
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 10px 12px;
        border-radius: var(--field-radius);
        border: 0;
        background: transparent;
        box-shadow: none;
        color: var(--content);
        text-align: start;
        transition: background-color var(--motion-fast) ease;
    }
    .bot-item:hover:not(:disabled) { background: var(--row-hover); }
    .bot-item[aria-current=true], .bot-item[aria-current=true]:hover:not(:disabled) { background: var(--row-selected); }
    .bot-item[aria-current=true] strong { font-weight: 650; }
    .bot-item[aria-current=true]::after {
        content: '';
        width: 5px;
        height: 10px;
        margin-inline-start: auto;
        flex: none;
        border: solid currentColor;
        border-width: 0 1.75px 1.75px 0;
        transform: rotate(45deg);
    }
    .bot-avatar { width: 32px; height: 32px; flex: none; border-radius: 50%; display: inline-flex; align-items: center; justify-content: center; font-size: var(--text-detail); font-weight: 650; color: #fff; background: var(--bot-accent, var(--primary)); overflow: hidden; }
    .bot-avatar.lg { width: 42px; height: 42px; border-radius: 50%; font-size: 1rem; }
    .bot-avatar-img { width: 100%; height: 100%; object-fit: cover; display: block; }
    .bot-avatar-upload-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-bottom: 4px; }
    .bot-item-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
    .bot-item-copy strong { font-size: var(--text-panel); font-weight: 550; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .bot-item-copy small { font-size: var(--text-caption); color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .bot-detail { display: flex; flex-direction: column; gap: 16px; padding: 18px; border-radius: var(--panel-radius); background: var(--surface); min-width: 0; }
    .bot-detail-head { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; }
    .bot-detail-title { display: flex; flex-direction: column; gap: 3px; flex: 1; min-width: 180px; }
    .bot-detail-title h3 { overflow-wrap: anywhere; margin: 0; font-size: 1rem; }
    .bot-ws-path { font-family: var(--font-mono, ui-monospace, monospace); font-size: var(--text-micro); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .bot-tabs { align-self: flex-start; }
    .bot-form { display: flex; flex-direction: column; gap: 12px; }
    .bot-form-row { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; }
    .bot-field { min-width: 0; display: flex; flex-direction: column; gap: 6px; font-size: var(--text-panel); }
    .bot-field > span { font-weight: 550; color: var(--content); }
    .bot-field :is(input, select, textarea) { min-width: 0; width: 100%; padding: 8px 12px; border-radius: var(--field-radius); border: 1px solid var(--input-border); background-color: var(--input-bg); color: var(--content); font-size: var(--text-panel); }
    .bot-field textarea {
        font-family: inherit;
        line-height: 1.5;
        field-sizing: content;
        min-block-size: calc(2lh + 18px);
        max-block-size: calc(6lh + 18px);
        resize: vertical;
    }
    .bot-field select { padding-inline-end: 32px; }
    .bot-swatches { display: flex; flex-wrap: wrap; gap: 2px; }
    .bot-swatches .bot-swatch {
        display: grid; place-items: center; place-content: center; padding: 0; border: 0;
        border-radius: 50%; width: 38px; height: 38px; min-height: 0; min-width: 0;
        background: transparent; box-shadow: none;
    }
    .bot-swatch::before {
        content: ''; grid-area: 1 / 1; width: 26px; height: 26px; border-radius: 50%; background: var(--swatch);
    }
    .bot-swatch:hover::before { box-shadow: 0 0 0 2px var(--surface), 0 0 0 3px var(--muted); }
    .bot-swatch.selected::before { box-shadow: 0 0 0 2px var(--surface), 0 0 0 4px var(--content); }
    .bot-swatch.selected::after {
        content: ''; grid-area: 1 / 1; width: 5px; height: 10px; transform: translateY(-1px) rotate(45deg);
        border: solid #fff; border-width: 0 2px 2px 0; filter: drop-shadow(0 1px 1px rgb(0 0 0 / .4));
    }
    .bot-form-actions { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 12px; padding-top: 6px; }
    .bot-doc-editor { display: flex; flex-direction: column; gap: 10px; }
    .bot-doc-bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; }
    .bot-doc-hint { font-size: var(--text-panel); color: var(--content); line-height: 1.5; max-width: 65ch; }
    .bot-doc-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .bot-dirty-pill { font-size: var(--text-micro); padding: 2px 8px; border-radius: 999px; background: color-mix(in srgb, var(--warning) 14%, transparent); color: var(--warning); font-weight: 600; }
    .bot-md-area { width: 100%; min-height: 320px; padding: 12px 14px; border-radius: 12px; border: 1px solid var(--input-border); background: var(--input-bg); color: var(--content); font-family: var(--font-mono, ui-monospace, monospace); font-size: var(--text-detail); line-height: 1.55; resize: vertical; box-sizing: border-box; }
    .bot-empty { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; padding: 28px 16px; text-align: center; }
    .bot-detail-title-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .bot-scope-badge { padding: 2px 8px; border-radius: 999px; font-size: var(--text-caption); font-weight: 550; color: var(--muted); background: var(--choice-bg); }
    .bot-scope-badge.mobile { background: color-mix(in srgb, var(--success) 12%, transparent); color: var(--success); }
    .bot-meta-pill { font-size: var(--text-caption); color: var(--muted); font-variant-numeric: tabular-nums; }
    .tab-dirty-dot { display: inline-block; width: 6px; height: 6px; border-radius: 999px; background: var(--warning); margin-inline-start: 5px; vertical-align: middle; }
    .bot-doc-stats { font-size: var(--text-micro); color: var(--muted); font-variant-numeric: tabular-nums; }
    .bot-recent-chats { display: flex; flex-direction: column; gap: 8px; margin-top: 6px; padding-top: 12px; border-top: 1px solid var(--hairline); }
    .bot-recent-chats h4 { margin: 0; font-size: var(--text-detail); font-weight: 600; color: var(--muted); text-wrap: balance; }
    .bot-recent-list { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 220px), 1fr)); gap: 6px; }
    .bot-recent-item { display: flex; min-width: 0; align-items: center; justify-content: space-between; gap: 8px; padding: 10px 12px; border: 0; box-shadow: none; border-radius: var(--field-radius); background: var(--glass-track-bg); color: var(--content); font-size: var(--text-detail); text-align: start; overflow-wrap: anywhere; }
    .bot-recent-item:hover:not(:disabled) { background: var(--row-hover); }
    .bot-recent-arrow { color: var(--muted); }
    .bot-filters { display: flex; flex-wrap: wrap; gap: 5px; }
    .bot-filter-pill { max-width: 100%; padding: 4px 10px; border-radius: 999px; border: 1px solid transparent; background: var(--choice-bg); box-shadow: none; color: var(--content); font-size: var(--text-detail); overflow-wrap: anywhere; }
    .bot-filter-pill.active, .bot-filter-pill.active:hover:not(:disabled) { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); font-weight: 600; }
    .bot-field .bot-model-missing, .bot-item-copy .bot-model-missing { color: var(--warning); }
    .bot-item-title-row { display: flex; align-items: center; gap: 6px; min-width: 0; }
    .bot-mobile-badge { padding: 1px 6px; border-radius: 999px; font-size: var(--text-micro); font-weight: 600; background: color-mix(in srgb, var(--success) 15%, transparent); color: var(--success); flex: none; }
    .bot-item-tags { display: flex; flex-wrap: wrap; gap: 4px; margin-top: 2px; }
    .bot-tag-chip { max-width: 100%; overflow-wrap: anywhere; font-size: var(--text-micro); color: var(--muted); }
    .bot-tags-editor { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; padding: 6px 8px; border-radius: var(--radius-control, 10px); border: 1px solid var(--input-border); background: var(--input-bg); }
    .bot-tag-pill { display: inline-flex; max-width: 100%; align-items: center; gap: 4px; padding: 2px 8px; border-radius: 999px; background: var(--choice-bg); color: var(--content); font-size: var(--text-detail); overflow-wrap: anywhere; }
    .bot-tag-remove { display: inline-grid; place-items: center; width: 24px; height: 24px; min-width: 24px; min-height: 24px; border: 0; border-radius: 50%; background: transparent; color: var(--muted); box-shadow: none; padding: 0; line-height: 1; }
    .bot-tag-remove:hover { background: var(--composer-pill-hover-bg); color: var(--content); }
    .bot-tags-editor:focus-within { outline: 2px solid var(--info); outline-offset: 1px; }
    .bot-tag-input { border: 0 !important; background: transparent !important; padding: 2px 4px !important; flex: 1; min-width: 110px; outline: none; }
    .bot-mobile-toggle-card { display: flex; flex-direction: row-reverse; align-items: center; justify-content: space-between; gap: 12px; padding: 12px 14px; border-radius: var(--field-radius); background: var(--glass-track-bg); cursor: pointer; }
    .bot-mobile-toggle-copy { display: flex; flex-direction: column; gap: 2px; }
    .bot-mobile-toggle-copy strong { font-size: var(--text-panel); font-weight: 550; color: var(--content); }
    .bot-field small, .bot-mobile-toggle-copy small { font-size: var(--text-panel); color: var(--content); line-height: 1.5; text-wrap: pretty; }
    .bot-muted { margin: 0; font-size: var(--text-detail); color: var(--muted); line-height: 1.5; }
    .compact-btn { min-height: 32px; padding: 5px 12px; font-size: var(--text-detail); border-radius: 8px; }
    .bot-crop-modal { width: min(340px, calc(100vw - 28px)); max-height: calc(100dvh - 28px); padding: 0; border: 0; border-radius: 18px; margin: auto; color: inherit; background: var(--surface); }
    .bot-crop-modal::backdrop { background: rgba(0, 0, 0, 0.55); }
    .bot-crop-dialog { width: min(100%, 340px); border-radius: 18px; border: 1px solid var(--glass-rim); background: var(--surface); padding: 16px; display: flex; flex-direction: column; gap: 12px; box-shadow: 0 20px 50px rgba(0, 0, 0, 0.35); }
    .bot-crop-head { display: flex; align-items: center; justify-content: space-between; }
    .bot-crop-stage { padding: 0; border: 0; flex: none; position: relative; width: 240px; height: 240px; margin: 0 auto; border-radius: 14px; overflow: hidden; background: #0b0c10; cursor: grab; touch-action: none; display: flex; align-items: center; justify-content: center; user-select: none; }
    .bot-crop-stage:active { cursor: grabbing; }
    .bot-crop-img { flex: none; max-width: none; pointer-events: none; will-change: transform; }
    .bot-crop-ring { position: absolute; inset: 0; border-radius: 50%; box-shadow: 0 0 0 999px rgba(0, 0, 0, 0.56); border: 1.5px solid rgba(255, 255, 255, 0.85); pointer-events: none; }
    .bot-crop-controls { display: flex; align-items: center; gap: 12px; }
    .bot-crop-preview { width: 44px; height: 44px; flex: none; border-radius: 50%; overflow: hidden; border: 1px solid var(--glass-rim); background: #0b0c10; display: flex; align-items: center; justify-content: center; }
    .bot-crop-preview img { flex: none; max-width: none; pointer-events: none; }
    .bot-crop-slider { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 4px; font-size: var(--text-caption); color: var(--muted); }
    .bot-crop-slider input { width: 100%; }
    .bot-crop-actions { display: flex; justify-content: flex-end; gap: 8px; }
    .bot-conflict { display: grid; min-width: 0; gap: 10px; font-size: var(--text-detail); }
    .bot-conflict pre { max-height: 25vh; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; margin: 0; padding: 12px; background: var(--canvas); border-radius: 10px; }
    .bot-back { display: none; }
    .bot-detail[aria-busy="true"] { cursor: progress; }
    @container bots (max-width: 760px) {
        .bot-layout { grid-template-columns: minmax(0, 1fr); gap: 12px; }
        .showing-detail .bot-sidebar, .showing-detail .bot-header, .bot-mgr:not(.showing-detail) .bot-detail { display: none; }
        .bot-list { gap: 0; overflow: hidden; border-radius: var(--panel-radius); background: var(--group-bg); }
        .bot-list li + li { border-top: 1px solid var(--row-divider); }
        .bot-list .bot-item, .bot-list .bot-item[aria-current='true'] { border-radius: 0; background: transparent; }
        .bot-list .bot-item:active { background: var(--row-selected); }
        .bot-list .bot-item::after, .bot-list .bot-item[aria-current='true']::after {
            content: ''; flex: none; width: 7px; height: 7px; margin-inline: auto 4px; border: solid var(--muted); border-width: 1.5px 1.5px 0 0;
            background: none; -webkit-mask: none; mask: none; transform: rotate(45deg);
        }
        .bot-back { display: inline-flex; justify-self: start; align-self: flex-start; }
        .bot-detail { padding: 14px; gap: 12px; }
        .bot-detail-title { min-width: min(135px, 100%); }
        .bot-tabs { width: 100%; }
        .bot-tab { flex: 1 0 auto; padding-inline: 6px; }
        .bot-doc-actions button, .bot-form-actions button, .bot-header-actions button, .bot-tab, .compact-btn, .bot-filter-pill { min-height: 44px; }
        .bot-field :is(input, select, textarea), .bot-md-area { font-size: max(16px, 1rem); }
        .bot-swatches { display: grid; grid-template-columns: repeat(8, minmax(0, 1fr)); max-width: 390px; }
        .bot-swatches .bot-swatch { width: 44px; height: 44px; justify-self: center; }
        .bot-form-row { grid-template-columns: minmax(0, 1fr); }
    }
    @media (max-width: 760px) { .bot-mgr { padding: 4px var(--mobile-gutter, 16px) 24px; } .bot-mgr.showing-detail { padding-top: calc(4px + env(safe-area-inset-top, 0px)); } .bot-subtitle { font-size: var(--text-section); line-height: 1.5; } }
    @container bots (max-width: 400px) {
        .bot-tabs { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); }
        .bot-tab { min-width: 0; overflow-wrap: anywhere; }
        .bot-swatches { grid-template-columns: repeat(4, minmax(0, 1fr)); }
    }
</style>
