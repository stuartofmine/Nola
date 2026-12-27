<script lang="ts">
    import ChatConversationManager from '../components/ChatConversationManager.svelte';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import { handoffPickerPath, isHandoffClient } from '../lib/handoffDirectory';
    import { locale, t } from '../lib/i18n';
    let width = $state(window.innerWidth);
</script>
<svelte:window bind:innerWidth={width} />
<svelte:head><title>{t($locale, 'chatConversations.title')} — Nola</title></svelte:head>
<main id="page-main" tabindex="-1" class="conversation-list-page">
    <ChatConversationManager layout="page" activeId={null} generation={0} showHistoryActions={false}
        onhandoff={isHandoffClient(width) ? () => navigateWorkspace(handoffPickerPath) : undefined}
        onselect={conversation => navigateWorkspace(`/chat?conversation=${encodeURIComponent(conversation.conversationId)}`)} />
</main>
<style>
    .conversation-list-page { min-height: 100dvh; max-width: 760px; margin-inline: auto; padding: max(16px, env(safe-area-inset-top)) 16px max(16px, env(safe-area-inset-bottom)); background: var(--canvas); }
    .conversation-list-page :global(.group-title) { text-transform: capitalize; }
    @media (max-width: 760px) {
        .conversation-list-page {
            display: flex; flex-direction: column; width: 100%; min-height: 0; flex: 1;
            padding-inline: var(--mobile-gutter, 16px); padding-top: var(--mobile-heading-top);
        }
    }
    @media(min-width: 761px) {
        .conversation-list-page {
            max-width: 920px;
            min-height: 100%;
            background: transparent;
            padding: 20px 28px 36px;
        }
    }
</style>
