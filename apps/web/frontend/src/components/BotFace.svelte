<script lang="ts">
    import { avatarInitial } from '../lib/avatarInitial';
    import { identitySolid } from '../lib/identityColors';

    /** The picture of a Bot, or its letter on its own colour. */
    let { name, color, image, size = 24 }: { name?: string | null; color?: string | null; image?: string | null; size?: number } = $props();
</script>

<span class="bot-face" style:width="{size}px" style:height="{size}px" style:font-size="{Math.round(size * .46)}px"
    style:background={image ? 'transparent' : identitySolid(color)} aria-hidden="true">
    {#if image}<img src={image} alt="" />{:else}{avatarInitial(name)}{/if}
</span>

<style>
    .bot-face { display: inline-flex; align-items: center; justify-content: center; flex: none; overflow: hidden; border-radius: 50%; color: #fff; font-weight: 700; line-height: 1; }
    img { width: 100%; height: 100%; object-fit: cover; }
</style>
