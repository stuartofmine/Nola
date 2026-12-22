<script lang="ts">
	import { locale, t } from '../../../../lib/i18n';

	type ColumnAlign = 'left' | 'center' | 'right';
	type RawColumn =
		| string
		| {
				key?: string;
				dataIndex?: string;
				accessorKey?: string;
				accessor?: string;
				field?: string;
				id?: string;
				name?: string;
				label?: string;
				title?: string;
				header?: string;
				align?: ColumnAlign;
				sortable?: boolean;
		  };

	interface NormalizedColumn {
		key: string;
		label: string;
		align: ColumnAlign;
		sortable: boolean;
		index: number;
	}

	interface Props {
		columns?: RawColumn[];
		headers?: RawColumn[];
		cols?: RawColumn[];
		rows?: Array<Record<string, unknown> | unknown[]>;
		caption?: string;
		title?: string;
		searchable?: boolean;
		sortable?: boolean;
		compact?: boolean;
		weight?: number;
		ariaLabel?: string;
	}

	let {
		columns = [],
		headers = [],
		cols = [],
		rows = [],
		caption,
		title,
		searchable = false,
		sortable = true,
		compact = false,
		weight,
		ariaLabel
	}: Props = $props();

	// Preserved across streaming snapshot updates.
	let sortCol = $state<number | null>(null);
	let sortDir = $state<'asc' | 'desc'>('asc');
	let searchQuery = $state('');

	const tableCaption = $derived(caption ?? title ?? '');

	const normalizedColumns = $derived.by<NormalizedColumn[]>(() => {
		const rawCols =
			Array.isArray(columns) && columns.length > 0
				? columns
				: Array.isArray(headers) && headers.length > 0
					? headers
					: Array.isArray(cols) && cols.length > 0
						? cols
						: [];
		if (rawCols.length > 0) {
			return rawCols.map((col, index) => {
				if (typeof col === 'string') {
					return { key: col, label: col, align: 'left', sortable, index };
				}
				const key = String(
					col.key ??
						col.dataIndex ??
						col.accessorKey ??
						col.accessor ??
						col.field ??
						col.id ??
						col.name ??
						col.label ??
						col.title ??
						col.header ??
						index
				);
				const label = String(
					col.label ?? col.title ?? col.header ?? col.name ?? col.key ?? col.field ?? col.id ?? ''
				);
				const align: ColumnAlign =
					col.align === 'center' || col.align === 'right' ? col.align : 'left';
				return {
					key,
					label,
					align,
					sortable: col.sortable ?? sortable,
					index
				};
			});
		}
		// Infer columns from the first object row if columns were omitted.
		if (Array.isArray(rows) && rows.length > 0 && rows[0] && !Array.isArray(rows[0])) {
			return Object.keys(rows[0]).map((key, index) => ({
				key,
				label: key,
				align: 'left' as ColumnAlign,
				sortable,
				index
			}));
		}
		return [];
	});

	function readCell(row: Record<string, unknown> | unknown[], col: NormalizedColumn): unknown {
		if (Array.isArray(row)) {
			return row[col.index];
		}
		if (row && typeof row === 'object') {
			if (Object.hasOwn(row, col.key)) return row[col.key];
			if (Object.hasOwn(row, col.label)) return row[col.label];
		}
		return '';
	}

	function formatCell(val: unknown): string {
		if (val === null || val === undefined) return '';
		if (typeof val === 'object') {
			try {
				return JSON.stringify(val);
			} catch {
				return String(val);
			}
		}
		return String(val);
	}

	function toSortableNumber(val: unknown): number | null {
		if (typeof val === 'number' && Number.isFinite(val)) return val;
		if (typeof val === 'string') {
			const cleaned = val.trim().replace(/[$,%]/g, '').replace(/,/g, '');
			if (!cleaned) return null;
			const parsed = Number(cleaned);
			if (Number.isFinite(parsed)) return parsed;
		}
		return null;
	}

	const normalizedRows = $derived.by(() => {
		const safeRows = Array.isArray(rows) ? rows : [];
		return safeRows.map((row, rowIndex) => ({
			rowIndex,
			cells: normalizedColumns.map((col) => readCell(row, col))
		}));
	});

	const visibleRows = $derived.by(() => {
		const needle = searchQuery.trim().toLowerCase();
		const filtered = needle
			? normalizedRows.filter((r) =>
					r.cells.some((cell) => formatCell(cell).toLowerCase().includes(needle))
				)
			: normalizedRows;

		if (sortCol === null || sortCol < 0 || sortCol >= normalizedColumns.length) {
			return filtered;
		}
		const colIndex = sortCol;
		const dir = sortDir === 'asc' ? 1 : -1;
		return [...filtered].sort((a, b) => {
			const av = a.cells[colIndex];
			const bv = b.cells[colIndex];
			const an = toSortableNumber(av);
			const bn = toSortableNumber(bv);
			if (an !== null && bn !== null) {
				return (an - bn) * dir;
			}
			return formatCell(av).localeCompare(formatCell(bv), undefined, {
				numeric: true,
				sensitivity: 'base'
			}) * dir;
		});
	});

	function toggleSort(col: NormalizedColumn) {
		if (!col.sortable) return;
		if (sortCol === col.index) {
			sortDir = sortDir === 'asc' ? 'desc' : 'asc';
		} else {
			sortCol = col.index;
			sortDir = 'asc';
		}
	}
</script>

<div class="a2ui-table-wrap" class:compact style:flex-grow={weight}>
	{#if tableCaption || searchable}
		<div class="table-toolbar">
			{#if tableCaption}
				<div class="table-caption">{tableCaption}</div>
			{/if}
			{#if searchable}
				<input
					type="search"
					class="table-search"
					bind:value={searchQuery}
					placeholder={t($locale, 'a2ui.tableSearch')}
					aria-label={t($locale, 'a2ui.tableSearch')}
				/>
			{/if}
		</div>
	{/if}

	<div class="table-scroll">
		<table class="a2ui-table" aria-label={ariaLabel ?? (tableCaption || undefined)}>
			{#if normalizedColumns.length > 0}
				<thead>
					<tr>
						{#each normalizedColumns as col (col.index)}
							<th
								scope="col"
								style:text-align={col.align}
								aria-sort={sortCol === col.index
									? sortDir === 'asc'
										? 'ascending'
										: 'descending'
									: col.sortable
										? 'none'
										: undefined}
							>
								{#if col.sortable}
									<button
										type="button"
										class="sort-btn"
										class:active={sortCol === col.index}
										style:justify-content={col.align === 'right'
											? 'flex-end'
											: col.align === 'center'
												? 'center'
												: 'flex-start'}
										onclick={() => toggleSort(col)}
									>
										<span>{col.label}</span>
										<span class="sort-indicator" aria-hidden="true">
											{#if sortCol === col.index}
												{sortDir === 'asc' ? '▲' : '▼'}
											{:else}
												⇅
											{/if}
										</span>
									</button>
								{:else}
									<span>{col.label}</span>
								{/if}
							</th>
						{/each}
					</tr>
				</thead>
			{/if}
			<tbody>
				{#if visibleRows.length === 0}
					<tr>
						<td class="empty-cell" colspan={Math.max(normalizedColumns.length, 1)}>
							{t($locale, 'a2ui.tableEmpty')}
						</td>
					</tr>
				{:else}
					{#each visibleRows as row (row.rowIndex)}
						<tr>
							{#each row.cells as cell, ci (ci)}
								{@const align = normalizedColumns[ci]?.align ?? 'left'}
								<td
									style:text-align={align}
									class:numeric={align === 'right' || typeof cell === 'number' || toSortableNumber(cell) !== null}
								>
									{formatCell(cell)}
								</td>
							{/each}
						</tr>
					{/each}
				{/if}
			</tbody>
		</table>
	</div>
</div>

<style>
	.a2ui-table-wrap {
		display: flex;
		flex-direction: column;
		min-width: 0;
		margin: var(--a2ui-space-leaf);
		border: 1px solid var(--a2ui-hairline);
		border-radius: var(--a2ui-radius);
		background: var(--a2ui-card-bg);
		box-shadow: var(--a2ui-card-shadow);
		overflow: hidden;
	}
	.table-toolbar {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 0.5rem;
		padding: 0.68rem 0.95rem;
		border-bottom: 1px solid var(--a2ui-hairline);
		background: var(--a2ui-card-bg);
	}
	.table-caption {
		font-size: 0.86rem;
		font-weight: 600;
		letter-spacing: -0.01em;
		color: var(--a2ui-color-text);
		min-width: 0;
	}
	.table-search {
		font: inherit;
		font-size: 0.78rem;
		color: var(--a2ui-color-text);
		background: var(--a2ui-subtle-bg);
		border: 1px solid var(--a2ui-hairline);
		border-radius: var(--a2ui-radius-small);
		padding: 0.3rem 0.65rem;
		min-width: 9.5rem;
		max-width: 15rem;
		flex: 0 1 12.5rem;
		transition: border-color 140ms ease, box-shadow 140ms ease, background-color 140ms ease;
	}
	.table-search:hover {
		border-color: var(--a2ui-hairline-strong);
	}
	.table-search:focus-visible {
		outline: none;
		border-color: var(--a2ui-accent);
		box-shadow: 0 0 0 2px var(--a2ui-accent-soft);
		background: var(--a2ui-card-bg);
	}
	.table-scroll {
		overflow-x: auto;
		min-width: 0;
	}
	.a2ui-table {
		width: 100%;
		border-collapse: collapse;
		font-size: 0.84375rem;
		line-height: 1.45;
		color: var(--a2ui-color-text);
	}
	.a2ui-table th,
	.a2ui-table td {
		padding: 10px 12px;
		border-bottom: 1px solid var(--a2ui-hairline);
		vertical-align: middle;
	}
	.a2ui-table-wrap.compact .a2ui-table th,
	.a2ui-table-wrap.compact .a2ui-table td {
		padding: 6px 10px;
		font-size: 0.78125rem;
	}
	.a2ui-table thead th {
		background: var(--a2ui-header-bg);
		color: var(--a2ui-color-text-muted);
		font-weight: 550;
		font-size: 0.78125rem;
		letter-spacing: 0.01em;
		white-space: nowrap;
	}
	.a2ui-table tbody tr:last-child td {
		border-bottom: none;
	}
	.a2ui-table tbody td {
		transition: background-color 110ms ease;
	}
	.a2ui-table tbody tr:hover td {
		background: var(--a2ui-subtle-bg);
	}
	.a2ui-table td.numeric {
		font-variant-numeric: tabular-nums;
	}
	.sort-btn {
		appearance: none;
		display: inline-flex;
		align-items: center;
		gap: 0.3rem;
		width: 100%;
		padding: 0;
		min-height: auto;
		min-width: auto;
		border: none;
		border-radius: 0;
		background: transparent;
		color: inherit;
		font: inherit;
		cursor: pointer;
	}
	.sort-btn:hover,
	.sort-btn.active {
		color: var(--a2ui-color-text);
	}
	.sort-indicator {
		font-size: 0.64rem;
		opacity: 0.55;
	}
	.sort-btn.active .sort-indicator {
		opacity: 1;
		color: var(--a2ui-accent);
	}
	.empty-cell {
		text-align: center;
		color: var(--a2ui-color-text-muted);
		padding: 1.25rem 0.95rem;
	}
</style>
