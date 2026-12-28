<script lang="ts">
    import PrototypeIcon from './PrototypeIcon.svelte';

    let { icon, title, detail }: {
        icon: 'person' | 'models';
        title: string;
        detail: string;
    } = $props();
</script>

<span class="setup-label">
    <span class="setup-icon" aria-hidden="true"><PrototypeIcon name={icon} size={19} /></span>
    <span class="setup-copy">
        <strong>{title}</strong>
        <span>{detail}</span>
    </span>
</span>

<style>
    .setup-label { display: flex; align-items: center; min-width: 0; gap: 12px; text-align: start; }
    .setup-icon {
        display: grid; place-items: center; flex: none; padding: 9px;
        background: var(--row-selected); color: var(--content); border-radius: var(--field-radius);
    }
    .setup-copy { display: grid; gap: 3px; min-width: 0; max-width: 65ch; overflow-wrap: anywhere; }
    strong { font-size: 1rem; font-weight: 600; line-height: 1.35; color: var(--content); text-wrap: balance; }
    .setup-copy > span { font-size: .875rem; font-weight: 400; line-height: 1.5; color: var(--content-muted); text-wrap: pretty; }
</style>
