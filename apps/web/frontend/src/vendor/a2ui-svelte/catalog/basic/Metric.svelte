<script lang="ts">
	type Trend = 'up' | 'down' | 'neutral';

	interface Props {
		label?: string;
		title?: string;
		value?: unknown;
		unit?: string;
		delta?: string | number;
		trend?: Trend;
		caption?: string;
		weight?: number;
		ariaLabel?: string;
	}

	let {
		label,
		title,
		value = '',
		unit = '',
		delta,
		trend = 'neutral',
		caption = '',
		weight,
		ariaLabel
	}: Props = $props();

	const heading = $derived(label ?? title ?? '');
	const formattedValue = $derived(value === null || value === undefined ? '—' : String(value));
	const formattedDelta = $derived(
		delta === null || delta === undefined || delta === '' ? '' : String(delta)
	);
	const normalizedTrend = $derived<Trend>(
		trend === 'up' || trend === 'down' ? trend : 'neutral'
	);
	const trendSymbol = $derived(
		normalizedTrend === 'up' ? '↑' : normalizedTrend === 'down' ? '↓' : '→'
	);
</script>

<div class="a2ui-metric" style:flex-grow={weight} aria-label={ariaLabel ?? heading}>
	{#if heading}
		<div class="metric-label">{heading}</div>
	{/if}
	<div class="metric-value-row">
		<span class="metric-value">{formattedValue}</span>
		{#if unit}
			<span class="metric-unit">{unit}</span>
		{/if}
	</div>
	{#if formattedDelta || caption}
		<div class="metric-note-row">
			{#if formattedDelta}
				<span class="metric-delta" data-trend={normalizedTrend}>
					<span class="trend-arrow" aria-hidden="true">{trendSymbol}</span>
					<span>{formattedDelta}</span>
				</span>
			{/if}
			{#if caption}<span class="metric-caption">{caption}</span>{/if}
		</div>
	{/if}
</div>

<style>
	.a2ui-metric {
		display: flex;
		flex-direction: column;
		gap: 0.35rem;
		min-width: 0;
		margin: var(--a2ui-space-leaf);
		padding: 14px 16px;
		border: 1px solid var(--a2ui-hairline);
		border-radius: var(--a2ui-radius);
		background: var(--a2ui-card-bg);
		box-shadow: var(--a2ui-card-shadow);
	}
	.metric-label {
		font-size: 0.78rem;
		font-weight: 500;
		letter-spacing: 0.005em;
		color: var(--a2ui-color-text-muted);
		line-height: 1.3;
		overflow-wrap: anywhere;
	}
	/* The change stands beside what it is compared with, on every width. */
	.metric-value-row,
	.metric-note-row {
		display: flex;
		align-items: baseline;
		flex-wrap: wrap;
		gap: 0.25rem 0.5rem;
		font-variant-numeric: tabular-nums;
	}
	.metric-value {
		font-size: 1.55rem;
		font-weight: 650;
		line-height: 1.15;
		letter-spacing: -0.025em;
		color: var(--a2ui-color-text);
		font-variant-numeric: tabular-nums;
	}
	.metric-unit {
		font-size: 0.875rem;
		font-weight: 500;
		color: var(--a2ui-color-text-muted);
	}
	.metric-delta {
		display: inline-flex;
		align-items: center;
		gap: 0.2rem;
		padding: 0.14rem 0.5rem;
		border-radius: 999px;
		border: 1px solid var(--a2ui-hairline);
		font-size: 0.72rem;
		font-weight: 550;
		line-height: 1.3;
		font-variant-numeric: tabular-nums;
		background: var(--a2ui-subtle-bg);
		color: var(--a2ui-color-text-muted);
	}
	.metric-delta[data-trend='up'] {
		background: var(--a2ui-success-fill);
		border-color: var(--a2ui-success-border);
		color: var(--a2ui-success-ink);
	}
	.metric-delta[data-trend='down'] {
		background: var(--a2ui-danger-fill);
		border-color: var(--a2ui-danger-border);
		color: var(--a2ui-danger-ink);
	}
	.trend-arrow {
		font-size: 0.7rem;
		line-height: 1;
	}
	.metric-caption {
		font-size: 0.75rem;
		color: var(--a2ui-color-text-muted);
		line-height: 1.4;
		overflow-wrap: anywhere;
	}
</style>
