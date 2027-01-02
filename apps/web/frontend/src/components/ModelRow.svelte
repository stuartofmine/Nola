<script lang="ts">
    import type { Snippet } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import type { RemoteProfile } from '../lib/modelProfiles';
    import ActionMenu from './ActionMenu.svelte';

    /** One model of a connection: what it can do, whether it is the default, and its switch. */
    let { model, on, connected = true, isDefault, busy = false, onToggle, onDefault, onOpen, children }: {
        model: RemoteProfile; on: boolean; connected?: boolean; isDefault: boolean; busy?: boolean;
        onToggle: (on: boolean) => void; onDefault: () => void;
        /** Opens the settings of the model, if this page can change them. */
        onOpen?: () => void;
        children?: Snippet;
    } = $props();
    const name = $derived(model.displayName || model.modelName);
    const chat = $derived(model.capabilities.includes('chat') && !model.executionCapabilities?.imageGeneration && !model.executionCapabilities?.videoGeneration);
    const detail = $derived.by(() => {
        const can = model.executionCapabilities, context = Number(model.contextWindow ?? model.parameters?.maxContextLength ?? 0);
        const size = context >= 1_000_000 ? `${+(context / 1_000_000).toFixed(1)}M` : `${Math.round(context / 1000)}K`;
        const abilities = can?.imageGeneration ? ['image_generation'] : can?.videoGeneration ? ['video_generation']
            : [...(can?.reasoning ? ['reasoning'] : []), ...(can?.imageInput ? ['image_input'] : [])];
        return [
            ...(name !== model.modelName ? [model.modelName] : []),
            ...abilities.map(key => t($locale, `remote.execution.${key}`)),
            ...(can && !can.toolCalls && !can.imageGeneration && !can.videoGeneration ? [t($locale, 'remote.execution_text_only')] : []),
            ...(context ? [t($locale, 'remote.context_size', { size })] : []),
        ].join(' · ');
    });
</script>

{#snippet identity()}<h2>{name}</h2>{#if detail}<p>{detail}</p>{/if}{/snippet}
<article class="model" class:off={!on}>
    {#if onOpen}<button type="button" class="identity" aria-label={`${t($locale, 'models.configure')}: ${name}`} disabled={busy} onclick={onOpen}>{@render identity()}</button>
    {:else}<div class="identity">{@render identity()}</div>{/if}
    {#if isDefault}<span class="default-badge">{t($locale, 'remote.default_active')}</span>
    {:else if connected && on && chat}<button type="button" class="use-default-btn" onclick={onDefault}>{t($locale, 'remote.set_default')}</button>{/if}
    <label class="model-toggle"><input type="checkbox" role="switch" checked={on} disabled={!connected} aria-label={`${t($locale, 'remote.enable_model')}: ${name}`} onchange={event => onToggle(event.currentTarget.checked)} /></label>
    <ActionMenu label={`${t($locale, 'remote.more_actions')}: ${name}`}>
        {#if connected && on && chat}<a class="button" href={'/model-test?profile=' + encodeURIComponent(model.id)}>{t($locale, 'modelTest.title')}</a>{/if}
        {#if chat && !isDefault}<button type="button" disabled={!connected} onclick={onDefault}>{t($locale, 'remote.set_default')}</button>{/if}
        {@render children?.()}
    </ActionMenu>
</article>

<style>
    .model { display: flex; align-items: center; gap: 8px; min-height: 56px; border-top: 1px solid var(--hairline); }
    .identity { display: block; flex: 1; min-width: 0; margin-inline-start: -8px; padding: 8px; border: 0; border-radius: var(--field-radius); background: transparent; box-shadow: none; color: var(--content); text-align: start; white-space: normal; }
    h2 { margin: 0; overflow-wrap: anywhere; font-size: .9375rem; font-weight: 550; line-height: 1.4; }
    p { margin: 1px 0 0; overflow-wrap: anywhere; color: var(--muted); font-size: var(--text-detail); font-weight: 400; line-height: 1.4; }
    .off h2 { color: var(--muted); font-weight: 450; }
    .default-badge { flex: none; padding: 3px 10px; border-radius: 999px; background: color-mix(in srgb, var(--success) 14%, transparent); color: var(--success); font-size: var(--text-caption); font-weight: 600; white-space: nowrap; }
    .use-default-btn { flex: none; min-height: max(30px, var(--control-hit-size)); padding: 3px 12px; border-color: transparent; border-radius: var(--button-radius); background: transparent; box-shadow: none; color: var(--muted); font-size: var(--text-button); }
    .model-toggle { display: grid; place-items: center; flex: none; min-width: var(--control-hit-size); min-height: var(--control-hit-size); } .model-toggle input { width: auto; margin: 0; }
    @media (hover: hover) {
        button.identity:hover:not(:disabled) { background: var(--row-hover); }
        /* The offer appears with the row, so a long list stays quiet. */
        .use-default-btn { opacity: 0; } .model:is(:hover, :focus-within) .use-default-btn { opacity: 1; } .use-default-btn:hover { color: var(--content); }
    }
    @container (max-width: 650px) { .use-default-btn { display: none; } }
    @media (max-width: 760px) { h2 { font-size: 1rem; } }
</style>
