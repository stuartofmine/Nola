<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';
    let { id, owner }: { id: unknown; owner?: unknown } = $props();
    const plugin = $derived(typeof owner === 'string' ? owner : /^plugin:([^:]+):/.exec(String(id))?.[1]);
</script>

{#if plugin}
    <a class="origin" href={'/capabilities?tab=plugins&plugin=' + encodeURIComponent(plugin)} title={t($locale,'chatInspector.plugin_bundle_setup')}>
        <PrototypeIcon name="puzzle" size={14}/>{plugin}
    </a>
{/if}

<style>
    .origin { display:inline-flex; align-items:center; gap:5px; color:var(--accent); font-size:.84rem; overflow-wrap:anywhere; }
    .origin:hover { text-decoration:underline; }
</style>
