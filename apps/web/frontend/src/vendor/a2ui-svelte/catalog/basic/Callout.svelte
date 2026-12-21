<script lang="ts">
	import Slot from '../../render/Slot.svelte';
	import type { SlotContent } from '../types.js';
	import { isPlainText, renderMarkdown } from './markdown.js';

	type CalloutTone = 'info' | 'success' | 'warning' | 'danger';

	interface Props {
		title?: string;
		text?: unknown;
		tone?: CalloutTone;
		slots?: Record<string, SlotContent>;
		weight?: number;
		ariaLabel?: string;
	}

	let {
		title = '',
		text = '',
		tone = 'info',
		slots = {},
		weight,
		ariaLabel
	}: Props = $props();

	const normalizedTone = $derived<CalloutTone>(
		tone === 'success' || tone === 'warning' || tone === 'danger' ? tone : 'info'
	);
	const body = $derived(text === null || text === undefined ? '' : String(text));
	const plain = $derived(isPlainText(body));
	const childSlot = $derived(slots.child ?? slots.children);
</script>

<aside
	class="a2ui-callout"
	data-tone={normalizedTone}
	style:flex-grow={weight}
	aria-label={ariaLabel ?? (title || undefined)}
>
	<div class="callout-icon" aria-hidden="true">
		{#if normalizedTone === 'success'}
			<svg viewBox="0 0 16 16" width="16" height="16" fill="none">
				<circle cx="8" cy="8" r="6.5" stroke="currentColor" stroke-width="1.4" />
				<path d="M5.25 8.2L7.1 10.05L10.85 6.1" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" />
			</svg>
		{:else if normalizedTone === 'warning'}
			<svg viewBox="0 0 16 16" width="16" height="16" fill="none">
				<path d="M8 2.25L14.25 13.25H1.75L8 2.25Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" />
				<path d="M8 6.2V9.3" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
				<circle cx="8" cy="11.35" r="0.85" fill="currentColor" />
			</svg>
		{:else if normalizedTone === 'danger'}
			<svg viewBox="0 0 16 16" width="16" height="16" fill="none">
				<circle cx="8" cy="8" r="6.5" stroke="currentColor" stroke-width="1.4" />
				<path d="M5.75 5.75L10.25 10.25M10.25 5.75L5.75 10.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
			</svg>
		{:else}
			<svg viewBox="0 0 16 16" width="16" height="16" fill="none">
				<circle cx="8" cy="8" r="6.5" stroke="currentColor" stroke-width="1.4" />
				<path d="M8 7.1V11.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
				<circle cx="8" cy="4.9" r="0.85" fill="currentColor" />
			</svg>
		{/if}
	</div>
	<div class="callout-content">
		{#if title}
			<div class="callout-title">{title}</div>
		{/if}
		{#if body}
			{#if plain}
				<div class="callout-text">{body}</div>
			{:else}
				<div class="callout-text a2ui-markdown">{@html renderMarkdown(body)}</div>
			{/if}
		{/if}
		{#if childSlot}
			<div class="callout-slot">
				<Slot content={childSlot} />
			</div>
		{/if}
	</div>
</aside>

<style>
	.a2ui-callout {
		position: relative;
		display: flex;
		align-items: flex-start;
		gap: 0.65rem;
		min-width: 0;
		margin: var(--a2ui-space-leaf);
		padding: 12px 14px;
		font-size: 0.84375rem;
		line-height: 1.55;
		border-radius: var(--a2ui-radius);
		border: 1px solid var(--callout-border);
		background: var(--callout-bg);
		color: var(--a2ui-color-text);
		--callout-bg: var(--a2ui-info-fill);
		--callout-border: var(--a2ui-info-border);
		--callout-bar: var(--a2ui-info-bar);
		--callout-ink: var(--a2ui-info-ink);
	}
	.a2ui-callout::before {
		content: '';
		position: absolute;
		left: 5px;
		top: 9px;
		bottom: 9px;
		width: 3px;
		border-radius: 999px;
		background: var(--callout-bar);
	}
	.a2ui-callout[data-tone='success'] {
		--callout-bg: var(--a2ui-success-fill);
		--callout-border: var(--a2ui-success-border);
		--callout-bar: var(--a2ui-success-bar);
		--callout-ink: var(--a2ui-success-ink);
	}
	.a2ui-callout[data-tone='warning'] {
		--callout-bg: var(--a2ui-warning-fill);
		--callout-border: var(--a2ui-warning-border);
		--callout-bar: var(--a2ui-warning-bar);
		--callout-ink: var(--a2ui-warning-ink);
	}
	.a2ui-callout[data-tone='danger'] {
		--callout-bg: var(--a2ui-danger-fill);
		--callout-border: var(--a2ui-danger-border);
		--callout-bar: var(--a2ui-danger-bar);
		--callout-ink: var(--a2ui-danger-ink);
	}
	.callout-icon {
		display: inline-flex;
		flex-shrink: 0;
		margin-top: 0.12rem;
		color: var(--callout-ink);
	}
	.callout-content {
		display: flex;
		flex-direction: column;
		gap: 0.22rem;
		min-width: 0;
		flex: 1;
	}
	.callout-title {
		font-size: 0.86rem;
		font-weight: 600;
		line-height: 1.35;
		color: var(--callout-ink);
		overflow-wrap: anywhere;
	}
	.callout-text {
		font-size: 0.84375rem;
		line-height: 1.55;
		color: var(--a2ui-color-text);
		overflow-wrap: anywhere;
	}
	.callout-text.a2ui-markdown :global(p) {
		margin: 0 0 0.4em;
	}
	.callout-text.a2ui-markdown :global(p:last-child) {
		margin-bottom: 0;
	}
	.callout-slot {
		margin-top: 0.25rem;
	}
</style>
