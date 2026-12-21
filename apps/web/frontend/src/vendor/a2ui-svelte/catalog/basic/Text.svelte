<script lang="ts">
	import { isPlainText, renderMarkdown } from './markdown.js';

	type TextVariant = 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'h6' | 'heading' | 'title' | 'subtitle' | 'caption' | 'body';

	interface Props {
		text?: unknown;
		variant?: TextVariant;
		weight?: number | string;
		ariaLabel?: string;
	}

	let { text = '', variant = 'body', weight, ariaLabel }: Props = $props();

	const HEADING_VARIANTS = new Set<string>(['h1', 'h2', 'h3', 'h4', 'h5', 'h6']);

	const value = $derived(text === null || text === undefined ? '' : String(text));
	// Escaping happens inside renderMarkdown; plain strings skip it entirely.
	const plain = $derived(isPlainText(value));
	const headingTag = $derived(
		HEADING_VARIANTS.has(variant) ? variant : variant === 'heading' ? 'h3' : null
	);
	const flexGrow = $derived(typeof weight === 'number' ? weight : undefined);
	const fontWeight = $derived.by(() => {
		if (typeof weight !== 'string') return undefined;
		switch (weight.toLowerCase()) {
			case 'bold':
				return 700;
			case 'semibold':
			case 'semi-bold':
				return 600;
			case 'medium':
				return 500;
			case 'normal':
			case 'regular':
				return 400;
			default:
				return undefined;
		}
	});
</script>

{#if headingTag}
	<svelte:element
		this={headingTag}
		class="a2ui-text a2ui-heading"
		class:a2ui-markdown={!plain}
		class:h1={variant === 'h1'}
		class:h2={variant === 'h2'}
		class:h3={variant === 'h3' || variant === 'heading'}
		class:h4={variant === 'h4'}
		class:h5={variant === 'h5'}
		class:h6={variant === 'h6'}
		style:flex-grow={flexGrow}
		style:font-weight={fontWeight}
		aria-label={ariaLabel}
	>
		{#if plain}
			{value}
		{:else}
			{@html renderMarkdown(value)}
		{/if}
	</svelte:element>
{:else if plain}
	<span
		class="a2ui-text"
		class:title={variant === 'title'}
		class:subtitle={variant === 'subtitle'}
		class:caption={variant === 'caption'}
		style:flex-grow={flexGrow}
		style:font-weight={fontWeight}
		aria-label={ariaLabel}>{value}</span
	>
{:else}
	<div
		class="a2ui-text a2ui-markdown"
		class:title={variant === 'title'}
		class:subtitle={variant === 'subtitle'}
		class:caption={variant === 'caption'}
		style:flex-grow={flexGrow}
		style:font-weight={fontWeight}
		aria-label={ariaLabel}
	>
		{@html renderMarkdown(value)}
	</div>
{/if}

<style>
	.a2ui-text {
		margin: var(--a2ui-space-leaf);
		color: var(--a2ui-color-text);
		font-size: 0.875rem;
		line-height: 1.6;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.a2ui-heading {
		margin: 0 0 0.25em;
		line-height: 1.35;
		font-weight: 600;
	}
	.a2ui-heading.h1 {
		font-size: 1.5rem;
		font-weight: 650;
	}
	.a2ui-heading.h2 {
		font-size: 1.25rem;
		font-weight: 650;
	}
	.a2ui-heading.h3 {
		font-size: 0.975rem;
		line-height: 1.4;
	}
	.a2ui-heading.h4 {
		font-size: 0.9375rem;
	}
	.a2ui-heading.h5 {
		font-size: 0.875rem;
	}
	.a2ui-heading.h6 {
		font-size: 0.8125rem;
		color: var(--a2ui-color-text-muted);
	}
	.a2ui-text.title {
		display: block;
		margin: 0 0 0.25em;
		font-size: 1.125rem;
		font-weight: 650;
		line-height: 1.35;
		letter-spacing: -0.015em;
		color: var(--a2ui-color-text);
	}
	.a2ui-text.subtitle {
		display: block;
		font-size: 0.84375rem;
		font-weight: 500;
		line-height: 1.5;
		color: var(--a2ui-color-text-muted);
	}
	.a2ui-text.caption {
		font-size: 0.78125rem;
		line-height: 1.45;
		color: var(--a2ui-color-text-muted);
	}
	.a2ui-markdown :global(h1),
	.a2ui-markdown :global(h2),
	.a2ui-markdown :global(h3) {
		margin: 0 0 0.25em;
		line-height: 1.25;
	}
	.a2ui-markdown :global(h1) {
		font-size: 1.5rem;
	}
	.a2ui-markdown :global(h2) {
		font-size: 1.25rem;
	}
	.a2ui-markdown :global(h3) {
		font-size: 1.0625rem;
	}
	.a2ui-markdown :global(p) {
		margin: 0 0 0.5em;
	}
	.a2ui-markdown :global(p:last-child) {
		margin-bottom: 0;
	}
	.a2ui-markdown :global(ul) {
		margin: 0 0 0.5em;
		padding-left: 1.25em;
	}
	.a2ui-markdown :global(code) {
		font-family: var(--a2ui-font-family-monospace);
		font-size: 0.9em;
		background: var(--a2ui-color-surface-raised);
		border-radius: var(--a2ui-radius-small);
		padding: 0.1em 0.3em;
	}
	.a2ui-markdown :global(a) {
		color: var(--a2ui-color-primary);
	}
</style>
