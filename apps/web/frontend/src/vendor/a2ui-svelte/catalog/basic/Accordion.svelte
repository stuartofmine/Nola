<script lang="ts">
	import { untrack } from 'svelte';
	import Slot from '../../render/Slot.svelte';
	import type { SlotContent } from '../types.js';

	interface Props {
		slots: Record<string, SlotContent>;
		title?: string;
		subtitle?: string;
		defaultExpanded?: boolean;
		expanded?: boolean;
		disabled?: boolean;
		weight?: number;
		ariaLabel?: string;
	}

	let {
		slots,
		title = '',
		subtitle = '',
		defaultExpanded,
		expanded: initialExpanded,
		disabled = false,
		weight,
		ariaLabel
	}: Props = $props();

	// Preserved local UI state across streaming snapshot updates.
	let isOpen = $state(untrack(() => Boolean(defaultExpanded ?? initialExpanded ?? false)));
	const domId = $props.id();
	const panelId = `${domId}-panel`;
	const headerId = `${domId}-header`;
	const childSlot = $derived(slots.child ?? slots.children);
</script>

<div class="a2ui-accordion" class:open={isOpen} style:flex-grow={weight}>
	<button
		type="button"
		id={headerId}
		class="accordion-trigger"
		aria-expanded={isOpen}
		aria-controls={panelId}
		aria-label={ariaLabel}
		{disabled}
		onclick={() => (isOpen = !isOpen)}
	>
		<span class="accordion-titles">
			<span class="accordion-title">{title}</span>
			{#if subtitle}
				<span class="accordion-subtitle">{subtitle}</span>
			{/if}
		</span>
		<svg
			class="accordion-chevron"
			class:rotated={isOpen}
			viewBox="0 0 16 16"
			width="16"
			height="16"
			fill="none"
			aria-hidden="true"
		>
			<path
				d="M4.25 6.25L8 10L11.75 6.25"
				stroke="currentColor"
				stroke-width="1.6"
				stroke-linecap="round"
				stroke-linejoin="round"
			/>
		</svg>
	</button>
	{#if isOpen}
		<div
			id={panelId}
			class="accordion-panel"
			role="region"
			aria-labelledby={headerId}
		>
			<Slot content={childSlot} />
		</div>
	{/if}
</div>

<style>
	.a2ui-accordion {
		display: flex;
		flex-direction: column;
		min-width: 0;
		margin: var(--a2ui-space-leaf);
		border: 1px solid var(--a2ui-hairline);
		border-radius: var(--a2ui-radius);
		background: var(--a2ui-card-bg);
		box-shadow: var(--a2ui-card-shadow);
		overflow: hidden;
	}
	.accordion-trigger {
		appearance: none;
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 0.75rem;
		width: 100%;
		padding: 0.78rem 0.95rem;
		border: none;
		border-radius: 0;
		background: transparent;
		color: var(--a2ui-color-text);
		font: inherit;
		text-align: left;
		cursor: pointer;
		transition: background-color 120ms ease;
	}
	.accordion-trigger:hover:not(:disabled) {
		background: var(--a2ui-subtle-bg);
	}
	.accordion-trigger:hover:not(:disabled) .accordion-chevron {
		color: var(--a2ui-color-text);
	}
	.accordion-trigger:focus-visible {
		outline: 2px solid var(--a2ui-accent);
		outline-offset: -2px;
	}
	.accordion-trigger:disabled {
		opacity: 0.6;
		cursor: default;
	}
	.accordion-titles {
		display: flex;
		flex-direction: column;
		gap: 0.14rem;
		min-width: 0;
	}
	.accordion-title {
		font-size: 0.875rem;
		font-weight: 600;
		letter-spacing: -0.01em;
		line-height: 1.35;
		color: var(--a2ui-color-text);
		overflow-wrap: anywhere;
	}
	.accordion-subtitle {
		font-size: 0.76rem;
		line-height: 1.35;
		color: var(--a2ui-color-text-muted);
		overflow-wrap: anywhere;
	}
	.accordion-chevron {
		flex-shrink: 0;
		color: var(--a2ui-color-text-muted);
		transition: transform 180ms cubic-bezier(0.22, 1, 0.36, 1), color 120ms ease;
	}
	.accordion-chevron.rotated {
		transform: rotate(180deg);
	}
	.accordion-panel {
		display: flex;
		flex-direction: column;
		padding: 0.45rem 0.55rem 0.55rem;
		border-top: 1px solid var(--a2ui-hairline);
	}

	@media (prefers-reduced-motion: reduce) {
		.accordion-chevron {
			transition: none;
		}
	}
</style>
