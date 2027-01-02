<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import { loadAnswering, saveAnswering, type Answering } from '../lib/answering';
    import { onCoreChange } from '../lib/changes';
    import { locale, t } from '../lib/i18n';

    let answering = $state<Answering | null>(null);
    let text = $state('');
    /** Typed here and not yet in Core. */
    let edited = $state(false);
    let error = $state('');
    let pause: ReturnType<typeof setTimeout> | undefined;
    let disposed = false;
    // One after the other, so that an older answer never covers a newer choice.
    let last: Promise<unknown> = Promise.resolve();

    function ask(question: () => Promise<Answering>, failure: 'settings.readFailed' | 'settings.writeFailed') {
        const answer = last.then(question);
        last = answer.catch(() => {});
        return answer.then(saved => {
            if (disposed) return;
            answering = saved; error = '';
            if (!edited) text = saved.custom_instructions;
        }, () => { if (!disposed) error = t($locale, failure); });
    }

    const load = () => void ask(() => loadAnswering(), 'settings.readFailed');

    async function choose(style: string) {
        const before = answering;
        if (!before || style === before.response_style) return;
        answering = { ...before, response_style: style };
        await ask(() => saveAnswering({ response_style: style }), 'settings.writeFailed');
        if (error && !disposed) answering = before;
    }

    function write() {
        clearTimeout(pause);
        if (!edited) return;
        const written = text;
        void ask(() => saveAnswering({ custom_instructions: written }).then(saved => {
            if (text === written) edited = false;
            return saved;
        }), 'settings.writeFailed');
    }

    function typed() {
        edited = true;
        clearTimeout(pause);
        pause = setTimeout(write, 1000);
    }

    // The names of the styles come in the language of the page.
    $effect(() => { void $locale; untrack(load); });
    onCoreChange(['settings'], load);
    onDestroy(() => { write(); disposed = true; });
</script>

<section class="card preferences-card" data-testid="answering-settings" aria-busy={!answering && !error}>
    <h2>{t($locale, 'answering.title')}</h2>
    <label>{t($locale, 'answering.style')}
        <select data-testid="settings-reply-style" value={answering?.response_style} disabled={!answering} onchange={e => void choose(e.currentTarget.value)}>
            {#each answering?.response_styles ?? [] as style (style.id)}<option value={style.id}>{style.name}</option>{/each}
        </select>
    </label>
    <label class="instructions"><span>{t($locale, 'answering.instructions')}</span>
        <textarea data-testid="settings-instructions" rows="4" bind:value={text} oninput={typed} onblur={write} disabled={!answering} aria-describedby="settings-instructions-hint"></textarea>
    </label>
    <p id="settings-instructions-hint">{t($locale, 'answering.instructionsHint')}</p>
    {#if error}
        <p role="alert" class="error">{error}</p>
        <div class="actions"><button type="button" onclick={() => edited ? write() : load()}>{t($locale, 'settings.retryRead')}</button></div>
    {/if}
</section>

<style>
    .instructions { flex-direction: column; align-items: stretch; gap: 8px; }
    textarea { min-height: 96px; max-height: 40vh; field-sizing: content; resize: vertical; }
</style>
