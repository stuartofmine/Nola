<script lang="ts">
    import { slideTabs } from '../lib/slideTabs';
    import { parseMcpLaunch } from '../lib/capabilities';
    import { locale, t } from '../lib/i18n';

    let { value = $bindable() }: { value: string } = $props();
    let showJson = $state(false);

    // Both views edit the same draft. Keep JSON for values a line-based form cannot round-trip.
    const fields = $derived.by(() => {
        const launch = parseMcpLaunch(value);
        if (!launch) return;
        const [command, ...args] = Array.isArray(launch.command) ? launch.command : [launch.command, ...(launch.args ?? [])];
        if ([command, ...args, launch.cwd ?? ''].some(text => /[\r\n]/.test(text)) || (args.length === 1 && !args[0])) return;
        return { command, args, cwd: launch.cwd };
    });
    const jsonMode = $derived(showJson || !fields);

    function update(change: { command?: string; args?: string[]; cwd?: string }) {
        if (!fields) return;
        const { command, args, cwd } = { ...fields, ...change };
        value = JSON.stringify({ command, args: args.length ? args : undefined, cwd: cwd || undefined }, null, 2);
    }
</script>

<div class="launch-fields">
    <div class="tabs" use:slideTabs={jsonMode} role="group" aria-label={t($locale, 'capability.launch')}>
        <button type="button" disabled={!fields} aria-pressed={!jsonMode} onclick={() => showJson = false}>{t($locale, 'capability.launchForm')}</button>
        <button type="button" aria-pressed={jsonMode} onclick={() => showJson = true}>JSON</button>
    </div>
    {#if fields && !jsonMode}
        <label>
            {t($locale, 'capability.launchCommand')}
            <input name="command" value={fields.command} placeholder="npx" spellcheck="false" autocapitalize="off"
                required pattern=".*\S.*" oninput={event => update({ command: event.currentTarget.value })} />
        </label>
        <label>
            {t($locale, 'capability.launchArgs')}
            <textarea name="args" rows="3" value={fields.args.join('\n')} spellcheck="false" autocapitalize="off"
                placeholder={'-y\n@modelcontextprotocol/server-filesystem\n/path'}
                oninput={event => update({ args: event.currentTarget.value ? event.currentTarget.value.split('\n') : [] })}></textarea>
        </label>
        <label>
            {t($locale, 'capability.launchCwd')}
            <input name="cwd" value={fields.cwd ?? ''} spellcheck="false" autocapitalize="off"
                oninput={event => update({ cwd: event.currentTarget.value })} />
        </label>
    {:else}
        <label>
            {t($locale, 'capability.launch')}
            <textarea class="instructions" name="launch" bind:value oninput={() => showJson = true} required spellcheck="false" autocapitalize="off" rows="7"
                placeholder={'{"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "/path"]}'}></textarea>
        </label>
    {/if}
</div>

<style>
    .launch-fields { display: grid; gap: 12px; min-width: 0; }
    .launch-fields label { font-weight: 550; gap: 6px; }
    .launch-fields input, .launch-fields textarea { min-height: var(--control-hit-size); font-weight: 400; font-family: var(--font-mono, ui-monospace, monospace); }
    .launch-fields .tabs { --tab-radius: 9px; max-width: 100%; border-radius: 12px; }
    .launch-fields .tabs button { min-height: 30px; border-radius: 9px; }
    @media (pointer: coarse), (max-width: 760px) {
        .launch-fields .tabs button { min-height: 44px; }
    }
</style>
