<script module lang="ts">
    type Plugin = {
        id?: string; name?: string; version?: string; configurable?: boolean; source: string; enabled?: boolean;
        needs_configuration?: boolean; mcp_paused_for_config?: boolean;
        skills_count?: number; mcp_count?: number; providers_count?: number; pages_count?: number;
        hooks_count?: number; hooks_active?: boolean;
        pages: {id:string; title:string}[]; links: {title:string; url:string}[];
    };
    type ListedPlugin = {id: string; name?: string; version?: string; entry_path?: string; enabled?: boolean};
    type Profile = {runtime:string; profile:string; available:boolean; packages:Plugin[]; error?:string};

    let cachedProfiles: Profile[] | undefined;
    let cachedListedPlugins: ListedPlugin[] = [];
</script>

<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { onMount, tick, type Snippet } from 'svelte';
    import { api as base, ApiError, errorMessage } from '../lib/api';
    import { desktopPluginCatalog, desktopPluginPath, desktopPluginsChanged, localizedPluginPageTitle } from '../lib/desktopPluginPages';
    import { locale, t } from '../lib/i18n';
    import { anchoredPopover } from '../lib/anchoredPopover';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { menuOpener } from '../lib/dismissibleDisclosure';
    import ActionMenu from './ActionMenu.svelte';
    import { safeExternalHttpUrl } from '../lib/safeUrl';
    import { workspacePageApi, workspacePageLocation, workspaceDialog } from '../lib/workspacePageLocation';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import InformationEmpty from './InformationEmpty.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import PageAction from './PageAction.svelte';
    import RefreshButton from './RefreshButton.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';

    const RUNTIME_LABELS: Record<string, string> = {
        nola: 'Nola',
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
        needs_configuration?: boolean; mcp_paused_for_config?: boolean;
        hooks_count?: number; hooks_active?: boolean; hooks_enabled?: boolean; plugin_hooks_enabled?: boolean;
        plugin?:{id?:string; name?:string; version?:string; runtime?:string; enabled?:boolean};
        pages?:{id:string; title:string; render_mode?:string}[];
        skills?:{id:string; name:string; description?:string}[];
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
            const cleanedValues: Record<string, unknown> = { ...values };
            for (const f of configuration.settings) {
                if (f.type === 'select' && !f.required && (!cleanedValues[f.key] || cleanedValues[f.key] === '—')) {
                    delete cleanedValues[f.key];
                }
            }
            await api('/api/plugins/configuration', {method:'POST',body:JSON.stringify({plugin_id:editing,revision,values:cleanedValues})});
            dialog.close();
            window.dispatchEvent(new Event(desktopPluginsChanged));
            window.dispatchEvent(new Event('nola:models-updated'));
            await read();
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
    /** The page draws the action beside its title or tabs. */
    let { place }: { place: (actions: Snippet) => void } = $props();
    let addButton = $state<HTMLElement>();
    let list = $state<HTMLUListElement>();
    const selected = $derived(
        chosen === 'auto'
            ? { runtime: 'auto', profile: '', available: true, packages: [] as Plugin[] }
            : profiles?.find(profile => profileKey(profile) === chosen),
    );
    const entries = $derived(profiles?.flatMap(profile => profile.packages.map(plugin => ({profile,plugin}))) ?? []);
    const usable = $derived(profiles?.some(profile => profile.available));
    const profileErrors = $derived(profiles?.filter(profile => profile.error) ?? []);
    const unused = $derived(!!profiles && !entries.length && !error && !readError && !profileErrors.length);

    function pluginCapabilitiesSummary(plugin: Plugin): string[] {
        const chips: string[] = [];
        if ((plugin.skills_count ?? 0) > 0) chips.push(t($locale, 'plugin.countSkills', { count: plugin.skills_count! }));
        if ((plugin.mcp_count ?? 0) > 0) chips.push(`${plugin.mcp_count} MCP`);
        if ((plugin.hooks_count ?? 0) > 0) chips.push(t($locale, 'plugin.countHooks', { count: plugin.hooks_count! }));
        if ((plugin.pages_count ?? plugin.pages.length) > 0) chips.push(t($locale, 'plugin.countPages', { count: plugin.pages_count ?? plugin.pages.length }));
        return chips;
    }
    function label(profile: Profile) {
        const baseLabel = runtimeLabel(profile.runtime);
        if (profile.runtime === 'nola' || profile.runtime === 'pi' || profile.runtime === 'dsh') return baseLabel;
        const suffix = profile.profile === 'web'
            ? 'Web'
            : profile.profile === 'terminal'
              ? t($locale, 'plugin.terminal')
              : profile.profile;
        return suffix ? `${baseLabel} · ${suffix}` : baseLabel;
    }
    /** The page list has the names in every language. */
    const pageTitle = (page: { id: string; title: string }) =>
        localizedPluginPageTitle($desktopPluginCatalog.pages.find(item => item.id === page.id) ?? page, $locale);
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
                window.dispatchEvent(new Event('nola:models-updated'));
            }
        }
    }
    /** `quiet` keeps the message about the user's last action. */
    async function refresh(quiet: unknown = false) {
        if (disposed || busy || refreshing) return;
        refreshing = true;
        if (quiet !== true) error = '';
        try { await read(); }
        catch (cause) { if (!disposed) { readError = errorMessage(cause); } }
        finally { if (!disposed) refreshing = false; }
    }
    onCoreChange(['capabilities'], () => refresh(true), () => busy || refreshing || adding);
    async function begin() {
        if (disposed || busy || !!readError || !usable) return;
        chosen = 'auto';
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
                window.dispatchEvent(new Event('nola:models-updated'));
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
    onMount(() => { place(addAction); void refresh(); return () => { disposed = true; }; });
    $effect(() => {
        const url = pageLocation.read();
        const id = url.searchParams.get('tab') === 'plugins' ? url.searchParams.get('plugin') : null;
        if (!id) { requested = ''; return; }
        if (!pageLocation.active() || busy || refreshing || requested === id) return;
        const match = entries.find(row => row.plugin.id === id);
        if (!match) return;
        requested = id;
        void configure(id);
    });
</script>
<ConfirmationDialog bind:this={gate}/>
{#snippet addAction()}{#if !unused}{@render addHere()}{/if}{/snippet}
{#snippet addHere()}
    {#if !adding && usable}<PageAction primary labelled={unused} label={t($locale,'plugin.add')} disabled={busy || !!readError} onclick={begin} bind:element={addButton} />{/if}
{/snippet}
<section class="library" aria-label={t($locale,'plugin.title')}>
    <dialog class="form-dialog" use:ownedDialog use:dialogBackdropDismiss={() => { if (!busy) dialog.close(); }} bind:this={dialog} aria-labelledby="bundle-title" onclose={() => configuration = undefined} oncancel={e => { if (busy) e.preventDefault(); }}>
        {#if configuration}
            {@const hasEditable = configuration.settings.length > 0 || configuration.providers.length > 0 || configuration.data_sources.length > 0}
            <form onsubmit={e => {e.preventDefault(); if (hasEditable) void applyConfiguration(); else dialog.close();}}>
                <h2 id="bundle-title" class="dialog-head">{configuration.plugin?.name || editing}{#if configuration.plugin?.version}<small style="margin-inline-start:8px;font-weight:400">v{configuration.plugin.version}</small>{/if}</h2>
                <div class="dialog-body">
                {#if configuration.pages?.length}
                    <div class="targets">
                        {#each configuration.pages as page (page.id)}
                            <a class="page-link" href={desktopPluginPath(page.id)} onclick={() => dialog.close()}>{pageTitle(page)} →</a>
                        {/each}
                    </div>
                {/if}
                {#if configuration.skills?.length}
                    <div class="targets">
                        {#each configuration.skills as skill (skill.id)}
                            <strong>{skill.name}</strong>{#if skill.description}<small>{skill.description}</small>{/if}
                        {/each}
                    </div>
                {/if}
                {#if configuration.mcp_paused_for_config}
                    <div class="plugin-setup-alert" role="status">{t($locale, 'plugin.mcpPaused')}</div>
                {/if}
                <div class="targets">
                    {#each configuration.providers as item}<strong>{item.name}</strong><small>{item.endpoint}</small>{/each}
                    {#each configuration.data_sources as item}<strong>{item.name}</strong><small><bdi>{item.location}</bdi></small>{/each}
                    {#each configuration.mcp_servers ?? [] as item}<strong>MCP · {item.name}</strong><small>{item.target}</small>{/each}
                    {#if (configuration.hooks_count ?? 0) > 0}
                        <strong>{t($locale, 'plugin.countHooks', { count: configuration.hooks_count ?? 0 })}</strong>
                        <small>{configuration.hooks_active ? t($locale, 'plugin.hooksActive') : t($locale, 'plugin.hooksInactive')}</small>
                    {/if}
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
                {#if hasEditable}
                    <small>{t($locale,'chatInspector.plugin_bundle_notice')}</small>
                {/if}
                </div>
                <div class="dialog-foot">{#if setupError}<div class="error" role="alert">{setupError}</div>{/if}
                <div class="actions">
                    <button type="button" disabled={busy} onclick={() => dialog.close()}>{t($locale, hasEditable ? 'shell.cancel' : 'credential.close')}</button>
                    {#if hasEditable}
                        <button type="submit" class="primary" disabled={busy}>{t($locale,'chatInspector.plugin_bundle_apply')}</button>
                    {/if}
                </div></div>
            </form>
        {/if}
    </dialog>
    <header>
        <h2>{t($locale,adding ? 'plugin.add' : 'plugin.title')}</h2>
        {#if !adding && profiles && !readError && !error && usable && !profileErrors.length}
            <RefreshButton disabled={busy} loading={refreshing} label={t($locale,'plugin.refresh')} {refresh} />
        {/if}
    </header>
    {#if adding}
        <form onsubmit={e => {e.preventDefault(); if(selected) void change('install',selected,draft.trim());}}>
            <p class="muted" style="margin:0;font-size:var(--text-detail);line-height:1.5">{t($locale,'plugin.addHint')}</p>
            <label>{t($locale,'plugin.source')}<input bind:this={field} bind:value={draft} placeholder="@scope/plugin · https://github.com/org/plugin · /path/to/plugin" required maxlength="512" disabled={busy} autocapitalize="off" spellcheck="false"/></label>
            <label>{t($locale,'plugin.destination')}<select bind:value={chosen} disabled={busy}>
                <option value="auto">{t($locale, 'plugin.autoDetect')}</option>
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
                            <button type="button" class="plugin-title-btn" disabled={busy} onclick={() => configure(pluginId(plugin))}>
                                <strong>{plugin.name || info.name}</strong>
                            </button>
                            <small class="metadata">{label(profile)}{#if plugin.version || info.version}{' · v'}{plugin.version || info.version}{/if}{#if !profile.available}{' · '}{t($locale,'plugin.runtimeMissing')}{/if}</small>
                            {#if (enabled && (plugin.mcp_paused_for_config || plugin.needs_configuration)) || pluginCapabilitiesSummary(plugin).length > 0}
                                <div class="plugin-badges">
                                    {#if enabled && plugin.mcp_paused_for_config}
                                        <span class="plugin-badge is-warning">{t($locale, 'plugin.mcpPaused')}</span>
                                    {:else if enabled && plugin.needs_configuration}
                                        <span class="plugin-badge is-warning">{t($locale, 'plugin.setupRequired')}</span>
                                    {/if}
                                    {#each pluginCapabilitiesSummary(plugin) as chip (chip)}
                                        <span class="plugin-badge">{chip}</span>
                                    {/each}
                                </div>
                            {/if}
                            {#if (enabled && plugin.pages.length > 1) || plugin.links.length}
                                <div class="plugin-links">
                                    {#if enabled && plugin.pages.length > 1}{#each plugin.pages as page (page.id)}<a href={desktopPluginPath(page.id)}>{pageTitle(page)}</a>{/each}{/if}
                                    {#each plugin.links as link}
                                        {@const safeUrl = safeExternalHttpUrl(link.url)}
                                        {#if safeUrl}<a href={safeUrl} target="_blank" rel="noopener noreferrer">{link.title}<small>{linkHost(safeUrl)}</small></a>
                                        {:else}<span>{link.title}</span>{/if}
                                    {/each}
                                </div>
                            {/if}
                        </div>
                        <div class="plugin-controls">
                            {#if plugin.pages.length === 1 && enabled}
                                <a class="button" href={desktopPluginPath(plugin.pages[0].id)} title={pageTitle(plugin.pages[0])}>{t($locale, 'plugin.openPage')}</a>
                            {/if}
                            <button class="configure" disabled={busy} onclick={() => configure(pluginId(plugin))}>{plugin.configurable ? t($locale,'chatInspector.plugin_bundle_setup') : t($locale, 'plugin.details')}</button>
                            <label class="plugin-toggle">
                                <input type="checkbox" role="switch" aria-label={t($locale, 'plugin.toggle', { name: info.name })} checked={enabled} disabled={busy || !!readError || !profile.available || !!profile.error} onchange={event => {
                                    event.currentTarget.checked = enabled;
                                    void togglePlugin(profile, plugin);
                                }} />
                            </label>
                            <ActionMenu label={t($locale,'plugin.more',{name:plugin.name || info.name})}>
                                {#if plugin.configurable && plugin.id}
                                    <button type="button" disabled={busy} onclick={event => { menuOpener(event.currentTarget); void change('update',profile,plugin.source,plugin.id); }}>{t($locale,'chatInspector.plugin_bundle_update')}</button>
                                {/if}
                                <button type="button" class="danger" aria-label={`${t($locale,'plugin.remove')}: ${info.name}`} disabled={busy || !!readError || !profile.available || !!profile.error}
                                    onclick={event => { menuOpener(event.currentTarget).focus(); void change('remove',profile,pluginId(plugin),plugin.id); }}>{t($locale,'plugin.remove')}</button>
                            </ActionMenu>
                        </div>
                    </li>
                {/each}
            </ul>
        {:else if unused}
            <InformationEmpty icon={conceptIcons.capabilities} title={t($locale,usable ? 'plugin.empty' : 'plugin.noRuntime')}>
                {@render addHere()}
            </InformationEmpty>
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
    dialog { max-width: 32rem; }
    dialog small { color:var(--muted); line-height:1.5; }
    dialog input,dialog select,dialog label { min-width:0; }
    .targets { display: grid; gap: 4px; padding: 12px 16px; border-radius: var(--field-radius); background: var(--glass-track-bg); }
    .targets:empty { display:none; }
    .targets strong:not(:first-child) { margin-top:6px; }
    label.flag { display:flex; align-items:center; justify-content:space-between; }
    label.flag input { width:auto; }

    .library { max-width: none; padding: 0; }
    header,.form-actions,li { display:flex;align-items:center;gap:.6rem; }
    header { flex-wrap: wrap; justify-content: space-between; gap: 12px; margin-bottom: 16px; }
    h2 { margin: 0; font-size: var(--text-dialog); line-height: 1.4; }
    .library :is(button,.button,input:not([role="switch"]),select) { min-height:var(--control-hit-size); }
    .plugin-controls { display: flex; align-items: center; gap: 8px; flex: none; max-width: 100%; margin-inline-start: auto; flex-wrap: wrap; justify-content: flex-end; }
    .plugin-toggle { display:inline-flex;align-items:center;min-height:44px;padding:0; }
    .plugin-toggle input { width:auto;margin:0; }
    .collection { list-style: none; margin: 0; padding: 0 16px; background: var(--surface); border-radius: var(--panel-radius); }
    li { justify-content: space-between; padding: 14px 0; border-bottom: 1px solid var(--row-divider); }
    li:last-child { border-bottom:0; }
    .resource { display: grid; gap: 2px; align-content: center; min-width: 0; overflow-wrap: anywhere; }
    .resource strong,.page-link { font-weight:600;line-height:1.4; }
    .library .plugin-title-btn { display:inline-flex; align-items:center; width:fit-content; min-height:0; padding:2px 0; border:0; background:transparent; color:var(--content); text-align:start; cursor:pointer; }
    .plugin-title-btn:hover { color:var(--accent); text-decoration:underline; text-underline-offset:.24em; }
    .plugin-links { display:flex; flex-wrap:wrap; gap:0 18px; }
    .resource a { display:flex;align-items:center;flex-wrap:wrap;gap:.4em;min-height:44px;width:fit-content;color:var(--content);text-decoration:underline;text-decoration-color:var(--border);text-underline-offset:.24em; }
    .metadata,.plugin-links small,.feedback { color: var(--muted); }
    .plugin-badges { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 4px; }
    .plugin-badge {
        display: inline-flex; align-items: center; padding: 2px 8px; border-radius: 999px;
        font-size: var(--text-caption); font-weight: 500; line-height: 1.4;
        background: var(--glass-track-bg); color: var(--content); border: 1px solid var(--row-divider);
    }
    .plugin-badge.is-warning {
        background: color-mix(in srgb, var(--warning, #d97706) 14%, transparent);
        color: var(--warning, #b45309);
        border-color: color-mix(in srgb, var(--warning, #d97706) 40%, transparent);
        font-weight: 600;
    }
    .plugin-setup-alert {
        padding: 10px 14px; border-radius: var(--field-radius);
        background: color-mix(in srgb, var(--warning, #d97706) 14%, transparent);
        color: var(--warning, #b45309);
        border: 1px solid color-mix(in srgb, var(--warning, #d97706) 38%, transparent);
        font-size: var(--text-detail); font-weight: 600;
    }
    :global(:root[data-appearance='dark']) .plugin-badge.is-warning,
    :global(:root[data-appearance='dark']) .plugin-setup-alert { color: #fbbf24; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .plugin-badge.is-warning,
        :global(:root:not([data-appearance='light'])) .plugin-setup-alert { color: #fbbf24; }
    }
    small { font-size:.83rem;font-weight:400; }
    @media(hover:hover){.resource a:hover { color:var(--accent);background:var(--accent-subtle); }}
    .library :is(a,button):focus-visible { outline:2px solid var(--accent);outline-offset:2px; }
    form { display:grid;gap:1.25rem;max-width:32rem; }
    label { display:grid;gap:.45rem;font-size:.93rem; }
    .form-actions { justify-content: flex-end; flex-wrap: wrap; }
    .feedback { margin:.8rem 0; }
    .dialog-body > small { color: var(--content); font-size: var(--text-panel); }
    @media (max-width: 580px) {
        .library .resource { flex: 1 1 160px; }
        .library li { flex-wrap: wrap; }
    }
    .feedback p { margin:.5rem 0; }
    .feedback [role="alert"] { color: var(--danger); }
</style>
