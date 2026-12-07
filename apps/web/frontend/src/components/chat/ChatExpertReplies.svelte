<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import { resolveReplyAttribution } from '../../lib/replyAttribution';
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
        {@const attr = resolveReplyAttribution({
            replyAttribution: reply.replyAttribution,
            expertId: reply.expertId,
            expertName: reply.expertName,
            backendId: reply.backendId,
            backendName: reply.backendName,
            modelId: reply.modelId,
        })}
        {@const isHybrid = attr.kind === 'expert_via_external'}
        <section
            class="expert-reply-card"
            class:hybrid={isHybrid}
            data-attribution={attr.kind}
            style:--expert-accent={palette.accent}
            style:--expert-light={palette.light}
            style:--expert-dark={palette.dark}
        >
            <header class="expert-reply-head">
                <span class="expert-glass-pill">
                    <svg class="expert-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                        <path d="M8 1.75 9.65 5.85 14 7.5 9.65 9.15 8 13.25 6.35 9.15 2 7.5 6.35 5.85 8 1.75Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" />
                    </svg>
                    <strong class="expert-name">{attr.expert_name ?? reply.expertName}</strong>
                    <span class="expert-kind-tag">{t($locale, 'chatInspector.attributionExpert')}</span>
                </span>
                {#if isHybrid && (attr.backend_name || attr.backend_id)}
                    <span class="expert-via-pill">
                        {t($locale, 'chatInspector.attributionViaBackend', { backend: attr.backend_name ?? attr.backend_id ?? '' })}
                    </span>
                {/if}
                {#if reply.role}<span class="expert-reply-meta">{reply.role}</span>{/if}
                {#if attr.model_id}
                    <code class="expert-reply-model">{attr.model_id}</code>
                {/if}
                {#if reply.status && ['completed', 'failed', 'cancelled', 'incomplete'].includes(reply.status)}
                    <span class="expert-reply-status">{t($locale, reply.status === 'completed' ? 'activity.status.action_completed' : `activity.status.${reply.status}`)}</span>
                {/if}
            </header>
            <div class="expert-reply-body">
                <Markdown source={reply.content} />
                {#if reply.error}<p class="expert-reply-error">{reply.error}</p>{/if}
            </div>
        </section>
    {/each}
</div>

<style>
    .expert-replies {
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .expert-reply-card {
        position: relative;
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 12px 14px 12px 18px;
        border-radius: 14px;
        border: 1px solid color-mix(in srgb, var(--attr-expert-border) 65%, var(--glass-rim));
        background: color-mix(in srgb, var(--attr-expert-bg) 55%, var(--glass-bg));
        backdrop-filter: blur(18px) saturate(160%);
        -webkit-backdrop-filter: blur(18px) saturate(160%);
        box-shadow: var(--glass-inset-highlight);
    }
    .expert-reply-card::before {
        content: '';
        position: absolute;
        left: 5px;
        top: 10px;
        bottom: 10px;
        width: 2.5px;
        border-radius: 999px;
        background: var(--attr-expert-accent);
    }
    .expert-reply-card.hybrid::before {
        background: linear-gradient(180deg, var(--attr-expert-accent) 0%, var(--attr-external-accent) 100%);
    }
    .expert-reply-head {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 6px;
        font-size: 12px;
    }
    .expert-glass-pill {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        padding: 3px 9px 3px 7px;
        border-radius: 999px;
        color: var(--attr-expert-accent);
        background: var(--attr-expert-bg);
        border: 1px solid var(--attr-expert-border);
        box-shadow: inset 0 1px 0 var(--glass-specular-top);
    }
    .expert-icon {
        width: 13px;
        height: 13px;
        flex: none;
    }
    .expert-name {
        color: var(--content);
        font-weight: 650;
        font-size: 12.5px;
        letter-spacing: -0.01em;
    }
    .expert-kind-tag {
        padding: 1px 6px;
        border-radius: 999px;
        font-size: 10.5px;
        font-weight: 600;
        color: var(--attr-expert-accent);
        background: color-mix(in srgb, var(--attr-expert-accent) 13%, transparent);
    }
    .expert-via-pill {
        display: inline-flex;
        align-items: center;
        padding: 2.5px 8px;
        border-radius: 999px;
        font-size: 11px;
        font-weight: 600;
        color: var(--attr-external-accent);
        background: var(--attr-external-bg);
        border: 1px solid var(--attr-external-border);
        box-shadow: inset 0 1px 0 var(--glass-specular-top);
    }
    .expert-reply-meta,
    .expert-reply-status {
        padding: 1.5px 7px;
        border-radius: 999px;
        border: 1px solid var(--hairline);
        background: var(--composer-pill-bg);
        font-size: 10.5px;
        color: var(--muted);
    }
    .expert-reply-model {
        font-family: var(--font-code);
        font-size: 10.5px;
        color: var(--muted);
        padding: 1.5px 7px;
        border-radius: 999px;
        background: var(--composer-pill-bg);
        border: 1px solid var(--hairline);
    }
    .expert-reply-body {
        font-size: 13.5px;
    }
    .expert-reply-error {
        color: var(--danger);
        margin-top: 6px;
    }
</style>
