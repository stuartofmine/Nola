<script module lang="ts">
    type DriverKind = 'http' | 'shell' | 'quick_js' | 'sqlite';

    interface CustomToolDef {
        id: string;
        name: string;
        display_name: string;
        description: string;
        parameters_schema: Record<string, unknown>;
        driver: Record<string, unknown> & { kind: DriverKind };
        read_only: boolean;
        domain: string;
        enabled: boolean;
        has_secret: boolean;
        tags: string[];
    }

    interface ToolsetDef {
        id: string;
        name: string;
        description: string;
        icon: string;
        builtin_preset: boolean;
        builtin_tools: string[];
        mcp_servers: string[];
        custom_tool_ids: string[];
        excluded_tools: string[];
        activation_mode: 'always_active' | 'on_demand';
        read_only_only: boolean;
        enabled: boolean;
    }

    let cachedTools: CustomToolDef[] = [];
    let cachedToolsets: ToolsetDef[] = [];
    let cachedBuiltinCatalog: string[] = [];
    let cachedServers: string[] = [];
    let cachedLoaded = false;
</script>

<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { onMount, tick } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { desktopPluginsChanged } from '../lib/desktopPluginPages';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    import { locale, localizedToolName, t } from '../lib/i18n';
    import { copyTextToClipboard } from '../lib/clipboard';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';

    const api = workspacePageApi(unscopedApi);
    let confirmation: ConfirmationHandle;

    let tools = $state<CustomToolDef[]>(cachedTools);
    let toolsets = $state<ToolsetDef[]>(cachedToolsets);
    let loaded = $state(cachedLoaded);
    let loading = $state(false);
    let busy = $state(false);
    let error = $state('');
    let notice = $state('');

    // New / Edit Custom Tool Form
    let showToolForm = $state(false);
    let editingTool = $state<CustomToolDef | null>(null);
    let toolEditorEl = $state<HTMLFormElement>();
    function newToolDraft() {
        return {
            toolName: '',
            toolDisplayName: '',
            toolDescription: '',
            driverKind: 'http' as DriverKind,
            toolReadOnly: true,
            toolSecret: '',
            paramsSchemaText: '{\n  "type": "object",\n  "properties": {\n    "query": { "type": "string" }\n  },\n  "required": ["query"]\n}',
            httpMethod: 'GET',
            httpUrl: 'https://api.example.com/v1/items?q={{query}}',
            httpAuthHeader: 'Authorization',
            httpBody: '',
            shellCmd: 'printf "%s" {{query}}',
            jsScript: 'return { echoed: ARGS.query ?? null };',
            sqlitePath: 'data.sqlite',
            sqliteSql: 'SELECT * FROM items WHERE name = ?1 LIMIT 20',
            sqliteParams: 'query',
        };
    }
    let toolDraft = $state(newToolDraft());

    function setToolForm(open: boolean) {
        editingTool = null;
        toolDraft = newToolDraft();
        showToolForm = open;
        error = '';
    }

    async function openToolEditor(tool: CustomToolDef) {
        const d = tool.driver as Record<string, unknown>;
        editingTool = tool;
        toolDraft = {
            ...newToolDraft(),
            toolName: tool.name,
            toolDisplayName: tool.display_name || tool.name,
            toolDescription: tool.description || '',
            driverKind: tool.driver.kind,
            toolReadOnly: tool.read_only,
            toolSecret: '',
            paramsSchemaText: JSON.stringify(tool.parameters_schema ?? { type: 'object', properties: {} }, null, 2),
            httpMethod: typeof d.method === 'string' ? d.method : 'GET',
            httpUrl: typeof d.url_template === 'string' ? d.url_template : 'https://',
            httpAuthHeader: typeof d.auth_header === 'string' ? d.auth_header : '',
            httpBody: typeof d.body_template === 'string' ? d.body_template : '',
            shellCmd: typeof d.command_template === 'string' ? d.command_template : '',
            jsScript: typeof d.script === 'string' ? d.script : 'return { ok: true, input: ARGS };',
            sqlitePath: typeof d.db_path === 'string' ? d.db_path : 'data.sqlite',
            sqliteSql: typeof d.query_template === 'string' ? d.query_template : 'SELECT 1',
            sqliteParams: Array.isArray(d.param_order) ? d.param_order.map(String).join(', ') : '',
        };
        showToolForm = true;
        error = '';
        await tick();
        toolEditorEl?.scrollIntoView({ block: 'nearest' });
        toolEditorEl?.querySelector('input')?.focus();
    }

    // New Toolset Form
    let showToolsetForm = $state(false);
    let tsName = $state('');
    let tsDesc = $state('');
    let editingSet = $state<ToolsetDef>();
    const missingSet = $derived(editingSet && !toolsets.some(set => set.id === editingSet?.id));
    let builtinCatalog = $state<string[]>(cachedBuiltinCatalog);
    let servers = $state<string[]>(cachedServers);
    let selectedServers = $state<string[]>([]);
    let tsBuiltins = $state<string[]>([]);
    let tsExcluded = $state('');
    let tsSelectedCustomIds = $state<string[]>([]);
    let tsActivation = $state<'always_active' | 'on_demand'>('on_demand');
    let tsReadOnlyOnly = $state(false);
    let query = $state('');
    let editor = $state<HTMLFormElement>();
    const matchingTools = $derived([...new Set([...tsBuiltins, ...builtinCatalog])].filter(id =>
        (id + ' ' + localizedToolName($locale, id)).toLowerCase().includes(query.trim().toLowerCase())));

    // Import Toolset JSON & Dry-Run Test Panel
    let showImportForm = $state(false);
    let importJsonText = $state('');
    let testingToolId = $state<string | null>(null);
    let testArgsText = $state('{"query": "demo"}');
    let testResult = $state<{ ok: boolean; display: string; output: unknown } | null>(null);

    const toggleId = (list: string[], id: string) => (list.includes(id) ? list.filter(x => x !== id) : [...list, id]);

    function localizedPreset(ts: ToolsetDef, field: 'name' | 'desc'): string {
        const fallback = field === 'name' ? ts.name : ts.description;
        if (!ts.builtin_preset) return fallback;
        const key = `customTools.${ts.id}_${field}`;
        const val = t($locale, key);
        return val !== key ? val : fallback;
    }

    async function runBusy(fn: () => Promise<void>, opts?: { clearNotice?: boolean; onError?: (cause: unknown) => boolean | Promise<boolean> }) {
        busy = true;
        error = '';
        if (opts?.clearNotice) notice = '';
        try {
            await fn();
        } catch (cause) {
            if (!(await opts?.onError?.(cause))) error = errorMessage(cause);
        } finally {
            busy = false;
        }
    }

    async function openToolset(set?: ToolsetDef, duplicate = false) {
        editingSet = duplicate ? undefined : set;
        tsName = set ? localizedPreset(set, 'name') + (duplicate ? ' · ' + t($locale, 'customTools.duplicate') : '') : '';
        tsDesc = set ? localizedPreset(set, 'desc') : '';
        tsBuiltins = [...(set?.builtin_tools ?? [])];
        tsSelectedCustomIds = [...(set?.custom_tool_ids ?? [])];
        selectedServers = [...(set?.mcp_servers ?? [])];
        tsReadOnlyOnly = set?.read_only_only ?? false;
        tsActivation = set?.activation_mode ?? 'on_demand';
        tsExcluded = set?.excluded_tools.join(', ') ?? '';
        query = '';
        showImportForm = false;
        showToolsetForm = true;
        await tick();
        editor?.scrollIntoView({ block: 'nearest' });
        editor?.querySelector('input')?.focus();
    }

    // A refresh nobody asked for keeps the message about the user's last action.
    let readFailed = false;
    async function loadAll(quiet = false) {
        loading = true;
        if (!quiet || readFailed) error = '';
        readFailed = false;
        try {
            const [toolsRes, setsRes] = await Promise.all([
                api<{ tools?: CustomToolDef[] }>('/api/tools/custom'),
                api<{ toolsets?: ToolsetDef[]; builtin_tools?: string[]; mcp_servers?: string[] }>('/api/toolsets'),
            ]);
            builtinCatalog = setsRes.builtin_tools ?? [];
            servers = setsRes.mcp_servers ?? [];
            tools = Array.isArray(toolsRes.tools) ? toolsRes.tools : [];
            toolsets = Array.isArray(setsRes.toolsets) ? setsRes.toolsets : [];
            loaded = true;
            cachedBuiltinCatalog = builtinCatalog;
            cachedServers = servers;
            cachedTools = tools;
            cachedToolsets = toolsets;
            cachedLoaded = true;
        } catch (cause) {
            readFailed = true;
            error = errorMessage(cause);
        } finally {
            loading = false;
        }
    }

    onCoreChange(['capabilities'], () => loadAll(true), () => loading || busy);

    function buildDriverPayload(): Record<string, unknown> {
        if (toolDraft.driverKind === 'http') {
            return {
                kind: 'http', method: toolDraft.httpMethod, url_template: toolDraft.httpUrl.trim(), headers: {},
                body_template: toolDraft.httpBody.trim() || null, auth_header: toolDraft.httpAuthHeader.trim() || null,
                auth_prefix: 'Bearer ', timeout_secs: 30,
            };
        }
        if (toolDraft.driverKind === 'shell') {
            return { kind: 'shell', command_template: toolDraft.shellCmd.trim(), timeout_secs: 30, expected_duration_secs: 15 };
        }
        if (toolDraft.driverKind === 'quick_js') {
            return { kind: 'quick_js', script: toolDraft.jsScript, timeout_secs: 5 };
        }
        return {
            kind: 'sqlite', db_path: toolDraft.sqlitePath.trim(), query_template: toolDraft.sqliteSql.trim(),
            param_order: toolDraft.sqliteParams.split(',').map(s => s.trim()).filter(Boolean), max_rows: 100,
        };
    }

    async function createCustomTool(event: SubmitEvent) {
        event.preventDefault();
        if (busy) return;
        await runBusy(async () => {
            const parsedSchema: Record<string, unknown> = toolDraft.paramsSchemaText.trim()
                ? JSON.parse(toolDraft.paramsSchemaText) : { type: 'object', properties: {} };
            const domain = toolDraft.driverKind === 'http' ? 'network' : toolDraft.driverKind === 'shell' ? 'process' : 'data';
            const payload: Record<string, unknown> = {
                name: toolDraft.toolName.trim(),
                display_name: toolDraft.toolDisplayName.trim() || toolDraft.toolName.trim(),
                description: toolDraft.toolDescription.trim(),
                parameters_schema: parsedSchema,
                driver: buildDriverPayload(),
                read_only: toolDraft.toolReadOnly,
                domain,
                enabled: editingTool ? editingTool.enabled : true,
                ...(toolDraft.toolSecret.trim() ? { secret: toolDraft.toolSecret.trim() } : {}),
            };
            if (editingTool) {
                await api(`/api/tools/custom/${encodeURIComponent(editingTool.id)}`, { method: 'PATCH', body: JSON.stringify(payload) });
            } else {
                await api('/api/tools/custom', { method: 'POST', body: JSON.stringify(payload) });
            }
            setToolForm(false);
            await loadAll();
        }, { clearNotice: true });
    }

    async function toggleCustomTool(tool: CustomToolDef) {
        await runBusy(async () => {
            await api(`/api/tools/custom/${encodeURIComponent(tool.id)}`, { method: 'PATCH', body: JSON.stringify({ enabled: !tool.enabled }) });
            await loadAll();
        });
    }

    async function removeCustomTool(id: string) {
        const target = tools.find(item => item.id === id);
        if (!(await confirmation.ask({
            title: t($locale, 'customTools.deleteToolTitle'),
            description: t($locale, 'customTools.deleteToolBody', { name: target?.display_name || target?.name || id }),
            confirmLabel: t($locale, 'customTools.delete'),
            destructive: true,
        }))) return;
        await runBusy(async () => {
            await api(`/api/tools/custom/${encodeURIComponent(id)}`, { method: 'DELETE' });
            if (testingToolId === id) { testingToolId = null; testResult = null; }
            await loadAll();
        });
    }

    async function runToolTest(id: string) {
        if (busy || testingToolId !== id) return;
        testResult = null;
        await runBusy(async () => {
            const parsedArgs = testArgsText.trim() ? JSON.parse(testArgsText) : {};
            const res = await api<{ ok: boolean; display: string; output: unknown }>(
                `/api/tools/custom/${encodeURIComponent(id)}/test`,
                { method: 'POST', body: JSON.stringify({ arguments: parsedArgs }) },
            );
            if (testingToolId === id) testResult = res;
        });
    }

    async function createToolset(event: SubmitEvent) {
        event.preventDefault();
        if (busy || missingSet) return;
        await runBusy(async () => {
            await api(editingSet ? '/api/toolsets/' + encodeURIComponent(editingSet.id) : '/api/toolsets', {
                method: editingSet ? 'PATCH' : 'POST',
                body: JSON.stringify({
                    name: tsName.trim(),
                    description: tsDesc.trim(),
                    builtin_tools: tsBuiltins,
                    mcp_servers: selectedServers,
                    excluded_tools: tsExcluded.split(',').map(s => s.trim()).filter(Boolean),
                    custom_tool_ids: tsSelectedCustomIds,
                    activation_mode: tsActivation,
                    read_only_only: tsReadOnlyOnly,
                    enabled: editingSet?.enabled ?? true,
                }),
            });
            showToolsetForm = false;
            tsName = tsDesc = '';
            tsSelectedCustomIds = [];
            await loadAll();
        }, {
            onError: async cause => {
                if (editingSet && cause instanceof ApiError && cause.status === 404) {
                    toolsets = toolsets.filter(set => set.id !== editingSet?.id);
                    await tick();
                    editor?.querySelector('.ct-form-actions')?.scrollIntoView({ block: 'nearest' });
                    return true;
                }
                return false;
            },
        });
    }

    async function removeToolset(id: string) {
        const target = toolsets.find(item => item.id === id);
        if (!(await confirmation.ask({
            title: t($locale, 'customTools.deleteToolsetTitle'),
            description: t($locale, 'customTools.deleteToolsetBody', { name: target ? localizedPreset(target, 'name') : id }),
            confirmLabel: t($locale, 'customTools.delete'),
            destructive: true,
        }))) return;
        await runBusy(async () => {
            await api(`/api/toolsets/${encodeURIComponent(id)}`, { method: 'DELETE' });
            await loadAll();
        });
    }

    async function exportToolset(id: string) {
        error = notice = '';
        try {
            const res = await api<{ bundle: unknown }>(`/api/toolsets/${encodeURIComponent(id)}/export`);
            if (!(await copyTextToClipboard(JSON.stringify(res.bundle, null, 2)))) {
                error = t($locale, 'diagnostics.copyFailed');
                return;
            }
            notice = t($locale, 'customTools.exportedToast');
        } catch (cause) {
            error = errorMessage(cause);
        }
    }

    async function importToolset(event: SubmitEvent) {
        event.preventDefault();
        await runBusy(async () => {
            await api('/api/toolsets/import', { method: 'POST', body: JSON.stringify(JSON.parse(importJsonText)) });
            showImportForm = false;
            importJsonText = '';
            await loadAll();
        });
    }

    onMount(() => {
        void loadAll();
        const handlePluginsChanged = () => { void loadAll(); };
        window.addEventListener(desktopPluginsChanged, handlePluginsChanged);
        return () => window.removeEventListener(desktopPluginsChanged, handlePluginsChanged);
    });
</script>

<ConfirmationDialog bind:this={confirmation} />
<div class="ct-root">
    {#if error}
        <div class="ct-alert error" role="alert">{error}</div>
    {/if}
    {#if notice}
        <div class="ct-alert ok" role="status">{notice}</div>
    {/if}

    <!-- Toolsets Section -->
    <section class="ct-section">
        <div class="ct-head">
            <div>
                <h2>{t($locale, 'customTools.toolsetsHeading')}</h2>
                <p class="ct-sub">{t($locale, 'customTools.toolsetsSubtitle')}</p>
            </div>
            <div class="ct-head-actions">
                <button type="button" class="ct-btn" onclick={() => (showImportForm = !showImportForm)}>
                    {t($locale, 'customTools.importJson')}
                </button>
                <button type="button" class="ct-btn primary" onclick={() => openToolset()} disabled={busy || showToolsetForm}>
                    {t($locale, 'customTools.newToolset')}
                </button>
            </div>
        </div>

        {#if showImportForm}
            <form class="ct-form" onsubmit={importToolset}>
                <textarea rows="5" bind:value={importJsonText} placeholder={'{"schema_version": 1, "toolset": {...}, "custom_tools": [...]}'}></textarea>
                <div class="ct-form-actions">
                    <button type="button" class="ct-btn" onclick={() => (showImportForm = false)}>{t($locale, 'customTools.cancel')}</button>
                    <button type="submit" class="ct-btn primary" disabled={busy || !importJsonText.trim()}>{t($locale, 'customTools.importJson')}</button>
                </div>
            </form>
        {/if}

        {#if showToolsetForm}
            <form class="ct-form" bind:this={editor} onsubmit={createToolset}>
                <strong>{t($locale, editingSet ? 'customTools.edit' : 'customTools.newToolset')}</strong>
                <div class="ct-grid">
                    <label>{t($locale, 'customTools.toolsetNameLabel')}<input type="text" required bind:value={tsName} /></label>
                    <label>{t($locale, 'customTools.activationLabel')}
                        <select bind:value={tsActivation}>
                            <option value="on_demand">{t($locale, 'customTools.onDemand')}</option>
                            <option value="always_active">{t($locale, 'customTools.alwaysActive')}</option>
                        </select>
                    </label>
                </div>
                <label>{t($locale, 'customTools.descriptionLabel')}<input type="text" bind:value={tsDesc} /></label>
                <label>{t($locale, 'customTools.countBuiltins')} · {tsBuiltins.length}
                    <input type="search" placeholder={t($locale, 'customTools.search')} bind:value={query} />
                </label>
                <div class="ct-chip-group tool-catalog">
                    {#each matchingTools as id (id)}
                        <button type="button" class="ct-chip" class:selected={tsBuiltins.includes(id)}
                            title={id} aria-pressed={tsBuiltins.includes(id)}
                            onclick={() => (tsBuiltins = toggleId(tsBuiltins, id))}>
                            {localizedToolName($locale, id)}
                        </button>
                    {/each}
                </div>
                {#if servers.length || selectedServers.length}
                    <strong>{t($locale, 'customTools.countMcp')}</strong>
                    <div class="ct-chip-group">
                        {#each [...new Set([...servers, ...selectedServers])] as id (id)}
                            <button type="button" class="ct-chip" class:selected={selectedServers.includes(id)}
                                aria-pressed={selectedServers.includes(id)}
                                onclick={() => (selectedServers = toggleId(selectedServers, id))}>{id}</button>
                        {/each}
                    </div>
                {/if}
                <details>
                    <summary class="disclosure-toggle">{t($locale, 'customTools.excluded')} · {tsExcluded.split(',').filter(s => s.trim()).length}</summary>
                    <label>{t($locale, 'customTools.excludedToolsLabel')}<input type="text" bind:value={tsExcluded} /></label>
                </details>
                {#if tools.length > 0}
                    <strong>{t($locale, 'customTools.countCustom')}</strong>
                    <div class="ct-chip-group">
                        {#each tools as tool (tool.id)}
                            <button type="button" class="ct-chip" class:selected={tsSelectedCustomIds.includes(tool.id)}
                                onclick={() => (tsSelectedCustomIds = toggleId(tsSelectedCustomIds, tool.id))}>
                                {tool.display_name || tool.name}
                            </button>
                        {/each}
                    </div>
                {/if}
                <label class="ct-check">
                    <input type="checkbox" bind:checked={tsReadOnlyOnly} />
                    <span>{t($locale, 'customTools.readOnlyOnlyLabel')}</span>
                </label>
                {#if missingSet}
                    <div class="ct-alert error" role="alert">{t($locale, 'customTools.missingSet')}</div>
                {/if}
                <div class="ct-form-actions">
                    <button type="button" class="ct-btn" disabled={busy} onclick={() => (showToolsetForm = false)}>{t($locale, 'customTools.cancel')}</button>
                    {#if missingSet}
                        <button type="button" class="ct-btn primary" onclick={() => (editingSet = undefined)}>
                            {t($locale, 'customTools.newToolset')}
                        </button>
                    {:else}
                        <button type="submit" class="ct-btn primary" disabled={busy || !tsName.trim()}>{t($locale, 'customTools.save')}</button>
                    {/if}
                </div>
            </form>
        {/if}

        <div class="ct-cards">
            {#each toolsets as ts (ts.id)}
                {@const tsLabel = localizedPreset(ts, 'name')}
                {@const tsDescription = localizedPreset(ts, 'desc')}
                <article class="ct-card">
                    <div class="ct-card-top">
                        <strong>{tsLabel}</strong>
                        <div class="ct-badges">
                            {#if ts.builtin_preset}<span class="ct-badge">{t($locale, 'customTools.preset')}</span>{/if}
                            <span class="ct-badge">{t($locale, ts.activation_mode === 'always_active' ? 'customTools.alwaysActive' : 'customTools.onDemand')}</span>
                            {#if ts.read_only_only}<span class="ct-badge safe">{t($locale, 'customTools.readOnly')}</span>{/if}
                        </div>
                    </div>
                    {#if tsDescription}<p class="ct-desc">{tsDescription}</p>{/if}
                    <div class="ct-meta">
                        <span>{t($locale, 'customTools.countBuiltins')}: {ts.builtin_tools.length}</span>
                        <span>{t($locale, 'customTools.countCustom')}: {ts.custom_tool_ids.length}</span>
                        <span>{t($locale, 'customTools.countMcp')}: {ts.mcp_servers.length}</span>
                    </div>
                    <div class="ct-card-actions">
                        {#if !ts.builtin_preset}
                            <button type="button" class="ct-btn small" disabled={busy || showToolsetForm} onclick={() => openToolset(ts)}>{t($locale, 'customTools.edit')}</button>
                        {/if}
                        <button type="button" class="ct-btn small" disabled={busy || showToolsetForm} onclick={() => openToolset(ts, true)}>{t($locale, 'customTools.duplicate')}</button>
                        <button type="button" class="ct-btn small" onclick={() => exportToolset(ts.id)}>{t($locale, 'customTools.exportJson')}</button>
                        {#if !ts.builtin_preset}
                            <button type="button" class="ct-btn small danger" disabled={busy || showToolsetForm} onclick={() => removeToolset(ts.id)}>{t($locale, 'customTools.delete')}</button>
                        {/if}
                    </div>
                </article>
            {/each}
        </div>
    </section>

    <!-- Custom Tools Section -->
    <section class="ct-section">
        <div class="ct-head">
            <div>
                <h2>{t($locale, 'customTools.customToolsHeading')}</h2>
                <p class="ct-sub">{t($locale, 'customTools.customToolsSubtitle')}</p>
            </div>
            <button type="button" class="ct-btn primary" disabled={busy} onclick={() => setToolForm(!showToolForm)}>
                {t($locale, 'customTools.newCustomTool')}
            </button>
        </div>

        {#if showToolForm}
            <form class="ct-form" bind:this={toolEditorEl} inert={busy} onsubmit={createCustomTool}>
                <div class="ct-grid">
                    <label>{t($locale, 'customTools.nameLabel')}<input type="text" required pattern="[a-z][a-z0-9_]+" bind:value={toolDraft.toolName} placeholder="my_api_lookup" /></label>
                    <label>{t($locale, 'customTools.displayNameLabel')}<input type="text" bind:value={toolDraft.toolDisplayName} placeholder={t($locale, 'customTools.displayNamePlaceholder')} /></label>
                </div>
                <label>{t($locale, 'customTools.descriptionLabel')}<input type="text" required bind:value={toolDraft.toolDescription} /></label>
                <div class="ct-grid">
                    <label>{t($locale, 'customTools.driverLabel')}
                        <select bind:value={toolDraft.driverKind}>
                            <option value="http">HTTP / REST</option>
                            <option value="shell">{t($locale, 'customTools.driverShellOption')}</option>
                            <option value="quick_js">{t($locale, 'customTools.driverQuickJsOption')}</option>
                            <option value="sqlite">{t($locale, 'customTools.driverSqliteOption')}</option>
                        </select>
                    </label>
                    <label>{t($locale, 'customTools.secretLabel')}<input type="password" autocomplete="new-password" bind:value={toolDraft.toolSecret} placeholder="••••••••" /></label>
                </div>

                {#if toolDraft.driverKind === 'http'}
                    <div class="ct-grid">
                        <label>{t($locale, 'customTools.httpMethodLabel')}
                            <select bind:value={toolDraft.httpMethod}>
                                <option value="GET">GET</option>
                                <option value="POST">POST</option>
                                <option value="PUT">PUT</option>
                                <option value="PATCH">PATCH</option>
                                <option value="DELETE">DELETE</option>
                            </select>
                        </label>
                        <label>{t($locale, 'customTools.httpAuthHeaderLabel')}<input type="text" bind:value={toolDraft.httpAuthHeader} placeholder="Authorization" /></label>
                    </div>
                    <label>{t($locale, 'customTools.httpUrlTemplateLabel')}<input type="text" required bind:value={toolDraft.httpUrl} /></label>
                    {#if toolDraft.httpMethod !== 'GET'}
                        <label>{t($locale, 'customTools.httpBodyTemplateLabel')}<textarea rows="3" bind:value={toolDraft.httpBody}></textarea></label>
                    {/if}
                {:else if toolDraft.driverKind === 'shell'}
                    <label>{t($locale, 'customTools.shellCmdTemplateLabel')}<input type="text" required bind:value={toolDraft.shellCmd} /></label>
                {:else if toolDraft.driverKind === 'quick_js'}
                    <label>{t($locale, 'customTools.quickJsBodyLabel')}<textarea rows="4" bind:value={toolDraft.jsScript}></textarea></label>
                {:else}
                    <div class="ct-grid">
                        <label>{t($locale, 'customTools.sqliteDbPathLabel')}<input type="text" required bind:value={toolDraft.sqlitePath} /></label>
                        <label>{t($locale, 'customTools.sqliteParamOrderLabel')}<input type="text" bind:value={toolDraft.sqliteParams} /></label>
                    </div>
                    <label>{t($locale, 'customTools.sqliteSqlLabel')}<textarea rows="3" required bind:value={toolDraft.sqliteSql}></textarea></label>
                {/if}

                <label>{t($locale, 'customTools.paramsSchemaLabel')}<textarea rows="4" bind:value={toolDraft.paramsSchemaText}></textarea></label>
                <label class="ct-check">
                    <input type="checkbox" bind:checked={toolDraft.toolReadOnly} />
                    <span>{t($locale, 'customTools.readOnly')}</span>
                </label>

                <div class="ct-form-actions">
                    <button type="button" class="ct-btn" disabled={busy} onclick={() => setToolForm(false)}>{t($locale, 'customTools.cancel')}</button>
                    <button type="submit" class="ct-btn primary" disabled={busy || !toolDraft.toolName.trim()}>{t($locale, 'customTools.save')}</button>
                </div>
            </form>
        {/if}

        {#if (loaded || !loading) && tools.length === 0}
            <p class="ct-empty">{t($locale, 'customTools.emptyCustomTools')}</p>
        {:else}
            <div class="ct-cards">
                {#each tools as tool (tool.id)}
                    <article class="ct-card">
                        <div class="ct-card-top">
                            <div>
                                <strong>{tool.display_name || tool.name}</strong>
                                <code class="ct-code">{tool.name}</code>
                            </div>
                            <div class="ct-badges">
                                <span class="ct-badge">{tool.driver.kind}</span>
                                {#if tool.read_only}<span class="ct-badge safe">{t($locale, 'customTools.readOnly')}</span>{/if}
                                {#if tool.has_secret}<span class="ct-badge">{t($locale, 'customTools.vaultSaved')}</span>{/if}
                            </div>
                        </div>
                        <p class="ct-desc">{tool.description}</p>
                        <div class="ct-card-actions">
                            <button type="button" class="ct-btn small" disabled={busy} onclick={() => void openToolEditor(tool)}>
                                {t($locale, 'customTools.edit')}
                            </button>
                            <button
                                type="button"
                                class="ct-btn small"
                                disabled={busy}
                                onclick={() => {
                                    error = '';
                                    testArgsText = '{"query": "demo"}';
                                    testingToolId = testingToolId === tool.id ? null : tool.id;
                                    testResult = null;
                                }}
                            >
                                {t($locale, 'customTools.testRun')}
                            </button>
                            <button type="button" class="ct-btn small" disabled={busy} onclick={() => toggleCustomTool(tool)}>
                                {t($locale, tool.enabled ? 'customTools.statusEnabled' : 'customTools.statusDisabled')}
                            </button>
                            <button type="button" class="ct-btn small danger" disabled={busy} onclick={() => removeCustomTool(tool.id)}>
                                {t($locale, 'customTools.delete')}
                            </button>
                        </div>

                        {#if testingToolId === tool.id}
                            <div class="ct-test-box">
                                <label>{t($locale, 'customTools.testArgsLabel')}<textarea rows="2" disabled={busy} bind:value={testArgsText}></textarea></label>
                                <button type="button" class="ct-btn primary small" disabled={busy} onclick={() => runToolTest(tool.id)}>
                                    {t($locale, 'customTools.testRun')}
                                </button>
                                {#if testResult}
                                    <pre class="ct-pre" class:err={!testResult.ok}>{JSON.stringify(testResult.output, null, 2)}</pre>
                                {/if}
                            </div>
                        {/if}
                    </article>
                {/each}
            </div>
        {/if}
    </section>
</div>

<style>
    .ct-root { display: flex; flex-direction: column; gap: 24px; }
    .ct-section { display: flex; flex-direction: column; gap: 14px; }
    .ct-head { display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; flex-wrap: wrap; }
    .ct-head h2 { margin: 0; font-size: 1rem; font-weight: 600; color: var(--content); }
    .ct-sub { margin: 4px 0 0; font-size: var(--text-detail); color: var(--muted); }
    .ct-head-actions { display: flex; gap: 8px; flex-wrap: wrap; }
    .ct-cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 290px), 1fr)); gap: 12px; }
    .ct-card { min-width: 0; overflow-wrap: anywhere; display: flex; flex-direction: column; gap: 10px; padding: 16px; border-radius: var(--panel-radius); background: var(--surface); }
    .ct-card-top { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: flex-start; gap: 8px; }
    .ct-card-top strong { font-size: var(--text-section); }
    .ct-section:first-of-type .ct-card-top { flex-direction: column; gap: 8px; }
    .ct-code { display: inline-block; margin-left: 6px; padding: 1px 6px; border-radius: 6px; font-size: var(--text-micro); background: var(--panel); color: var(--muted); }
    .ct-badges { display: flex; gap: 6px; flex-wrap: wrap; }
    .ct-badge { padding: 2px 8px; border-radius: 999px; font-size: var(--text-caption); background: var(--choice-bg); color: var(--muted); }
    .ct-badge.safe { color: var(--success); background: color-mix(in srgb, var(--success) 11%, transparent); }
    .ct-desc { margin: 0; font-size: var(--text-panel); color: var(--muted); line-height: 1.5; }
    .ct-meta { display: flex; flex-wrap: wrap; gap: 4px 12px; font-size: var(--text-caption); color: var(--muted); }
    .ct-card-actions { display: flex; gap: 8px; flex-wrap: wrap; margin-top: auto; padding-top: 10px; border-top: 1px solid var(--row-divider); }
    .ct-card-actions .ct-btn.small { border-radius: 9px; padding: 4px 9px; min-height: 32px; font-size: var(--text-caption); }
    .ct-card-actions .ct-btn.small:not(.danger) { background: var(--control-bg); }
    .ct-card-actions .ct-btn.small:not(.danger):hover:not(:disabled) { background: var(--composer-pill-hover-bg); }
    .ct-form { display: flex; flex-direction: column; gap: 14px; padding: 16px; border-radius: var(--panel-radius); background: var(--surface); }
    .ct-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 220px), 1fr)); gap: 10px; }
    .ct-form label { display: flex; flex-direction: column; gap: 6px; font-size: var(--text-panel); color: var(--content); }
    .ct-form :is(input[type="text"], input[type="password"], select, textarea) { min-width: 0; width: 100%; padding: 8px 12px; border-radius: var(--field-radius); border: 1px solid var(--input-border); background-color: var(--input-bg); color: var(--content); font-size: var(--text-panel); }
    .ct-form select { padding-inline-end: 32px; }
    .ct-form input[type="search"] { width: 100%; padding: 8px 12px; background: var(--input-bg); color: var(--content); border-radius: var(--field-radius); border: 1px solid var(--input-border); }
    .ct-form summary { display: flex; align-items: center; width: 100%; min-height: 44px; cursor: pointer; }
    .ct-form .tool-catalog { overflow: auto; max-height: 180px; padding: 3px; }
    .ct-form .ct-chip { min-height: 32px; overflow-wrap: anywhere; }
    .ct-check { flex-direction: row !important; align-items: center; gap: 8px !important; color: var(--content) !important; }
    .ct-chip-group { display: flex; flex-wrap: wrap; gap: 6px; }
    .ct-chip { padding: 4px 10px; border-radius: 999px; border: 1px solid var(--choice-border); background: var(--choice-bg); color: var(--content); font-size: var(--text-caption); cursor: pointer; }
    .ct-chip.selected { border-color: var(--primary-border); background: var(--primary-bg); color: var(--on-primary-btn, var(--on-primary)); }
    .ct-chip.selected:hover:not(:disabled), .ct-chip.selected:active:not(:disabled) { border-color: var(--primary-hover-border); background: var(--primary-hover-bg); color: var(--on-primary-btn, var(--on-primary)); }
    .ct-form-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; }
    .ct-btn { padding: 6px 14px; border-radius: var(--radius-control); border: 1px solid var(--control-border); background: var(--surface); color: var(--content); font-size: var(--text-detail); cursor: pointer; }
    .ct-btn.primary { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); font-weight: 600; box-shadow: var(--primary-inset-shadow); }
    .ct-btn.primary:hover:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .ct-btn.primary:disabled { color: var(--content-muted, var(--muted)); background: var(--control-bg); border-color: var(--border); box-shadow: none; cursor: not-allowed; }
    .ct-btn.small { padding: 4px 10px; font-size: var(--text-caption); }
    .ct-btn.danger { color: var(--danger-button-text, var(--danger)); border-color: var(--danger-border); background: var(--danger-bg); }
    .ct-btn.danger:hover:not(:disabled) { background: var(--danger-hover-bg, var(--danger-bg)); }
    .ct-test-box { display: flex; flex-direction: column; gap: 8px; padding-top: 8px; border-top: 1px solid var(--glass-rim); }
    .ct-test-box textarea { width: 100%; box-sizing: border-box; padding: 6px 8px; border-radius: 8px; border: 1px solid var(--control-border); background: var(--panel); color: var(--content); font-family: monospace; font-size: var(--text-caption); }
    .ct-pre { margin: 0; padding: 10px; border-radius: 10px; background: var(--panel); border: 1px solid var(--glass-rim); font-size: var(--text-caption); max-height: 180px; overflow: auto; white-space: pre-wrap; }
    .ct-pre.err { border-color: var(--danger-border); color: var(--danger); }
    .ct-alert { padding: 10px 14px; border-radius: 12px; font-size: var(--text-detail); border: 1px solid var(--glass-rim); }
    .ct-alert.error { color: var(--danger); border-color: var(--danger-border); background: var(--danger-bg); }
    .ct-alert.ok { color: var(--success); }
    .ct-empty { margin: 0; font-size: var(--text-detail); color: var(--muted); }
    @media (pointer: coarse), (max-width: 760px) {
        .ct-form :is(input[type="text"], input[type="password"], select, textarea),
        .ct-form input[type="search"], .ct-test-box textarea { font-size: max(16px, 1rem); }
        .ct-form .ct-chip,
        .ct-card-actions .ct-btn.small,
        .ct-btn.small { min-height: 44px; }
    }
    @media (max-width: 700px) {
        .ct-form-actions { position: sticky; bottom: var(--mobile-navigation-clearance, env(safe-area-inset-bottom, 0px)); padding: 6px; background: var(--surface); border-radius: 14px; }
    }
</style>
