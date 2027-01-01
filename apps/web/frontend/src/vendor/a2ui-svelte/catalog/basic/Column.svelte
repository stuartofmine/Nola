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

	let { slots, justify = 'start', align = 'stretch', gap, weight, ariaLabel }: Props = $props();
</script>

<div
	class="a2ui-column"
	style:justify-content={JUSTIFY[justify] ?? 'flex-start'}
	style:align-items={ALIGN[align] ?? 'stretch'}
	style:gap={gapOf(gap)}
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
		margin: 0;
		padding: 0;
	}
</style>
