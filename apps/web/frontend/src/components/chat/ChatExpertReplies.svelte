<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import { resolveReplyAttribution } from '../../lib/replyAttribution';
    import type { V2Message } from '../../lib/v2Chat';
    import { externalAgentTone } from '../../lib/externalAgents';
    import { identityAccent, identityBubble } from '../../lib/identityColors';
    import Markdown from '../Markdown.svelte';

    let { replies, expertColor }: {
        replies: NonNullable<V2Message['expertReplies']>;
        expertColor: (expertId?: string, expertName?: string) => string | undefined;
    } = $props();
</script>

<div class="expert-replies" aria-label={t($locale, 'chatInspector.expertReplies')}>
    {#each replies as reply, rIdx (`${reply.expertId ?? reply.expertName}-${rIdx}`)}
        {@const color = expertColor(reply.expertId, reply.expertName)}
        {@const attr = resolveReplyAttribution(reply)}
        {@const isHybrid = attr.kind === 'expert_via_external'}
        <section
            class="expert-reply-card"
            class:hybrid={isHybrid}
            data-attribution={attr.kind}
            style:--expert-accent={identityAccent(color)}
            style:--expert-bubble={identityBubble(color)}
            style:--agent-tone={isHybrid ? externalAgentTone(attr.backend_id ?? attr.backend_name) : undefined}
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
                    <span class="expert-via-pill">{t($locale, 'chatInspector.attributionViaBackend', { backend: attr.backend_name ?? attr.backend_id ?? '' })}</span>
                {/if}
                {#if reply.role}<span class="expert-reply-meta">{reply.role}</span>{/if}
                {#if attr.model_id}<code class="expert-reply-model">{attr.model_id}</code>{/if}
                {#if reply.status && ['completed', 'failed', 'cancelled', 'incomplete'].includes(reply.status)}
                    <span class="expert-reply-status">{t($locale, reply.status === 'completed' ? 'activity.status.action_completed' : `activity.status.${reply.status}`)}</span>
                {/if}
            </header>
            <div class="expert-reply-body">
                <Markdown prose source={reply.content} />
                {#if reply.error}<p class="expert-reply-error">{reply.error}</p>{/if}
            </div>
        </section>
    {/each}
</div>

<style>
    .expert-replies, .expert-reply-card { display: flex; flex-direction: column; }
    .expert-replies { gap: 10px; }
    .expert-reply-card { position: relative; gap: 8px; padding-block: 12px; padding-inline: 18px 14px; border-radius: 14px; border: 1px solid color-mix(in srgb, var(--expert-accent) 16%, var(--glass-rim)); background: var(--expert-bubble); box-shadow: var(--glass-inset-highlight); }
    .expert-reply-card::before { content: ''; position: absolute; inset-inline-start: 5px; top: 10px; bottom: 10px; width: 2.5px; border-radius: 999px; background: var(--expert-accent); }
    .expert-reply-card.hybrid::before { background: linear-gradient(180deg, var(--expert-accent) 0%, var(--agent-tone) 100%); }
    .expert-reply-head { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; font-size: var(--text-caption); }
    .expert-glass-pill { display: inline-flex; align-items: center; gap: 6px; padding-block: 3px; padding-inline: 7px 9px; border-radius: 999px; color: var(--expert-accent); background: color-mix(in srgb, var(--expert-accent) 11%, transparent); border: 1px solid color-mix(in srgb, var(--expert-accent) 24%, transparent); box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .expert-icon { width: 13px; height: 13px; flex: none; }
    .expert-name { color: var(--content); font-weight: 650; font-size: var(--text-detail); letter-spacing: -0.01em; }
    .expert-kind-tag { padding: 1px 6px; border-radius: 999px; font-size: var(--text-micro); font-weight: 600; color: var(--expert-accent); background: color-mix(in srgb, var(--expert-accent) 13%, transparent); }
    .expert-via-pill { display: inline-flex; align-items: center; padding: 2.5px 8px; border-radius: 999px; font-size: var(--text-micro); font-weight: 600; color: var(--agent-tone); background: color-mix(in srgb, var(--agent-tone) 11%, transparent); border: 1px solid color-mix(in srgb, var(--agent-tone) 24%, transparent); box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .expert-reply-meta, .expert-reply-status, .expert-reply-model { padding: 1.5px 7px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--composer-pill-bg); font-size: var(--text-micro); color: var(--muted); }
    .expert-reply-model { font-family: var(--font-code); }
    .expert-reply-body { --text-prose: 0.875rem; --prose-leading: 1.6; font-size: 0.875rem; }
    .expert-reply-error { color: var(--danger); margin-top: 6px; }
</style>
