<script lang="ts">
	import Slot from '../../render/Slot.svelte';
	import type { SlotContent } from '../types.js';
	import { ALIGN, gapOf, JUSTIFY } from './layout.js';

	interface Props {
		slots: Record<string, SlotContent>;
		justify?: keyof typeof JUSTIFY;
		align?: keyof typeof ALIGN;
		gap?: number | string;
		weight?: number;
		ariaLabel?: string;
	}

	let { slots, justify = 'start', align, gap, weight, ariaLabel }: Props = $props();
</script>

<div
	class="a2ui-row"
	style:justify-content={JUSTIFY[justify] ?? 'flex-start'}
	style:align-items={align ? ALIGN[align] : undefined}
	style:gap={gapOf(gap)}
	style:flex-grow={weight}
	aria-label={ariaLabel}
>
	<Slot content={slots.children} />
</div>

<style>
	.a2ui-row {
		display: flex;
		flex-direction: row;
		flex-wrap: wrap;
		align-items: center;
		min-width: 0;
		margin: 0;
		padding: 0;
	}
	.a2ui-row > :global(.a2ui-metric) {
		flex: 1 1 0;
		min-width: 140px;
		align-self: stretch;
	}
</style>
