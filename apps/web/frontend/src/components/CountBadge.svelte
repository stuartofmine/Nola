<script lang="ts">
    /** How many things behind a name are new. `alert` is the red number on a tab of a phone. */
    let { count, alert = false }: { count: number; alert?: boolean } = $props();
</script>

{#if count > 0}<span class="count-badge" class:alert>{count > 99 ? '99+' : count}</span>{/if}

<style>
    .count-badge {
        flex: none; display: inline-flex; align-items: center; justify-content: center;
        min-width: 18px; height: 18px; padding: 0 5px; border-radius: 999px;
        background: var(--surface-subtle, var(--accent-subtle)); color: var(--content);
        font-size: var(--text-micro); font-weight: 600; line-height: 1; font-variant-numeric: tabular-nums;
    }
    .alert { background: var(--danger-solid); color: var(--on-danger-solid); }
</style>
