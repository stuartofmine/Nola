<script lang="ts">
	import { isPlainText, renderMarkdown } from './markdown.js';

	type TextVariant = 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'h6' | 'caption' | 'body';

	interface Props {
		text?: unknown;
		variant?: TextVariant;
		weight?: number;
		ariaLabel?: string;
	}

	let { text = '', variant = 'body', weight, ariaLabel }: Props = $props();

	const HEADING_VARIANTS = new Set<TextVariant>(['h1', 'h2', 'h3', 'h4', 'h5', 'h6']);

	const value = $derived(text === null || text === undefined ? '' : String(text));
	// Escaping happens inside renderMarkdown; plain strings skip it entirely.
	const plain = $derived(isPlainText(value));
	const headingTag = $derived(HEADING_VARIANTS.has(variant) ? variant : null);
</script>

{#if headingTag}
	<svelte:element
		this={headingTag}
		class="a2ui-text a2ui-heading"
		class:a2ui-markdown={!plain}
		class:h1={variant === 'h1'}
		class:h2={variant === 'h2'}
		class:h3={variant === 'h3'}
		class:h4={variant === 'h4'}
		class:h5={variant === 'h5'}
		class:h6={variant === 'h6'}
		style:flex-grow={weight}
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
		class:caption={variant === 'caption'}
		style:flex-grow={weight}
		aria-label={ariaLabel}>{value}</span
	>
{:else}
	<div
		class="a2ui-text a2ui-markdown"
		class:caption={variant === 'caption'}
		style:flex-grow={weight}
		aria-label={ariaLabel}
	>
		{@html renderMarkdown(value)}
	</div>
{/if}

<style>
	.a2ui-text {
		margin: var(--a2ui-space-leaf);
		color: var(--a2ui-color-text);
		line-height: 1.5;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.a2ui-heading {
		margin: 0 0 0.25em;
		line-height: 1.25;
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
		font-size: 1.0625rem;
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
	.caption {
		font-size: 0.8125rem;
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
