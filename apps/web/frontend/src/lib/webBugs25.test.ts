import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { localizedKindLabel, localizedRoleLabel } from './inspectorLabels.ts';
import { supportedLocales, t } from './i18n.ts';

function readFrontend(relPath: string): string {
    return readFileSync(new URL(relPath, import.meta.url), 'utf8');
}

test('inspectorLabels localizes known roles and kinds across all 9 locales and falls back safely', () => {
    const roles = ['user', 'assistant', 'system', 'tool'];
    const kinds = ['document', 'memory', 'file', 'image', 'attachment', 'output', 'code', 'text'];

    for (const loc of supportedLocales) {
        for (const role of roles) {
            const label = localizedRoleLabel(loc, role);
            assert.ok(label.length > 0 && !label.startsWith('chatInspector.'), `role ${role} in ${loc}`);
        }
        for (const kind of kinds) {
            const label = localizedKindLabel(loc, kind);
            assert.ok(label.length > 0 && !label.startsWith('chatInspector.'), `kind ${kind} in ${loc}`);
        }
        assert.equal(localizedRoleLabel(loc, 'custom_role'), 'custom_role');
        assert.equal(localizedKindLabel(loc, 'custom_kind'), 'custom_kind');
        assert.equal(localizedRoleLabel(loc, 'constructor'), 'constructor');
        assert.equal(localizedKindLabel(loc, 'toString'), 'toString');

        const mainBadge = t(loc, 'chatInspector.worktreeMain');
        const dirtyBadge = t(loc, 'chatInspector.worktreeDirty');
        assert.ok(mainBadge.length > 0 && mainBadge !== 'chatInspector.worktreeMain', `worktreeMain in ${loc}`);
        assert.ok(dirtyBadge.length > 0 && dirtyBadge !== 'chatInspector.worktreeDirty', `worktreeDirty in ${loc}`);
    }
});

test('ModelTest routes selected endpoint id and passes modelId/modelSource to streamV2ChatMessage', () => {
    const src = readFrontend('../pages/ModelTest.svelte');
    assert.ok(src.includes("target === 'local' ? 'local' : activeRemote?.endpoint?.id || ''"));
    assert.ok(src.includes('{ modelId: model.id, modelSource }'));
});

test('Chat.svelte guards file drop, touch contrast, Escape, Surface refresh, branching, copy toast, keyed attachments, and draft timer cleanup', () => {
    const src = readFrontend('../pages/Chat.svelte');
    // #3: preventDefault before streaming guard on drop
    const dropIdx = src.indexOf('async function handleComposerDrop');
    const dropSnippet = src.slice(dropIdx, dropIdx + 320);
    assert.ok(dropSnippet.indexOf('event.preventDefault()') < dropSnippet.indexOf('if (streaming'));
    // #4: touch light-mode user action contrast
    assert.ok(src.includes('.message.user .user-floating-actions .msg-action'));
    assert.ok(src.includes('color-mix(in srgb, var(--user-bubble-ink) 80%, transparent)'));
    // #8: Escape clears confirmEditIndex
    assert.ok(src.includes('confirmEditIndex !== null'));
    // #11: Surface onrefresh race & error guard
    const refreshIdx = src.indexOf('onrefresh={async () => {');
    const refreshSnippet = src.slice(refreshIdx, refreshIdx + 1200);
    assert.ok(refreshSnippet.includes('const serial = generation'));
    assert.ok(refreshSnippet.includes('try {'));
    assert.ok(refreshSnippet.includes('catch (cause)'));
    // #12: branchActiveConversation lock & generation guard
    assert.ok(src.includes('let branching = $state(false)'));
    assert.ok(src.includes('disabled={streaming || branching || !messages.length}'));
    // #13: error-recovery copy failure toast
    assert.ok(src.includes("pushToast(t($locale, 'chatPage.copyFailed'), 'error')"));
    // #18: keyed attachments
    assert.ok(src.includes('{#each msg.attachments as att, attIdx (attachmentItemKey(msg.id, attIdx, att.name))}'));
    assert.ok(src.includes('{#each attachments as att, idx (stagedAttachmentKey(att))}'));
    // #24: draft-sync timer cleanup on delete and unmount
    assert.ok(src.includes('cancelDraftSyncTimer(ev.conversationId)'));
    assert.ok(src.includes('flushAllDraftSyncTimers()'));
});

test('ExpertRoomManager clears stale sessionId, binds template select, guards Escape while saving, and sets starter-rail flex-shrink', () => {
    const src = readFrontend('../components/ExpertRoomManager.svelte');
    // #5: clear stale sessionId on previously attached room
    assert.ok(src.includes('if (!isSame && item.sessionId === conversationId)'));
    // #14: bind selectedTemplateId and reset on form reset / edit
    assert.ok(src.includes('bind:value={selectedTemplateId}'));
    assert.ok(src.includes("selectedTemplateId = ''"));
    // #23: Escape guard while saving & starter-rail flex-shrink
    assert.ok(src.includes('if (!saving) onclose?.();'));
    assert.ok(src.includes('flex-shrink: 0;'));
});

test('Inspector panels report settled errors, close overlay on recall jump, guard Escape, and localize badges', () => {
    const browserPdf = readFrontend('../components/InspectorBrowserPdfPanel.svelte');
    assert.ok(browserPdf.includes('isAbortError(browserRes.reason)'));
    assert.ok(browserPdf.includes('isAbortError(pdfRes.reason)'));

    const recall = readFrontend('../components/InspectorRecallPanel.svelte');
    assert.ok(recall.includes('onjump?: () => void'));
    assert.ok(recall.includes('onjump?.()'));
    assert.ok(recall.includes('localizedRoleLabel($locale, hit.role)'));
    assert.ok(recall.includes('localizedKindLabel($locale, hit.kind)'));

    const artifacts = readFrontend('../components/InspectorArtifactsPanel.svelte');
    assert.ok(artifacts.includes('localizedKindLabel($locale, art.kind)'));

    const inspector = readFrontend('../components/ConversationInspector.svelte');
    assert.ok(inspector.includes('if (!overlay && !activePreview && !focusInsideDrawer) return;'));
    assert.ok(inspector.includes('onjump={() => { if (overlay) onclose(); }}'));

    const worktrees = readFrontend('../components/WorkspaceWorktreesPanel.svelte');
    assert.ok(worktrees.includes("t($locale, 'chatInspector.worktreeMain')"));
    assert.ok(worktrees.includes("t($locale, 'chatInspector.worktreeDirty')"));
});

test('Pages and shared components handle reactive query params, embedded title, tab notice isolation, streaming copy, backdrop dismiss, and Retry', () => {
    const results = readFrontend('../pages/Results.svelte');
    assert.ok(results.includes("$derived(pageLocation.read().searchParams.get('sourceId'))"));

    const activity = readFrontend('../pages/Activity.svelte');
    assert.ok(activity.includes('$derived(activityOwner(page.read()))'));

    const capabilities = readFrontend('../pages/Capabilities.svelte');
    assert.ok(capabilities.includes('const requestedTab = $derived.by'));

    const automations = readFrontend('../pages/Automations.svelte');
    assert.ok(automations.includes('{#if !embedded && pageLocation.active()}'));

    const dataSources = readFrontend('../pages/DataSources.svelte');
    const panelStart = dataSources.indexOf('id="data-panel-sources"');
    const noticePos = dataSources.indexOf('{#if notice && !editorId}');
    assert.ok(panelStart > 0 && noticePos > panelStart);

    const markdown = readFrontend('../components/Markdown.svelte');
    assert.ok(markdown.includes('if (untrack(() => streaming)) return;'));

    const app = readFrontend('../App.svelte');
    assert.ok(app.includes('let currentSearch = $state(initialLocation.search)'));
    assert.ok(app.includes("aria-current={activePluginPageId === pluginPage.id ? 'page' : undefined}"));

    const reader = readFrontend('../components/ChatTextReaderDialog.svelte');
    assert.ok(reader.includes('use:dialogBackdropDismiss={() => close()}'));

    const pageTab = readFrontend('../components/WorkspacePageTab.svelte');
    assert.ok(pageTab.includes('let page = $state(load?.())'));
    assert.ok(pageTab.includes("t($locale, 'shell.retry')"));
});
