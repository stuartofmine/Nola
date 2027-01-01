<script lang="ts">
	import { locale, t } from '../../../../lib/i18n';
	import type { Binding } from '../types.js';
	import type { ValidationResult } from '../types.js';
	import ValidationMessages from './ValidationMessages.svelte';

	interface Option {
		label?: string;
		value?: unknown;
	}

	type OptionItem = Option | string | number;

	interface Props {
		bindings: Record<string, Binding>;
		value?: unknown;
		validation: ValidationResult;
		options?: OptionItem[];
		label?: string;
		variant?: 'multipleSelection' | 'mutuallyExclusive';
		displayStyle?: 'checkbox' | 'chips';
		filterable?: boolean;
		disabled?: boolean;
		weight?: number;
		ariaLabel?: string;
		a2ui?: { id: string };
	}

	let {
		bindings,
		value: projectedValue,
		validation,
		options = [],
		label = '',
		variant = 'mutuallyExclusive',
		filterable = false,
		disabled = false,
		weight,
		ariaLabel
	}: Props = $props();

	const binding = $derived(bindings.value);
	const rawValue = $derived(binding ? binding.value : projectedValue);

	// Support both scalar string ("12天") and array (["12天"]) values.
	const selected = $derived.by(() => {
		const raw = rawValue;
		if (Array.isArray(raw)) return raw;
		return raw === null || raw === undefined || raw === '' ? [] : [raw];
	});

	function optionValue(opt: OptionItem): unknown {
		return typeof opt === 'object' && opt !== null ? opt.value : opt;
	}

	function optionLabel(opt: OptionItem): string {
		if (typeof opt === 'object' && opt !== null) {
			return opt.label ?? String(opt.value ?? '');
		}
		return String(opt);
	}

	function valuesMatch(a: unknown, b: unknown): boolean {
		if (a === b) return true;
		if (a === null || a === undefined || b === null || b === undefined) return false;
		return String(a) === String(b);
	}

	function isSelected(value: unknown): boolean {
		return selected.some((item) => valuesMatch(item, value));
	}

	let filter = $state('');
	const visible = $derived(
		filterable && filter.trim() !== ''
			? options.filter((o) =>
					optionLabel(o).toLowerCase().includes(filter.toLowerCase())
				)
			: options
	);

	function toggle(value: unknown) {
		if (variant === 'mutuallyExclusive') {
			if (typeof rawValue === 'string') {
				binding?.set(value === null || value === undefined ? '' : String(value));
			} else {
				binding?.set([value]);
			}
			return;
		}
		const next = isSelected(value)
			? selected.filter((v) => !valuesMatch(v, value))
			: [...selected, value];
		binding?.set(next);
	}
</script>

<fieldset class="a2ui-choice" style:flex-grow={weight} {disabled} aria-label={ariaLabel ?? label}>
	{#if label}<legend>{label}</legend>{/if}

	{#if filterable}
		<input
			class="filter"
			type="search"
			placeholder={`${t($locale, 'automation.format.search')}…`}
			aria-label={ariaLabel || label || t($locale, 'automation.format.search')}
			bind:value={filter}
		/>
	{/if}

	<div class="options">
		{#each visible as option, i (optionValue(option) ?? i)}
			{@const optVal = optionValue(option)}
			{@const active = isSelected(optVal)}
			<button
				type="button"
				class="chip"
				class:selected={active}
				aria-pressed={active}
				onclick={() => toggle(optVal)}
			>
				{optionLabel(option)}
			</button>
		{/each}
	</div>

	<ValidationMessages {validation} />
</fieldset>

<style>
	.a2ui-choice {
		border: none;
		padding: 0;
		margin: var(--a2ui-space-leaf);
		min-width: 0;
	}
	legend {
		padding: 0;
		font-size: 0.78125rem;
		line-height: 1.45;
		color: var(--a2ui-color-text-muted);
	}
	.filter {
		font: inherit;
		color: inherit;
		background: var(--a2ui-color-surface);
		border: 1px solid var(--a2ui-color-border);
		border-radius: var(--a2ui-radius-small);
		padding: 0.25rem 0.5rem;
		margin: 0.25rem 0;
		width: 100%;
		box-sizing: border-box;
	}
	.options {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		margin-top: 0.375rem;
	}
	.chip {
		display: inline-flex;
		align-items: center;
		gap: 0.35rem;
		font: inherit;
		font-size: 0.84375rem;
		line-height: 1.4;
		color: var(--a2ui-color-text);
		background: var(--a2ui-card-bg, var(--a2ui-color-surface));
		border: 1px solid var(--a2ui-hairline-strong, var(--a2ui-color-border));
		border-radius: 999px;
		padding: 6px 12px;
		cursor: pointer;
		transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;
	}
	.chip:hover:not(:disabled) {
		border-color: var(--a2ui-accent, var(--a2ui-color-primary));
		background: var(--a2ui-subtle-bg, var(--a2ui-color-surface-raised));
	}
	.chip.selected,
	.chip.selected:hover:not(:disabled) {
		background: var(--a2ui-accent-soft, rgba(79, 107, 237, 0.14));
		border-color: var(--a2ui-accent, var(--a2ui-color-primary));
		color: var(--a2ui-info-ink, var(--a2ui-color-primary));
		font-weight: 600;
	}
	.chip:disabled {
		opacity: 0.55;
		cursor: not-allowed;
	}
</style>
