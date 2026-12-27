<script module lang="ts">
    type Plugin = {id?: string; configurable?: boolean; source: string; enabled?: boolean; pages: {id:string; title:string}[]; links: {title:string; url:string}[]};
    type ListedPlugin = {id: string; name?: string; version?: string; entry_path?: string; enabled?: boolean};
    type Profile = {runtime:string; profile:string; available:boolean; packages:Plugin[]; error?:string};

    let cachedProfiles: Profile[] | undefined;
    let cachedListedPlugins: ListedPlugin[] = [];
</script>

<script lang="ts">
    import { onMount, tick } from 'svelte';
    import { api as base, ApiError, errorMessage } from '../lib/api';
    import { desktopPluginPath, desktopPluginsChanged } from '../lib/desktopPluginPages';
    import { locale, t } from '../lib/i18n';
    import { dismissibleDisclosure } from '../lib/dismissibleDisclosure';
    import { safeExternalHttpUrl } from '../lib/safeUrl';
    import { workspacePageApi, workspacePageLocation, workspaceDialog } from '../lib/workspacePageLocation';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';

    const RUNTIME_LABELS: Record<string, string> = {
        pi: 'Pi',
        dsh: 'DeepSeek Harness',
    };
    function profileKey(profile: Pick<Profile, 'runtime' | 'profile'>): string {
        return `${profile.runtime}::${profile.profile}`;
    }
    function runtimeLabel(runtime: string): string {
        return RUNTIME_LABELS[runtime] ?? runtime;
    }
    const api = workspacePageApi(base);
    const host = window.location.host;
    let profiles = $state<Profile[] | undefined>(cachedProfiles);
    let listedPlugins = $state<ListedPlugin[]>(cachedListedPlugins);
    type Field = {key:string; label?:string; type:'secret'|'text'|'select'|'boolean'; required?:boolean; options?:string[]};
    type Configuration = {
        revision:string; settings:Field[]; values:Record<string,string|boolean>; stored:string[];
        providers:{name:string;endpoint:string}[]; data_sources:{name:string;location:string}[];
        mcp_servers:{name:string;target:string}[]; requires:string[];
    };
    let configuration = $state<Configuration>();
    let editing = $state('');
    let dialog: HTMLDialogElement;
    let setupError = $state('');
    async function configure(id:string) {
        busy = true;
        setupError = error = '';
        try {
            configuration = await api<Configuration>('/api/plugins/configuration?plugin_id=' + encodeURIComponent(id));
            editing = id;
            dialog.showModal();
        } catch (cause) { error = errorMessage(cause); }
        finally { busy = false; }
    }
    async function applyConfiguration() {
        if (!configuration || busy) return;
        busy = true;
        setupError = '';
        try {
            const {revision,values} = configuration;
            await api('/api/plugins/configuration', {method:'POST',body:JSON.stringify({plugin_id:editing,revision,values})});
            dialog.close();
            window.dispatchEvent(new Event(desktopPluginsChanged));
        } catch (cause) { setupError = errorMessage(cause); }
        finally { busy = false; }
    }
    let chosen = $state('');
    let draft = $state('');
    let adding = $state(false);
    let busy = $state(false);
    let refreshing = $state(false);
    let error = $state('');
    let readError = $state('');
    let disposed = false;
    let gate: ConfirmationHandle;
    let field = $state<HTMLInputElement>();
    let addButton = $state<HTMLButtonElement>();
    let list = $state<HTMLUListElement>();
    const selected = $derived(profiles?.find(profile => profileKey(profile) === chosen));
    const entries = $derived(profiles?.flatMap(profile => profile.packages.map(plugin => ({profile,plugin}))) ?? []);
    const usable = $derived(profiles?.some(profile => profile.available));
    const profileErrors = $derived(profiles?.filter(profile => profile.error) ?? []);

    function label(profile: Profile) {
        const baseLabel = runtimeLabel(profile.runtime);
        if (profile.runtime === 'pi' || profile.runtime === 'dsh') return baseLabel;
        const suffix = profile.profile === 'web'
            ? 'Web'
            : profile.profile === 'terminal'
              ? t($locale, 'plugin.terminal')
              : profile.profile;
        return suffix ? `${baseLabel} · ${suffix}` : baseLabel;
    }
    function linkHost(url: string) {
        try { return new URL(url).host; }
        catch { return url; }
    }
    function packageInfo(source: string) {
        const registryName = source.replace(/^npm:/,'');
        const npm = /^((?:@[\w.-]+\/)?[\w.-]+)(?:@([^/]+))?$/.exec(registryName);
        if (npm) return {name:npm[1],version:npm[2]};
        return {name:source.split(/[\\/]/).filter(Boolean).at(-1) ?? source,version:undefined};
    }
    async function read() {
        const response = await api<{profiles:Profile[]; plugins?: ListedPlugin[]}>('/api/harness-plugins', {
            method:'POST', body:JSON.stringify({action:'library'}),
        });
        if (disposed) return;
        if (!Array.isArray(response.profiles)) throw Error(t($locale,'plugin.readError'));
        profiles = response.profiles;
        listedPlugins = Array.isArray(response.plugins) ? response.plugins : [];
        cachedProfiles = profiles;
        cachedListedPlugins = listedPlugins;
        readError = '';
    }
    function matchListed(plugin: Plugin) {
        const info = packageInfo(plugin.source);
        return listedPlugins.find(item =>
            (plugin.id && item.id === plugin.id)
            || item.entry_path === plugin.source
            || (item.name && item.version && `${item.name}@${item.version}` === plugin.source)
            || item.id === info.name
            || item.name === info.name,
        );
    }
    function pluginId(plugin: Plugin): string {
        return plugin.id ?? matchListed(plugin)?.id ?? packageInfo(plugin.source).name;
    }
    function pluginEnabled(plugin: Plugin): boolean {
        if (typeof plugin.enabled === 'boolean') return plugin.enabled;
        const matched = matchListed(plugin);
        return typeof matched?.enabled === 'boolean' ? matched.enabled : true;
    }
    async function togglePlugin(profile: Profile, plugin: Plugin) {
        if (disposed || busy || !!readError || !profile.available || profile.error) return;
        const id = pluginId(plugin);
        const nextEnabled = !pluginEnabled(plugin);
        busy = true; error = '';
        const body = JSON.stringify({
            action: 'toggle',
            id,
            enabled: nextEnabled,
            runtime: profile.runtime,
            profile: profile.profile,
            source: plugin.source,
        });
        try {
            await api('/api/harness-plugins', { method: 'POST', body });
            if (disposed) return;
        } catch (cause) { if (!disposed) error = errorMessage(cause); }
        if (disposed) return;
        try { await read(); }
        catch (cause) { if (!disposed) { readError = errorMessage(cause); } }
        finally {
            if (!disposed) {
                busy = false;
                window.dispatchEvent(new Event(desktopPluginsChanged));
            }
        }
    }
    async function refresh() {
        if (disposed || busy || refreshing) return;
        refreshing = true;
        error = '';
        try { await read(); }
        catch (cause) { if (!disposed) { readError = errorMessage(cause); } }
        finally { if (!disposed) refreshing = false; }
    }
    async function begin() {
        if (disposed || busy || !!readError || !usable) return;
        const firstAvailable = profiles?.find(p => p.available);
        chosen = firstAvailable ? profileKey(firstAvailable) : '';
        draft = ''; error = ''; adding = true;
        await tick(); if (!disposed) field?.focus();
    }
    async function end() {
        adding = false; draft = '';
        await tick(); if (!disposed) addButton?.focus();
    }
    async function change(action:'install'|'remove'|'update', profile:Profile, source:string, id?:string) {
        if (disposed || busy || !!readError || !profile.available || profile.error || !source) return;
        const verb = t($locale,action === 'update' ? 'chatInspector.plugin_bundle_update' : action === 'install' ? 'plugin.install' : 'plugin.remove');
        const accepted = await gate.ask({
            title: verb + ' · ' + source,
            description: [label(profile), host, action === 'update' ? t($locale,'chatInspector.plugin_bundle_reauthorize') : action === 'install' ? t($locale,'plugin.trust') : undefined].filter(Boolean).join(' · '),
            confirmLabel:verb, destructive:action === 'remove',
        });
        if (!accepted || disposed) return;
        const previous = new Set(profile.packages.map(plugin => plugin.source));
        busy = true; error = '';
        try {
            await api('/api/harness-plugins',{method:'POST', body:JSON.stringify({runtime:profile.runtime, profile:profile.profile, action, source, id})});
            if (disposed) return;
            if (action === 'install') adding = false;
        } catch (cause) { if (!disposed) error = errorMessage(cause); }
        if (disposed) return;
        try { await read(); }
        catch (cause) { if (!disposed) { readError = errorMessage(cause); } }
        finally {
            if (!disposed) {
                busy = false;
                window.dispatchEvent(new Event(desktopPluginsChanged));
                if (action === 'remove' && !error) { await tick(); if (!disposed) addButton?.focus(); }
                if (action === 'install' && !adding) {
                    draft = '';
                    await tick();
                    if (!disposed) {
                        const added = Array.from(list?.children ?? []).find(row => row instanceof HTMLElement &&
                            row.dataset.runtime === profile.runtime && row.dataset.profile === profile.profile && !previous.has(row.dataset.source ?? ''));
                        if (added instanceof HTMLElement) (added.querySelector('a') ?? added).focus();
                        else addButton?.focus();
                    }
                }
            }
        }
    }
    const pageLocation = workspacePageLocation();
    const ownedDialog = workspaceDialog();
    let requested = '';
    onMount(() => { void refresh(); return () => { disposed = true; }; });
    $effect(() => {
        const url = pageLocation.read();
        const id = url.searchParams.get('tab') === 'plugins' ? url.searchParams.get('plugin') : null;
        if (!id) { requested = ''; return; }
        if (!pageLocation.active() || busy || refreshing || requested === id) return;
        const match = entries.find(row => row.plugin.id === id);
        if (!match || match.plugin.enabled === false) return;
        requested = id;
        void configure(id);
    });
</script>
<ConfirmationDialog bind:this={gate}/>
<section class="library" aria-label={t($locale,'plugin.title')}>
    <dialog use:ownedDialog bind:this={dialog} aria-labelledby="bundle-title" onclose={() => configuration = undefined} oncancel={e => { if (busy) e.preventDefault(); }}>
        {#if configuration}
            <form onsubmit={e => {e.preventDefault(); void applyConfiguration();}}>
                <h2 id="bundle-title">{t($locale,'chatInspector.plugin_bundle_setup')} · {editing}</h2>
                <div class="targets">
                    {#each configuration.providers as item}<strong>{item.name}</strong><small>{item.endpoint}</small>{/each}
                    {#each configuration.data_sources as item}<strong>{item.name}</strong><small>{item.location}</small>{/each}
                    {#each configuration.mcp_servers ?? [] as item}<strong>MCP · {item.name}</strong><small>{item.target}</small>{/each}
                    {#if configuration.requires.length}<small>{configuration.requires.join(' · ')}</small>{/if}
                </div>
                {#each configuration.settings as f (f.key)}
                    {@const saved = configuration.stored.includes(f.key)}
                    <label class:flag={f.type === 'boolean'}>
                        {f.label || f.key}{f.required ? ' *' : ''}
                        {#if f.type === 'boolean'}
                            <input type="checkbox" checked={configuration.values[f.key] === true} onchange={e => {if(configuration) configuration.values[f.key] = e.currentTarget.checked}}/>
                        {:else if f.type === 'select'}
                            <select required={f.required} bind:value={configuration.values[f.key]}>
                                <option value={undefined}>—</option>
                                {#each f.options ?? [] as option}<option>{option}</option>{/each}
                            </select>
                        {:else}
                            <input type={f.type === 'secret' ? 'password' : 'text'} autocomplete="off" spellcheck="false"
                                placeholder={saved ? t($locale,'chatInspector.plugin_bundle_stored') : ''}
                                required={f.required && !saved} bind:value={configuration.values[f.key]}/>
                        {/if}
                    </label>
                {/each}
                <small>{t($locale,'chatInspector.plugin_bundle_notice')}</small>
                {#if setupError}<div role="alert">{setupError}</div>{/if}
                <div class="form-actions">
                    <button type="button" disabled={busy} onclick={() => dialog.close()}>{t($locale,'shell.cancel')}</button>
                    <button type="submit" class="primary" disabled={busy}>{t($locale,'chatInspector.plugin_bundle_apply')}</button>
                </div>
            </form>
        {/if}
    </dialog>
    <header>
        <h2>{t($locale,adding ? 'plugin.add' : 'plugin.title')}</h2>
        {#if !adding && profiles && !readError && !error && usable && !profileErrors.length}
            <button type="button" class="library-refresh" disabled={busy || refreshing} onclick={refresh}>{t($locale,'plugin.refresh')}</button>
        {/if}
        {#if !adding && usable}
            <button type="button" class="primary add" bind:this={addButton} disabled={busy || !!readError} onclick={begin}><PrototypeIcon name="plus" size={16}/>{t($locale,'plugin.add')}</button>
        {/if}
    </header>
    {#if adding}
        <form onsubmit={e => {e.preventDefault(); if(selected) void change('install',selected,draft.trim());}}>
            <p class="muted" style="margin:0;font-size:13px;line-height:1.5">{t($locale,'plugin.addHint')}</p>
            <label>{t($locale,'plugin.source')}<input bind:this={field} bind:value={draft} placeholder="dsh-ppt · @scope/package · https://github.com/org/plugin · /path/to/plugin" required maxlength="512" disabled={busy} autocapitalize="off" spellcheck="false"/></label>
            <label>{t($locale,'plugin.destination')}<select bind:value={chosen} disabled={busy}>
                {#each profiles ?? [] as profile (profileKey(profile))}<option value={profileKey(profile)} disabled={!profile.available}>{label(profile)}{profile.available ? '' : ' · '+t($locale,'plugin.runtimeMissing')}</option>{/each}
            </select></label>
            <div class="form-actions"><button type="button" disabled={busy} onclick={end}>{t($locale,'shell.cancel')}</button><button class="primary" disabled={busy || !!readError || !selected?.available || !!selected.error || !draft.trim()}>{t($locale, busy ? 'plugin.installing' : 'plugin.install')}</button></div>
        </form>
    {:else}
        {#if entries.length}
            <ul class="collection" bind:this={list} aria-label={t($locale,'plugin.title')}>
                {#each entries as {profile,plugin} (JSON.stringify([profile.runtime, profile.profile, plugin.source]))}
                    {@const info = packageInfo(plugin.source)}
                    {@const enabled = pluginEnabled(plugin)}
                    <li tabindex="-1" data-source={plugin.source} data-runtime={profile.runtime} data-profile={profile.profile}>
                        <div class="resource">
                            {#each plugin.pages as page (page.id)}<a class="page-link" href={desktopPluginPath(page.id)}>{page.title}</a>{/each}
                            {#each plugin.links as link}
                                {@const safeUrl = safeExternalHttpUrl(link.url)}
                                {#if safeUrl}
                                    <a class="site-link" href={safeUrl} target="_blank" rel="noopener noreferrer">{link.title}<small>{linkHost(safeUrl)}</small></a>
                                {:else}
                                    <span class="site-link">{link.title}</span>
                                {/if}
                            {/each}
                            {#if !plugin.pages.length && !plugin.links.length}<strong>{info.name}</strong>{/if}
                            <small class="metadata">{label(profile)}{#if (plugin.pages.length || plugin.links.length) && ![...plugin.pages,...plugin.links].some(page => page.title === info.name)}{' · '}{info.name}{/if}{#if info.version}{' · '}{info.version}{/if}{#if !profile.available}{' · '}{t($locale,'plugin.runtimeMissing')}{/if}</small>
                        </div>
                        <div class="plugin-controls">
                            {#if plugin.configurable && plugin.id}
                                <button class="configure" disabled={busy || !enabled} onclick={() => configure(plugin.id!)}>{t($locale,'chatInspector.plugin_bundle_setup')}</button>
                            {/if}
                            <label class="plugin-toggle">
                                <input type="checkbox" role="switch" aria-label={t($locale, 'plugin.toggle', { name: info.name })} checked={enabled} disabled={busy || !!readError || !profile.available || !!profile.error} onchange={event => {
                                    event.currentTarget.checked = enabled;
                                    void togglePlugin(profile, plugin);
                                }} />
                            </label>
                            <details class="row-actions" use:dismissibleDisclosure>
                                <summary aria-label={t($locale,'plugin.more',{name:plugin.pages[0]?.title ?? plugin.links[0]?.title ?? info.name})}><PrototypeIcon name="more" size={18}/></summary>
                                <div class="menu">
                                    {#if plugin.configurable && plugin.id}
                                        <button type="button" disabled={busy} onclick={event => {
                                            event.currentTarget.closest('details')?.removeAttribute('open');
                                            void change('update',profile,plugin.source,plugin.id);
                                        }}>{t($locale,'chatInspector.plugin_bundle_update')}</button>
                                    {/if}
                                    <button type="button" class="danger" aria-label={`${t($locale,'plugin.remove')}: ${info.name}`} disabled={busy || !!readError || !profile.available || !!profile.error} onclick={event => {
                                    const details = event.currentTarget.closest('details');
                                    if (details) { details.open = false; details.querySelector('summary')?.focus(); }
                                    void change('remove',profile,plugin.source);
                                }}>{t($locale,'plugin.remove')}</button></div>
                            </details>
                        </div>
                    </li>
                {/each}
            </ul>
        {:else if profiles && !error && !readError && !profileErrors.length}
            <p class="empty">
                <PrototypeIcon name="puzzle" size={24} />
                {t($locale,usable ? 'plugin.empty' : 'plugin.noRuntime')}
            </p>
        {/if}
    {/if}
    {#if busy || (refreshing && !profiles)}<p class="feedback" role="status">{t($locale,'plugin.working')}</p>{/if}
    {#if error || readError || profileErrors.length || (profiles && !usable && !adding)}
        <div class="feedback">{#if error || readError || profileErrors.length}<div role="alert">{#if error}<p>{error}</p>{/if}{#if readError}<p>{readError}</p>{/if}{#each profileErrors as profile}<p>{label(profile)} · {profile.error}</p>{/each}</div>{/if}
            <button type="button" disabled={busy || refreshing} onclick={refresh}>{t($locale,'plugin.refresh')}</button>
        </div>
    {/if}
</section>
<style>
    dialog { padding: clamp(16px, 4vw, 24px); width: min(32rem, calc(100vw - 2rem)); margin: auto; overflow-wrap: anywhere; }
    dialog small { color:var(--muted); line-height:1.5; }
    dialog input,dialog select,dialog label { min-width:0; }
    .targets { display: grid; gap: 4px; padding: 12px 16px; border-radius: var(--field-radius); background: var(--glass-track-bg); }
    .targets:empty { display:none; }
    .targets strong:not(:first-child) { margin-top:6px; }
    label.flag { display:flex; align-items:center; justify-content:space-between; }
    label.flag input { width:auto; }

    .library-refresh { margin-inline-start: auto; }
    .library { max-width: none; padding: 0; }
    header,.form-actions,li,.add { display:flex;align-items:center;gap:.6rem; }
    header { flex-wrap: wrap; justify-content: space-between; gap: 12px; margin-bottom: 16px; }
    h2 { margin: 0; font-size: 17px; line-height: 1.4; }
    .library button,.library input:not([role="switch"]),.library select { min-height:44px; }
    .plugin-controls { display: flex; align-items: center; gap: 8px; flex: none; max-width: 100%; margin-inline-start: auto; flex-wrap: wrap; justify-content: flex-end; }
    .plugin-toggle { display:inline-flex;align-items:center;min-height:44px;padding:0; }
    .plugin-toggle input { width:auto;margin:0; }
    .add { white-space:nowrap; }
    .collection { list-style: none; margin: 0; padding: 0 16px; background: var(--surface); border-radius: var(--panel-radius); }
    li { justify-content: space-between; padding: 14px 0; border-bottom: 1px solid var(--row-divider); }
    li:last-child { border-bottom:0; }
    .resource { display: grid; gap: 2px; align-content: center; min-width: 0; overflow-wrap: anywhere; }
    .resource strong,.page-link,.site-link { font-weight:600;line-height:1.4; }
    .resource a { display:flex;align-items:center;flex-wrap:wrap;gap:.4em;min-height:44px;width:fit-content;color:var(--content);text-decoration:underline;text-decoration-color:var(--border);text-underline-offset:.24em; }
    .metadata,.site-link small,.empty,.feedback { color: var(--muted); }
    small { font-size:.83rem;font-weight:400; }
    .row-actions { position:relative;flex:none; }
    .row-actions summary { display:grid;place-items:center;list-style:none;cursor:pointer;width:44px;height:44px;color:var(--muted);border-radius:999px; }
    .row-actions summary::-webkit-details-marker { display:none; }
    .menu { position:absolute;inset-inline-end:0;top:100%;z-index:40;min-width:8.5rem;padding:6px;background:var(--dialog-bg, var(--surface));border:1px solid var(--glass-rim);border-radius:16px;box-shadow:var(--dialog-shadow); }
    li:last-child .menu { top:auto;bottom:100%; }
    .menu button { width:100%;text-align:start;border:0;background:transparent;border-radius:var(--radius-control); }
    .menu button.danger:hover:not(:disabled) { background:var(--danger-hover-bg); }
    @media(hover:hover){.row-actions summary:hover,.resource a:hover { color:var(--accent);background:var(--accent-subtle); }}
    .library :is(a,button,input,select,summary):focus-visible { outline:2px solid var(--accent);outline-offset:2px; }
    form { display:grid;gap:1.25rem;max-width:32rem; }
    label { display:grid;gap:.45rem;font-size:.93rem; }
    .form-actions { justify-content: flex-end; flex-wrap: wrap; }
    .empty,.feedback { margin:.8rem 0; }
    .library .empty { max-width: none; }
    .empty {
        display: grid;
        justify-items: center;
        text-align: center;
        gap: 12px;
        background: var(--surface);
        padding: 40px 20px;
        border-radius: var(--panel-radius);
    }
    dialog form > small { color: var(--content); font-size: 14px; }
    @media (max-width: 580px) {
        .library header button { white-space: normal; }
        .library .resource { flex: 1 1 160px; }
        .library li { flex-wrap: wrap; }
    }
    .feedback p { margin:.5rem 0; }
    .feedback [role="alert"] { color: var(--danger); }
</style>
