<script lang="ts">
	type BadgeTone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger' | 'info';

	interface Props {
		text?: unknown;
		label?: unknown;
		tone?: BadgeTone;
		weight?: number;
		ariaLabel?: string;
	}

	let {
		text,
		label,
		tone = 'neutral',
		weight,
		ariaLabel
	}: Props = $props();

	const content = $derived(
		text !== null && text !== undefined
			? String(text)
			: label !== null && label !== undefined
				? String(label)
				: ''
	);
	const normalizedTone = $derived<BadgeTone>(
		tone === 'accent' || tone === 'success' || tone === 'warning' || tone === 'danger' || tone === 'info'
			? tone
			: 'neutral'
	);
</script>

{#if content}
	<span
		class="a2ui-badge"
		data-tone={normalizedTone}
		style:flex-grow={weight}
		aria-label={ariaLabel}
	>
		{content}
	</span>
{/if}

<style>
	.a2ui-badge {
		display: inline-flex;
		align-items: center;
		align-self: flex-start;
		max-width: 100%;
		margin: var(--a2ui-space-leaf);
		padding: 0.18rem 0.6rem;
		border-radius: 999px;
		border: 1px solid var(--a2ui-hairline);
		background: var(--a2ui-subtle-bg);
		color: var(--a2ui-color-text-muted);
		font-size: 11.5px;
		font-weight: 550;
		letter-spacing: 0.005em;
		line-height: 1.35;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.a2ui-badge[data-tone='accent'],
	.a2ui-badge[data-tone='info'] {
		border-color: var(--a2ui-info-border);
		background: var(--a2ui-info-fill);
		color: var(--a2ui-info-ink);
	}
	.a2ui-badge[data-tone='success'] {
		border-color: var(--a2ui-success-border);
		background: var(--a2ui-success-fill);
		color: var(--a2ui-success-ink);
	}
	.a2ui-badge[data-tone='warning'] {
		border-color: var(--a2ui-warning-border);
		background: var(--a2ui-warning-fill);
		color: var(--a2ui-warning-ink);
	}
	.a2ui-badge[data-tone='danger'] {
		border-color: var(--a2ui-danger-border);
		background: var(--a2ui-danger-fill);
		color: var(--a2ui-danger-ink);
	}
</style>
