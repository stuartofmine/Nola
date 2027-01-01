<script lang="ts">
	import { slideTabs } from '../../../../lib/slideTabs';
	import Slot from '../../render/Slot.svelte';
	import type { SlotContent } from '../types.js';

	interface Props {
		slots: Record<string, SlotContent>;
		weight?: number;
		ariaLabel?: string;
	}

	let { slots, weight, ariaLabel }: Props = $props();

	// Selection is local component state — the spec keeps it off the data model.
	let selected = $state(0);
    const domId = $props.id();

	const tabsSlot = $derived(slots.tabs);
	const titles = $derived(tabsSlot?.kind === 'tabs' ? tabsSlot.tabs.map((t) => t.title) : []);

	// A shrinking tab list must not strand the selection out of range.
	const active = $derived(Math.min(selected, Math.max(titles.length - 1, 0)));
</script>

<div class="a2ui-tabs" style:flex-grow={weight} aria-label={ariaLabel}>
	<div class="tabs" class:fill-phone={titles.length <= 5} use:slideTabs={String(active)} role="tablist" aria-label={ariaLabel}>
		{#each titles as title, i (i)}
			<button
				type="button"
				role="tab"
                id={`${domId}-tab-${i}`}
                aria-controls={`${domId}-panel`}
                tabindex={i === active ? 0 : -1}
				aria-selected={i === active}
				onclick={() => (selected = i)}
			>
				{title}
			</button>
		{/each}
	</div>

	<div class="panel" role="tabpanel" id={`${domId}-panel`} aria-labelledby={titles.length ? `${domId}-tab-${active}` : undefined} tabindex="0">
		<Slot content={tabsSlot} tab={active} />
	</div>
</div>

<style>
	.a2ui-tabs {
		display: flex;
		flex-direction: column;
		min-width: 0;
		margin: var(--a2ui-space-leaf);
	}
	.tabs {
		align-self: flex-start;
		max-width: 100%;
		overflow-x: auto;
		scrollbar-width: none;
	}
	.panel {
		display: flex;
		flex-direction: column;
		gap: 12px;
		padding-top: 12px;
	}
</style>
