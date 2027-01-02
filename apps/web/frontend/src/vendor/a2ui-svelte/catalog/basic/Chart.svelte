<script lang="ts">
	import { locale, t } from '../../../../lib/i18n';

	/** What Core settled: names, series, colors and ticks. This file only draws them. */
	interface Plot {
		names: string[];
		series: Array<{ name: string; color: number | string; values: Array<number | null> }>;
		colors?: Array<number | string>;
		ticks?: number[];
		prefix?: string;
		suffix?: string;
	}

	interface Props {
		chartType?: 'bar' | 'line' | 'pie' | 'donut';
		plot?: Plot;
		title?: string;
		caption?: string;
		showLegend?: boolean;
		height?: number;
		weight?: number;
		ariaLabel?: string;
	}

	let { chartType: kind = 'bar', plot, title = '', caption = '', showLegend, height = 220, weight, ariaLabel }: Props = $props();

	const domId = $props.id();
	const paint = (color: number | string) => (typeof color === 'number' ? `var(--a2ui-chart-${color})` : color);
	const categories = $derived(plot?.names ?? []);
	const lines = $derived((plot?.series ?? []).map((one) => ({ ...one, color: paint(one.color) })));
	const shouldShowLegend = $derived(showLegend ?? (kind === 'pie' || kind === 'donut' || lines.length > 1));

	function formatValue(val: number): string {
		const size = Math.abs(val);
		return `${val < 0 ? '-' : ''}${plot?.prefix ?? ''}${size.toLocaleString($locale, { maximumFractionDigits: size >= 100 ? 1 : 2 })}${plot?.suffix ?? ''}`;
	}

	// Cartesian geometry (bar & line)
	// Drawn in real pixels, so its words keep their size on a narrow screen.
	let roomW = $state(0);
	const VB_W = $derived(Math.max(220, roomW || 640));
	const VB_H = $derived(Math.max(180, Math.min(360, Number(height) || 230)));
	const PAD_T = 22;
	const PAD_B = 30;
	const plotH = $derived(VB_H - PAD_T - PAD_B);

	const ticks = $derived(plot?.ticks ?? [0, 1]);
	const yPos = (val: number) => PAD_T + plotH * (1 - (val - ticks[0]) / (ticks[ticks.length - 1] - ticks[0] || 1));

	const wordW = (text: string) => [...text].reduce((w, c) => w + (c > '\u2e7f' ? 11 : 6.4), 0);
	const PAD_R = 8;
	const PAD_L = $derived(Math.min(VB_W / 3, Math.max(...ticks.map((tick) => wordW(formatValue(tick)))) + 12));
	const plotW = $derived(VB_W - PAD_L - PAD_R);
	const shortName = (name: string) => (name.length > 10 ? `${name.slice(0, 9)}…` : name);
	const centre = (i: number) => kind === 'line' ? (categories.length > 1 ? PAD_L + 6 + ((plotW - 12) * i) / (categories.length - 1) : PAD_L + plotW / 2) : PAD_L + (plotW / Math.max(categories.length, 1)) * (i + 0.5);
	// When the names do not fit side by side, only every second or third is written, and none leaves the picture.
	const names = $derived.by(() => {
		const shown = categories.map(shortName);
		const step = Math.max(1, Math.ceil((Math.max(0, ...shown.map(wordW)) + 8) * shown.length / plotW));
		let free = 0;
		return shown.map((text, i) => ({ text, half: wordW(text) / 2, x: Math.min(Math.max(centre(i), wordW(text) / 2), VB_W - wordW(text) / 2) })).filter(({ x, half }, i) => {
			if (i % step || x - half < free) return false;
			free = x + half + 6;
			return true;
		});
	});

	// Pie & Donut geometry
	const piePoints = $derived(categories.map((label, i) => ({ label, value: Math.max(0, lines[0]?.values[i] ?? 0), color: paint(plot?.colors?.[i] ?? 1) })));
	const pieTotal = $derived(piePoints.reduce((acc, p) => acc + p.value, 0));
	const pieSlices = $derived.by(() => {
		if (!pieTotal) return [];
		const cx = 100;
		const cy = 100;
		const r = 82;
		const innerR = kind === 'donut' ? 48 : 0;
		let angle = -Math.PI / 2;
		return piePoints.map((p, i) => {
			const fraction = p.value / pieTotal;
			const sweep = fraction * Math.PI * 2;
			const start = angle;
			const end = angle + sweep;
			angle = end;
			if (fraction >= 0.9999) {
				const d =
					innerR > 0
						? `M ${cx} ${cy - r} A ${r} ${r} 0 1 1 ${cx - 0.01} ${cy - r} Z M ${cx} ${cy - innerR} A ${innerR} ${innerR} 0 1 0 ${cx - 0.01} ${cy - innerR} Z`
						: `M ${cx} ${cy - r} A ${r} ${r} 0 1 1 ${cx - 0.01} ${cy - r} Z`;
				return { index: i, label: p.label, value: p.value, fraction, color: p.color, path: d };
			}

			const largeArc = sweep > Math.PI ? 1 : 0;
			const x1 = cx + r * Math.cos(start);
			const y1 = cy + r * Math.sin(start);
			const x2 = cx + r * Math.cos(end);
			const y2 = cy + r * Math.sin(end);

			let d: string;
			if (innerR > 0) {
				const ix1 = cx + innerR * Math.cos(end);
				const iy1 = cy + innerR * Math.sin(end);
				const ix2 = cx + innerR * Math.cos(start);
				const iy2 = cy + innerR * Math.sin(start);
				d = `M ${x1} ${y1} A ${r} ${r} 0 ${largeArc} 1 ${x2} ${y2} L ${ix1} ${iy1} A ${innerR} ${innerR} 0 ${largeArc} 0 ${ix2} ${iy2} Z`;
			} else {
				d = `M ${cx} ${cy} L ${x1} ${y1} A ${r} ${r} 0 ${largeArc} 1 ${x2} ${y2} Z`;
			}
			return { index: i, label: p.label, value: p.value, fraction, color: p.color, path: d };
		});
	});

	interface TooltipState {
		key?: string;
		title: string;
		value: string;
		sub?: string;
		color: string;
	}

	let hovered = $state<TooltipState | null>(null);
</script>

<figure class="a2ui-chart" style:flex-grow={weight} aria-label={ariaLabel ?? (title || undefined)}>
	{#if title || hovered}
		<div class="chart-header">
			<div class="chart-title">{title}</div>
			{#if hovered}
				<div class="chart-tooltip" role="status">
					<span class="tooltip-dot" style:background={hovered.color}></span>
					<span class="tooltip-label">{hovered.title}</span>
					<strong class="tooltip-value">{hovered.value}</strong>
					{#if hovered.sub}
						<span class="tooltip-sub">{hovered.sub}</span>
					{/if}
				</div>
			{/if}
		</div>
	{/if}

	{#if !lines.length || ((kind === 'pie' || kind === 'donut') && !pieTotal)}
		<div class="chart-empty">{t($locale, 'a2ui.chartEmpty')}</div>
	{:else if kind === 'pie' || kind === 'donut'}
		<div class="pie-layout">
			<svg
				class="pie-svg"
				viewBox="0 0 200 200"
				role="img"
				aria-label={ariaLabel ?? title ?? kind}
			>
				{#each pieSlices as slice (slice.index)}
					<path
						d={slice.path}
						fill={slice.color}
						fill-rule="evenodd"
						class="pie-slice"
						class:separated={pieSlices.length > 1}
						role="button"
						tabindex="0"
						aria-label={`${slice.label}: ${formatValue(slice.value)} (${Math.round(slice.fraction * 100)}%)`}
						onpointerenter={() =>
							(hovered = {
								key: `pie-${slice.index}`,
								title: slice.label,
								value: formatValue(slice.value),
								sub: `${Math.round(slice.fraction * 100)}%`,
								color: slice.color
							})}
						onpointerleave={() => (hovered = null)}
						onfocus={() =>
							(hovered = {
								key: `pie-${slice.index}`,
								title: slice.label,
								value: formatValue(slice.value),
								sub: `${Math.round(slice.fraction * 100)}%`,
								color: slice.color
							})}
						onblur={() => (hovered = null)}
					/>
				{/each}
				{#if kind === 'donut'}
					<text x="100" y="105" text-anchor="middle" class="donut-total-value">{formatValue(pieTotal)}</text>
				{/if}
			</svg>

			{#if shouldShowLegend}
				<ul class="chart-legend vertical">
					{#each pieSlices as slice (slice.index)}
						<li>
							<span class="legend-swatch" style:background={slice.color}></span>
							<span class="legend-name">{slice.label}</span>
							<span class="legend-val">{formatValue(slice.value)}</span>
							<span class="legend-pct">{Math.round(slice.fraction * 100)}%</span>
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	{:else}
		<div class="cartesian" bind:clientWidth={roomW}>
		<svg
			class="cartesian-svg"
			viewBox={`0 0 ${VB_W} ${VB_H}`}
			role="img"
			aria-label={ariaLabel ?? title ?? kind}
		>
			<defs>
				<linearGradient id={`${domId}-area`} x1="0" y1="0" x2="0" y2="1">
					<stop offset="0%" stop-color={lines[0].color} stop-opacity="0.20" />
					<stop offset="100%" stop-color={lines[0].color} stop-opacity="0.01" />
				</linearGradient>
				<linearGradient id={`${domId}-bar-grad`} x1="0" y1="0" x2="0" y2="1">
					<stop offset="0%" stop-color={lines[0].color} stop-opacity="1" />
					<stop offset="100%" stop-color={lines[0].color} stop-opacity="0.78" />
				</linearGradient>
			</defs>

			<!-- Gridlines & Y axis -->
			{#each ticks as tick (tick)}
				<line x1={PAD_L} y1={yPos(tick)} x2={VB_W - PAD_R} y2={yPos(tick)} class="grid-line" class:baseline={tick === 0} />
				<text x={PAD_L - 8} y={yPos(tick) + 3.5} text-anchor="end" class="axis-label">{formatValue(tick)}</text>
			{/each}

			{#if kind === 'bar'}
				{@const catCount = Math.max(categories.length, 1)}
				{@const groupW = plotW / catCount}
				{@const seriesCount = lines.length}
				{@const innerPad = Math.min(groupW * 0.2, 16)}
				{@const barGap = seriesCount > 1 ? 4 : 0}
				{@const maxBarW = seriesCount === 1 ? 52 : 34}
				{@const barW = Math.min(
					maxBarW,
					Math.max(
						6,
						(groupW - innerPad * 2 - barGap * (seriesCount - 1)) / seriesCount
					)
				)}
				{@const totalBarsW = barW * seriesCount + barGap * (seriesCount - 1)}
				{@const baselineY = yPos(0)}
				{@const showBarValueLabels = seriesCount === 1 && lines[0].values.every((value) => wordW(formatValue(value ?? 0)) < groupW)}

				{#each categories as cat, ci (ci)}
					{@const gx = PAD_L + ci * groupW}
					{@const startX = gx + (groupW - totalBarsW) / 2}
					{#each lines as s, si (si)}
						{@const value = s.values[ci]}
						{#if typeof value === 'number'}
							{@const y = yPos(value)}
							{@const barTop = Math.min(y, baselineY)}
							{@const barH = Math.max(2, Math.abs(baselineY - y))}
							{@const bx = startX + si * (barW + barGap)}
							{@const barKey = `bar-${ci}-${si}`}
							{@const own = plot?.colors?.[ci]}
							{@const baseColor = own === undefined ? s.color : paint(own)}
							{@const fill = seriesCount === 1 && baseColor === s.color ? `url(#${domId}-bar-grad)` : baseColor}
							<rect
								x={bx}
								y={barTop}
								width={barW}
								height={barH}
								rx="6"
								fill={fill}
								class="bar-rect"
								class:active={hovered?.key === barKey}
								role="button"
								tabindex="0"
								aria-label={`${cat}${seriesCount > 1 ? ` (${s.name})` : ''}: ${formatValue(value)}`}
								onpointerenter={() =>
									(hovered = {
										key: barKey,
										title: seriesCount > 1 ? `${cat} · ${s.name}` : cat,
										value: formatValue(value),
										color: baseColor
									})}
								onpointerleave={() => (hovered = null)}
								onfocus={() =>
									(hovered = {
										key: barKey,
										title: seriesCount > 1 ? `${cat} · ${s.name}` : cat,
										value: formatValue(value),
										color: baseColor
									})}
								onblur={() => (hovered = null)}
							/>
							{#if showBarValueLabels}
								<text
									x={bx + barW / 2}
									y={value >= 0 ? barTop - 6 : barTop + barH + 12}
									text-anchor="middle"
									class="bar-value-label"
									class:active={hovered?.key === barKey}
								>
									{formatValue(value)}
								</text>
							{/if}
						{/if}
					{/each}
				{/each}
			{:else}
				<!-- Line chart -->
				{#each lines as s, si (si)}
					{@const coords = s.values.flatMap((value, pi) => value === null ? [] : [{
						x: centre(pi),
						y: yPos(value),
						label: categories[pi],
						value
					}])}
					{@const linePoints = coords.map((c) => `${c.x},${c.y}`).join(' ')}

					{#if lines.length === 1 && coords.length > 1}
						<polygon
							points={`${coords[0].x},${yPos(0)} ${linePoints} ${coords[coords.length - 1].x},${yPos(0)}`}
							fill={`url(#${domId}-area)`}
						/>
					{/if}

					{#if coords.length > 1}
						<polyline
							points={linePoints}
							fill="none"
							stroke={s.color}
							stroke-width="2.25"
							stroke-linecap="round"
							stroke-linejoin="round"
						/>
					{/if}

					{#each coords as c, ci (ci)}
						<circle
							cx={c.x}
							cy={c.y}
							r={categories.length > 24 ? 2.5 : 4}
							fill={s.color}
							class="line-dot"
							role="button"
							tabindex="0"
							aria-label={`${c.label}${lines.length > 1 ? ` (${s.name})` : ''}: ${formatValue(c.value)}`}
							onpointerenter={() =>
								(hovered = {
									title: lines.length > 1 ? `${c.label} · ${s.name}` : c.label,
									value: formatValue(c.value),
									color: s.color
								})}
							onpointerleave={() => (hovered = null)}
							onfocus={() =>
								(hovered = {
									title: lines.length > 1 ? `${c.label} · ${s.name}` : c.label,
									value: formatValue(c.value),
									color: s.color
								})}
							onblur={() => (hovered = null)}
						/>
					{/each}
				{/each}

			{/if}
			{#each names as name, ni (ni)}
				<text x={name.x} y={VB_H - 10} text-anchor="middle" class="axis-label">{name.text}</text>
			{/each}
		</svg>
		</div>

		{#if shouldShowLegend && lines.length > 1}
			<ul class="chart-legend horizontal">
				{#each lines as s, si (si)}
					<li>
						<span class="legend-swatch" style:background={s.color}></span>
						<span class="legend-name">{s.name}</span>
					</li>
				{/each}
			</ul>
		{/if}
	{/if}

	{#if caption}
		<figcaption class="chart-caption">{caption}</figcaption>
	{/if}
</figure>

<style>
	.a2ui-chart {
		display: flex;
		flex-direction: column;
		gap: 0.6rem;
		min-width: 0;
		margin: var(--a2ui-space-leaf);
		padding: 1rem 1.125rem;
		border: 1px solid var(--a2ui-hairline);
		border-radius: var(--a2ui-radius);
		background: var(--a2ui-card-bg);
		box-shadow: var(--a2ui-card-shadow);
	}
	.chart-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 0.5rem;
		min-height: 1.5rem;
	}
	.chart-title {
		font-size: 0.875rem;
		font-weight: 600;
		letter-spacing: -0.01em;
		color: var(--a2ui-color-text);
	}
	.chart-tooltip {
		display: inline-flex;
		align-items: center;
		gap: 0.35rem;
		padding: 0.16rem 0.58rem;
		border-radius: 999px;
		background: var(--a2ui-subtle-bg);
		border: 1px solid var(--a2ui-hairline);
		font-size: 0.74rem;
		color: var(--a2ui-color-text);
		font-variant-numeric: tabular-nums;
	}
	.tooltip-dot {
		width: 0.45rem;
		height: 0.45rem;
		border-radius: 999px;
		flex-shrink: 0;
	}
	.tooltip-label,
	.tooltip-sub {
		color: var(--a2ui-color-text-muted);
	}
	.cartesian {
		min-width: 0;
	}
	.cartesian-svg {
		width: 100%;
		height: auto;
		display: block;
		overflow: visible;
	}
	.grid-line {
		stroke: var(--a2ui-hairline);
		stroke-width: 1;
		stroke-dasharray: 3 3;
	}
	.grid-line.baseline {
		stroke-dasharray: none;
		stroke: var(--a2ui-hairline-strong);
	}
	.axis-label {
		fill: var(--a2ui-color-text-muted);
		font-size: 11px;
		opacity: 0.85;
		font-variant-numeric: tabular-nums;
	}
	.bar-rect {
		cursor: pointer;
		transition: opacity 140ms ease, filter 140ms ease;
	}
	.bar-rect:hover,
	.bar-rect:focus-visible,
	.bar-rect.active {
		filter: brightness(1.06);
		outline: none;
	}
	.bar-value-label {
		fill: var(--a2ui-color-text-muted);
		font-size: 10.5px;
		font-weight: 500;
		font-variant-numeric: tabular-nums;
		pointer-events: none;
		opacity: 0.82;
		transition: fill 140ms ease, opacity 140ms ease;
	}
	.bar-value-label.active {
		fill: var(--a2ui-color-text);
		font-weight: 600;
		opacity: 1;
	}
	.line-dot {
		stroke: var(--a2ui-card-bg);
		stroke-width: 2;
		cursor: pointer;
		transition: r 120ms ease;
	}
	.line-dot:hover,
	.line-dot:focus-visible {
		r: 5.5;
		outline: none;
	}
	.pie-layout {
		display: flex;
		align-items: center;
		justify-content: center;
		flex-wrap: wrap;
		gap: 1.35rem;
	}
	.pie-svg {
		width: 172px;
		height: 172px;
		flex-shrink: 0;
	}
	.pie-slice {
		cursor: pointer;
		transition: opacity 140ms ease;
	}
	.pie-slice.separated {
		stroke: var(--a2ui-card-bg);
		stroke-width: 2;
		stroke-linejoin: round;
	}
	.pie-slice:hover,
	.pie-slice:focus-visible {
		opacity: 0.86;
		outline: none;
	}
	.donut-total-value {
		fill: var(--a2ui-color-text);
		font-size: 15.5px;
		font-weight: 650;
		letter-spacing: -0.025em;
		font-variant-numeric: tabular-nums;
	}
	.chart-legend {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		gap: 0.45rem 0.9rem;
		font-size: 0.78rem;
		color: var(--a2ui-color-text);
	}
	.chart-legend.horizontal {
		flex-wrap: wrap;
	}
	.chart-legend.vertical {
		flex-direction: column;
		flex: 1 1 10rem;
		min-width: 0;
	}
	.chart-legend li {
		display: flex;
		align-items: center;
		gap: 0.45rem;
		min-width: 0;
	}
	.legend-swatch {
		width: 0.55rem;
		height: 0.55rem;
		border-radius: 3px;
		flex-shrink: 0;
	}
	.legend-name {
		color: var(--a2ui-color-text);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.legend-val {
		margin-left: auto;
		font-weight: 600;
		font-variant-numeric: tabular-nums;
	}
	.legend-pct {
		color: var(--a2ui-color-text-muted);
		font-variant-numeric: tabular-nums;
		min-width: 2.2rem;
		text-align: right;
	}
	.chart-caption {
		font-size: 0.75rem;
		color: var(--a2ui-color-text-muted);
		line-height: 1.4;
	}
	.chart-empty {
		padding: 1.5rem 0.75rem;
		text-align: center;
		font-size: 0.8125rem;
		color: var(--a2ui-color-text-muted);
	}
</style>
