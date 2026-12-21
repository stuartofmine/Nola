<script lang="ts">
	import type { Binding } from '../types.js';
	import type { ValidationResult } from '../types.js';
	import ValidationMessages from './ValidationMessages.svelte';

	interface Props {
		bindings: Record<string, Binding>;
        value?: unknown;
		validation: ValidationResult;
		min?: number;
		max?: number;
		steps?: number;
		label?: string;
		disabled?: boolean;
		weight?: number;
		ariaLabel?: string;
	}

	let {
		bindings,
        value: projectedValue,
		validation,
		min = 0,
		max = 100,
		steps,
		label = '',
		disabled = false,
		weight,
		ariaLabel
	}: Props = $props();

	const binding = $derived(bindings.value);
	const current = $derived(Number((binding ? binding.value : projectedValue) ?? min));

	// `steps` is a count of intervals, not a step size.
	const step = $derived(steps && steps > 0 ? (max - min) / steps : undefined);
</script>

<label class="a2ui-slider" style:flex-grow={weight}>
	{#if label}
		<span class="label"
			>{label}<span class="value">{Number.isNaN(current) ? '' : current}</span></span
		>
	{/if}
	<input
		type="range"
		{min}
		{max}
		{step}
		{disabled}
		value={Number.isNaN(current) ? min : current}
		aria-label={ariaLabel ?? label}
		oninput={(e) => binding?.set(Number(e.currentTarget.value))}
	/>
	<ValidationMessages {validation} />
</label>

<style>
	.a2ui-slider {
		display: flex;
		flex-direction: column;
		gap: 0.35rem;
		margin: var(--a2ui-space-leaf);
		min-width: 0;
	}
	.label {
		display: flex;
		justify-content: space-between;
		align-items: baseline;
		font-size: 0.8125rem;
		font-weight: 500;
		color: var(--a2ui-color-text);
	}
	.value {
		font-size: 0.78rem;
		font-weight: 600;
		color: var(--a2ui-color-text-muted);
		font-variant-numeric: tabular-nums;
	}
	input[type='range'] {
		accent-color: var(--a2ui-accent);
		width: 100%;
		border: none;
		background: transparent;
		padding: 0;
		border-radius: 0;
		box-shadow: none;
		min-height: auto;
		cursor: pointer;
	}
	input[type='range']:hover,
	input[type='range']:focus {
		border: none;
		box-shadow: none;
	}
</style>
