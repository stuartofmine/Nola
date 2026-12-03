<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import type { V2Message } from '../../lib/v2Chat';
    import Markdown from '../Markdown.svelte';

    let {
        replies,
        resolveAccent,
    }: {
        replies: NonNullable<V2Message['expertReplies']>;
        resolveAccent: (expertId?: string, expertName?: string, explicitColor?: string) => {
            accent: string;
            light: string;
            dark: string;
        };
    } = $props();
</script>

<div class="expert-replies" aria-label={t($locale, 'chatInspector.expertReplies')}>
    {#each replies as reply, rIdx (`${reply.expertId ?? reply.expertName}-${rIdx}`)}
        {@const palette = resolveAccent(reply.expertId, reply.expertName, reply.color)}
        <section
            class="expert-reply-card"
            style:--expert-accent={palette.accent}
            style:--expert-light={palette.light}
            style:--expert-dark={palette.dark}
        >
            <header class="expert-reply-head">
                <span class="expert-reply-avatar" aria-hidden="true">
                    {Array.from(reply.expertName.trim())[0] ?? 'E'}
                </span>
                <strong>@{reply.expertName}</strong>
                {#if reply.role}<span class="expert-reply-meta">{reply.role}</span>{/if}
                {#if reply.status && ['completed', 'failed', 'cancelled', 'incomplete'].includes(reply.status)}
                    <span class="expert-reply-status">{t($locale, reply.status === 'completed' ? 'activity.status.action_completed' : `activity.status.${reply.status}`)}</span>
                {/if}
            </header>
            <div class="expert-reply-body">
                <Markdown source={reply.content} />
                {#if reply.error}<p>{reply.error}</p>{/if}
            </div>
        </section>
    {/each}
</div>

<style>
    .expert-replies {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .expert-reply-card {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding: 10px 12px;
        border-radius: 10px;
        border: 1px solid var(--border);
        border-left: 3px solid var(--expert-accent, var(--info));
        background: var(--expert-light, var(--canvas));
    }
    .expert-reply-head {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 6px;
        font-size: 12px;
    }
    .expert-reply-avatar {
        width: 22px;
        height: 22px;
        border-radius: 7px;
        display: grid;
        place-items: center;
        font-size: 11px;
        font-weight: 700;
        color: #fff;
        background: var(--expert-accent, var(--info));
        flex: none;
    }
    .expert-reply-meta,
    .expert-reply-status {
        padding: 1px 6px;
        border-radius: 999px;
        border: 1px solid var(--border);
        font-size: 10px;
        color: var(--muted);
    }
    .expert-reply-body {
        font-size: 13px;
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .expert-reply-card {
            background: var(--expert-dark, var(--panel));
        }
    }
    :global(:root[data-appearance='dark']) .expert-reply-card {
        background: var(--expert-dark, var(--panel));
    }
</style>
