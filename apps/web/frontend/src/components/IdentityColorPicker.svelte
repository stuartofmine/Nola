<script lang="ts">
    // The colour of a Bot or an expert.
    import { locale, t } from '../lib/i18n';
    import { identityColors, identitySolid } from '../lib/identityColors';

    let { value = $bindable(), disabled = false }: { value: string; disabled?: boolean } = $props();
</script>

<div class="identity-colors">
    {#each identityColors as color (color)}
        <button
            type="button"
            class="identity-color"
            class:selected={value === color}
            style:--swatch={identitySolid(color)}
            aria-label={t($locale, 'botEditor.color.' + color)}
            aria-pressed={value === color}
            {disabled}
            onclick={() => (value = color)}
        ></button>
    {/each}
</div>

<style>
    .identity-colors { display: flex; flex-wrap: wrap; gap: 2px; }
    .identity-colors .identity-color {
        display: grid; place-items: center; place-content: center; padding: 0; border: 0;
        border-radius: 50%; width: 38px; height: 38px; min-height: 0; min-width: 0;
        background: transparent; box-shadow: none;
    }
    .identity-color::before {
        content: ''; grid-area: 1 / 1; width: 26px; height: 26px; border-radius: 50%; background: var(--swatch);
    }
    .identity-color:hover::before { box-shadow: 0 0 0 2px var(--surface), 0 0 0 3px var(--muted); }
    .identity-color.selected::before { box-shadow: 0 0 0 2px var(--surface), 0 0 0 4px var(--content); }
    .identity-color.selected::after {
        content: ''; grid-area: 1 / 1; width: 5px; height: 10px; transform: translateY(-1px) rotate(45deg);
        border: solid #fff; border-width: 0 2px 2px 0; filter: drop-shadow(0 1px 1px rgb(0 0 0 / .4));
    }
    @media (max-width: 760px) {
        .identity-colors { display: grid; grid-template-columns: repeat(4, minmax(44px, 1fr)); max-width: 390px; }
        .identity-colors .identity-color { width: 44px; height: 44px; justify-self: center; }
    }
</style>
