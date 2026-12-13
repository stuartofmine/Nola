<script lang="ts">
    import { onMount } from 'svelte';
    import { loadV2MessagesWithUsage } from '../lib/v2Chat';

    let { conversationId, version }: { conversationId: string; version: string } = $props();
    let element: HTMLSpanElement;
    let visible = $state(false);
    let preview = $state('');
    let completed = '';
    const identity = $derived(JSON.stringify([conversationId, version]));

    function stripMarkdownPreview(raw: string): string {
        return raw
            .slice(0, 640)
            .replace(/```[\w-]*\n?/g, ' ')
            .replace(/^\s*\|?(?:\s*:?-{3,}:?\s*\|)+\s*$/gm, ' ')
            .replace(/\|/g, ' ')
            .replace(/\$\$([\s\S]*?)\$\$/g, ' ')
            .replace(/\$([^$\n]+)\$/g, '$1')
            .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
            .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
            .replace(/`([^`]+)`/g, '$1')
            .replace(/^\s{0,3}(?:#{1,6}\s+|>\s*|[-*+]\s+|\d+\.\s+)/gm, '')
            .replace(/[*_~]+/g, '')
            .replace(/\s+/g, ' ')
            .trim()
            .slice(0, 240);
    }

    onMount(() => {
        const observer = new IntersectionObserver(entries => {
            visible = entries.some(entry => entry.isIntersecting);
        });
        observer.observe(element);
        return () => observer.disconnect();
    });

    $effect(() => {
        identity;
        preview = '';
        completed = '';
    });

    $effect(() => {
        const key = identity;
        const id = conversationId;
        if (!visible || completed === key) return;
        const controller = new AbortController();
        const current = () => !controller.signal.aborted && identity === key && conversationId === id;
        void loadV2MessagesWithUsage(id, controller.signal, { preview: true })
            .then(({ messages }) => {
                if (!current()) return;
                let latest = '';
                for (let i = messages.length - 1; i >= 0; i--) {
                    const m = messages[i];
                    if (m.role === 'system' || !m.content) continue;
                    const text = m.role === 'assistant'
                        ? stripMarkdownPreview(m.content)
                        : m.content.replace(/\s+/g, ' ').trim().slice(0, 240);
                    if (text) {
                        latest = text;
                        break;
                    }
                }
                preview = latest;
                completed = key;
            })
            .catch(() => {});
        return () => controller.abort();
    });
</script>

<span class="row-details" bind:this={element}>
    {#if preview}<span class="preview">{preview}</span>{/if}
</span>

<style>
    .row-details { display: block; min-width: 0; min-height: 1px; }
    .preview { display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; color: var(--muted); font-size: 13px; line-height: 20px; white-space: normal; }
    @media (max-width: 700px) { .preview { font-size: 15px; line-height: 22px; } }
</style>
