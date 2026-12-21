<script lang="ts">
	type ProgressTone = 'accent' | 'neutral' | 'success' | 'warning' | 'danger';

	interface Props {
		value?: number;
		max?: number;
		label?: string;
		showPercent?: boolean;
		tone?: ProgressTone;
		weight?: number;
		ariaLabel?: string;
	}

	let {
		value = 0,
		max = 100,
		label = '',
		showPercent = true,
		tone = 'accent',
		weight,
		ariaLabel
	}: Props = $props();

	const safeMax = $derived(Number.isFinite(Number(max)) && Number(max) > 0 ? Number(max) : 100);
	const rawValue = $derived(Number.isFinite(Number(value)) ? Number(value) : 0);
	const clampedValue = $derived(Math.min(Math.max(rawValue, 0), safeMax));
	const percent = $derived(Math.round((clampedValue / safeMax) * 100));
	const widthPercent = $derived((clampedValue / safeMax) * 100);
	const normalizedTone = $derived<ProgressTone>(
		tone === 'neutral' || tone === 'success' || tone === 'warning' || tone === 'danger'
			? tone
			: 'accent'
	);
</script>

<div class="a2ui-progress" style:flex-grow={weight}>
	{#if label || showPercent}
		<div class="progress-header">
			{#if label}
				<span class="progress-label">{label}</span>
			{/if}
			{#if showPercent}
				<span class="progress-percent">{percent}%</span>
			{/if}
		</div>
	{/if}
	<div
		class="progress-track"
		role="progressbar"
		aria-label={ariaLabel ?? (label || undefined)}
		aria-valuemin={0}
		aria-valuemax={safeMax}
		aria-valuenow={clampedValue}
	>
		<div
			class="progress-fill"
			data-tone={normalizedTone}
			style:width={`${widthPercent}%`}
		></div>
	</div>
</div>

<style>
	.a2ui-progress {
		display: flex;
		flex-direction: column;
		gap: 0.4rem;
		min-width: 0;
		margin: var(--a2ui-space-leaf);
	}
	.progress-header {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: 0.5rem;
		font-size: 0.8125rem;
	}
	.progress-label {
		color: var(--a2ui-color-text);
		font-weight: 500;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.progress-percent {
		color: var(--a2ui-color-text-muted);
		font-size: 0.78rem;
		font-weight: 600;
		font-variant-numeric: tabular-nums;
		flex-shrink: 0;
	}
	.progress-track {
		position: relative;
		width: 100%;
		height: 7px;
		border-radius: 999px;
		background: var(--a2ui-subtle-bg);
		border: 1px solid var(--a2ui-hairline);
		overflow: hidden;
	}
	.progress-fill {
		height: 100%;
		border-radius: 999px;
		background: var(--a2ui-accent);
		box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.24);
		transition: width 220ms cubic-bezier(0.22, 1, 0.36, 1);
	}
	.progress-fill[data-tone='neutral'] {
		background: var(--a2ui-chart-6);
	}
	.progress-fill[data-tone='success'] {
		background: var(--a2ui-success-bar);
	}
	.progress-fill[data-tone='warning'] {
		background: var(--a2ui-warning-bar);
	}
	.progress-fill[data-tone='danger'] {
		background: var(--a2ui-danger-bar);
	}

	@media (prefers-reduced-motion: reduce) {
		.progress-fill {
			transition: none;
		}
	}
	@media (prefers-color-scheme: dark) {
		:global(:root:not([data-appearance='light'])) .progress-fill {
			box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.16);
		}
	}
	:global(:root[data-appearance='dark']) .progress-fill {
		box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.16);
	}
</style>
