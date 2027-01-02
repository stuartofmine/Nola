<script lang="ts">
	import Node from '../../render/Node.svelte';
	import { useProjection } from '../../render/context';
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

	let { slots, justify = 'start', align = 'center', gap, weight, ariaLabel }: Props = $props();
	const context = useProjection();
	const children = $derived(slots.children?.kind === 'nodes' ? slots.children.nodes : []);

	/** Core says which part of the row a child gets, and from which width on it takes a line of its own. */
	function room(id: string): { flex?: string; hug?: boolean } {
		const { share, minWidth, hug } = context.snapshot().nodes[id]?.props ?? {};
		return typeof share === 'number' ? { flex: `${share} 1 min(100%, ${Number(minWidth) || 0}px)`, hug: hug === true } : {};
	}
</script>

<div
	class="a2ui-row"
	style:justify-content={JUSTIFY[justify] ?? 'flex-start'}
	style:align-items={ALIGN[align] ?? 'center'}
	style:gap={gapOf(gap)}
	style:flex-grow={weight}
	aria-label={ariaLabel}
>
	{#each children as child (child.key)}
		{@const { flex, hug } = room(child.id)}
		<div class="cell" class:hug style:flex><Node id={child.id} /></div>
	{/each}
</div>

<style>
	.a2ui-row {
		display: flex;
		flex-direction: row;
		flex-wrap: wrap;
		min-width: 0;
		margin: 0;
		padding: 0;
	}
	/* A grid, so that cards which stand side by side are equally high. */
	.cell { display: grid; grid-template-columns: minmax(0, 1fr); flex: none; min-width: 0; max-width: 100%; }
	.cell.hug { max-width: max-content; }
</style>
