<script lang="ts">
    let { size = 16 }: { size?: number } = $props();
</script>

<svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24"
    fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">
    <rect x="4.5" y="10" width="15" height="11" rx="2.5" />
    <path d="M7.5 10V7a4.5 4.5 0 0 1 9 0v3M12 14.5v2" />
</svg>

<style>
    svg { flex: none; vertical-align: middle; }
</style>
