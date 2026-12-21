<script lang="ts">
	import Slot from '../../render/Slot.svelte';
	import type { SlotContent } from '../types.js';
	import { ALIGN, JUSTIFY } from './layout.js';

	const GAP_TOKENS: Record<string, string> = {
		xs: '6px',
		sm: '8px',
		md: '14px',
		lg: '20px'
	};

	interface Props {
		slots: Record<string, SlotContent>;
		justify?: keyof typeof JUSTIFY;
		align?: keyof typeof ALIGN;
		gap?: 'xs' | 'sm' | 'md' | 'lg' | number | string;
		weight?: number;
		ariaLabel?: string;
	}

	let { slots, justify = 'start', align = 'stretch', gap, weight, ariaLabel }: Props = $props();

	const resolvedGap = $derived.by(() => {
		if (typeof gap === 'number' && Number.isFinite(gap) && gap >= 0) return `${gap}px`;
		if (typeof gap === 'string') {
			const key = gap.trim().toLowerCase();
			if (key in GAP_TOKENS) return GAP_TOKENS[key];
			if (/^\d+(\.\d+)?(px|rem|em)$/.test(key)) return key;
		}
		return '12px';
	});
</script>

<div
	class="a2ui-column"
	style:justify-content={JUSTIFY[justify] ?? 'flex-start'}
	style:align-items={ALIGN[align] ?? 'stretch'}
	style:gap={resolvedGap}
	style:flex-grow={weight}
	aria-label={ariaLabel}
>
	<Slot content={slots.children} />
</div>

<style>
	.a2ui-column {
		display: flex;
		flex-direction: column;
		min-width: 0;
		/* Invisible containers contribute no spacing — leaves own their margins. */
		margin: 0;
		padding: 0;
	}
</style>
