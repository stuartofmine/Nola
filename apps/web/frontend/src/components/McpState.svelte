<script lang="ts">
    import type { Capability } from '../lib/capabilities';
    import { locale, t } from '../lib/i18n';
    let { server, checking = false }: { server: Capability; checking?: boolean } = $props();
    const state = $derived(server.enabled === false ? 'off' : ['available', 'authorization_required', 'unavailable'].includes(String(server.availability)) ? String(server.availability) : 'unknown');
    const key = $derived(checking ? 'capability.mcpChecking' : state === 'off' ? 'capability.disabled' : 'capability.mcpState.' + state);
</script>

<span class="mcp-state" data-state={checking ? 'unknown' : state} title={typeof server.error === 'string' ? server.error : undefined}><i aria-hidden="true"></i>{t($locale, key)}</span>

<style>
    .mcp-state { display: inline-flex; align-items: center; gap: 6px; min-width: 0; color: var(--muted); font-size: var(--text-caption); font-weight: 500; line-height: 1.4; }
    i { flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--muted); opacity: .55; }
    .mcp-state[data-state='available'] i { background: var(--success); opacity: 1; }
    .mcp-state[data-state='authorization_required'] i { background: var(--warning, #d97706); opacity: 1; }
    .mcp-state[data-state='unavailable'] i { background: var(--danger); opacity: 1; }
</style>
