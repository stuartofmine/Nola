<script lang="ts">
	import { locale, t } from '../../../../lib/i18n';
	import { markdownImageHref } from '../../../../lib/markdown';
	import { inheritedPresentationOnly } from '../../render/context';
	import { iconPath } from './icons.js';

	interface Props {
		/** Only there when Core lets this address be loaded. */
		src?: string;
		alt?: string;
		caption?: string;
		ratio?: number;
		fit?: 'cover' | 'contain';
		width?: number;
		weight?: number;
	}

	let { src, alt = '', caption = '', ratio = 1.5, fit = 'cover', width, weight }: Props = $props();

	const presentationOnly = inheritedPresentationOnly();
	const href = $derived(src ? markdownImageHref(src) : undefined);
	const label = $derived(alt || caption || t($locale, 'shell.markdown.view_image'));
	// Which address has arrived or failed, so that the next one starts anew.
	let loaded = $state('');
	let failed = $state('');

	/** A picture from the cache has ended before its `load` can be heard. */
	function settled(image: HTMLImageElement) {
		if (image.complete && image.naturalWidth > 0) loaded = href ?? '';
	}
</script>

{#snippet picture()}
	{#if href && failed !== href}
		{#key href}
			<img src={href} alt={label} loading="lazy" decoding="async" referrerpolicy="no-referrer" draggable="false" class:shown={loaded === href}
				style:object-fit={fit} use:settled onload={() => (loaded = href)} onerror={() => (failed = href)} />
		{/key}
	{:else}
		<span class="missing">
			<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={iconPath('photo')} /></svg>
			<span>{label}</span>
		</span>
	{/if}
{/snippet}

<figure class="a2ui-image" class:small={width !== undefined} style:flex-grow={weight} style:width={width ? `${width}px` : undefined}>
	{#if href && !presentationOnly()}
		<a class="frame" style:aspect-ratio={ratio} {href} target="_blank" rel="noopener noreferrer" title={label}>{@render picture()}</a>
	{:else}
		<span class="frame" style:aspect-ratio={ratio}>{@render picture()}</span>
	{/if}
	{#if caption}<figcaption>{caption}</figcaption>{/if}
</figure>

<style>
	.a2ui-image {
		display: flex;
		flex-direction: column;
		gap: 6px;
		min-width: 0;
		max-width: 100%;
		margin: var(--a2ui-space-leaf);
	}
	.a2ui-image.small { max-width: none; }
	/* The room is there before the picture is, so nothing moves when it arrives. */
	.frame {
		position: relative;
		display: block;
		width: 100%;
		max-height: 420px;
		overflow: hidden;
		border-radius: var(--a2ui-radius);
		background: var(--a2ui-subtle-bg);
		box-shadow: inset 0 0 0 1px var(--a2ui-hairline);
	}
	.frame:focus-visible { outline: 2px solid var(--a2ui-color-primary); outline-offset: 2px; }
	img {
		display: block;
		width: 100%;
		height: 100%;
		opacity: 0;
		transition: opacity 260ms ease;
	}
	img.shown { opacity: 1; }
	.missing {
		position: absolute;
		inset: 0;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 6px;
		padding: 10px;
		font-size: 0.8rem;
		line-height: 1.35;
		text-align: center;
		color: var(--a2ui-color-text-muted);
	}
	.missing span { display: -webkit-box; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow-wrap: anywhere; }
	.small .missing span { display: none; }
	figcaption {
		font-size: 0.78rem;
		line-height: 1.4;
		color: var(--a2ui-color-text-muted);
		overflow-wrap: anywhere;
	}
</style>
