<script module lang="ts">
    import type { SecurityPolicySnapshot } from '../lib/securityPolicy';

    let cachedPolicy: SecurityPolicySnapshot | null = null;
</script>

<script lang="ts">
    import { onMount } from 'svelte';
    import { api as unscopedApi, errorMessage, formatUserError } from '../lib/api';
    import { workspacePageApi, workspaceDialog } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { locale, t } from '../lib/i18n';
    import { sourceKindLabel } from '../lib/sourceKindLabel';
    import { listV2WorkspaceDirectories, type V2WorkspaceDirectoryListing } from '../lib/v2Chat';
    import {
        DATA_TRUST_TIERS,
        PERMISSION_PROFILE_MODES,
        PII_REDACTION_MODES,
        TOOL_DOMAINS,
        TOOL_DOMAIN_DECISIONS,
        fetchSecurityPolicy,
        parseUniqueLines,
        patchSecurityPolicy,
        revokeSecurityRule,
        trustTierBadgeMeta,
        type DataTrustTier,
        type PermissionProfileMode,
        type PiiRedactionMode,
        type SecurityPolicyPatch,
    } from '../lib/securityPolicy';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';

    type SubTab = 'data_boundary' | 'tool_permissions' | 'saved_rules';

    const api = workspacePageApi(unscopedApi);
    const ownDialog = workspaceDialog();

    let confirmation: ConfirmationHandle;
    function ruleActionLabel(action: string): string {
        const normalized = action.trim().toLowerCase();
        if (normalized === 'allow') return t($locale, 'securityPolicy.decision.allow');
        if (normalized === 'deny') return t($locale, 'securityPolicy.decision.deny');
        if (normalized === 'ask') return t($locale, 'securityPolicy.decision.ask');
        return action;
    }

    let activeSubTab = $state<SubTab>('data_boundary');
    let policy = $state<SecurityPolicySnapshot | null>(cachedPolicy);
    let loading = $state(false);
    let saving = $state(false);
    let errorText = $state('');
    let noticeText = $state('');
    let disposed = false;
    let controller: AbortController | undefined;

    // Editable workspace & prefix drafts
    let defaultWorkspaceDraft = $state(cachedPolicy ? (cachedPolicy.is_scratch_workspace ? '' : cachedPolicy.default_workspace_dir) : '');
    let sharedRootsDraft = $state<string[]>(cachedPolicy ? [...cachedPolicy.allowed_dirs] : []);
    let newRootDir = $state('');
    let newRootCompositionEndMs = 0;
    let bashPrefixesDraft = $state(cachedPolicy ? cachedPolicy.bash_prefixes.join('\n') : '');

    // Directory picker modal state
    let pickerDialog = $state<HTMLDialogElement>();
    let pickerTarget = $state<'default' | 'shared_root' | null>(null);
    let pickerListing = $state<V2WorkspaceDirectoryListing | null>(null);
    let pickerLoading = $state(false);
    let pickerError = $state('');

    const busy = $derived((loading && !policy) || saving);
    const isUsingSandboxDefault = $derived(!defaultWorkspaceDraft.trim());
    const workspaceDirty = $derived.by(() => {
        if (!policy) return false;
        const baseDefault = policy.is_scratch_workspace ? '' : policy.default_workspace_dir;
        return (
            defaultWorkspaceDraft.trim() !== baseDefault.trim() ||
            JSON.stringify(sharedRootsDraft) !== JSON.stringify(policy.allowed_dirs)
        );
    });
    const prefixesDirty = $derived.by(() => {
        if (!policy) return false;
        return JSON.stringify(parseUniqueLines(bashPrefixesDraft)) !== JSON.stringify(policy.bash_prefixes);
    });

    function syncDrafts(next: SecurityPolicySnapshot) {
        defaultWorkspaceDraft = next.is_scratch_workspace ? '' : next.default_workspace_dir;
        sharedRootsDraft = [...next.allowed_dirs];
        bashPrefixesDraft = next.bash_prefixes.join('\n');
    }

    async function load() {
        if (loading || disposed) return;
        controller?.abort();
        controller = new AbortController();
        loading = true;
        errorText = '';
        try {
            const next = await fetchSecurityPolicy({ signal: controller.signal }, api);
            if (!disposed) {
                policy = next;
                cachedPolicy = next;
                syncDrafts(next);
            }
        } catch (cause) {
            if (!disposed) {
                errorText = formatUserError(cause, t($locale, 'securityPolicy.loadError'));
            }
        } finally {
            if (!disposed) loading = false;
        }
    }

    async function applyPatch(patch: SecurityPolicyPatch, successKey = 'securityPolicy.saved') {
        if (saving || disposed) return;
        saving = true;
        errorText = '';
        noticeText = '';
        try {
            const next = await patchSecurityPolicy(patch, {}, api);
            if (!disposed) {
                policy = next;
                cachedPolicy = next;
                syncDrafts(next);
                noticeText = t($locale, successKey);
            }
        } catch (cause) {
            if (!disposed) {
                errorText = formatUserError(cause, t($locale, 'securityPolicy.saveError'));
            }
        } finally {
            if (!disposed) saving = false;
        }
    }

    async function handlePermissionProfileChange(mode: PermissionProfileMode) {
        if (!policy || policy.permission_profile === mode) return;
        if (mode === 'allow_all') {
            const confirmed = await confirmation.ask({
                title: t($locale, 'agentAccess.allowAllTitle'),
                description: t($locale, 'agentAccess.allowAllBody'),
                confirmLabel: t($locale, 'agentAccess.allowAllConfirm'),
                destructive: true,
            });
            if (!confirmed || disposed) return;
        }
        await applyPatch({ default_permission_profile: mode });
    }

    function addSharedRoot(path: string) {
        const trimmed = path.trim();
        if (!trimmed) return;
        sharedRootsDraft = parseUniqueLines([...sharedRootsDraft, trimmed].join('\n'));
        newRootDir = '';
    }

    async function saveWorkspaceSettings() {
        const cleanDirs = parseUniqueLines(sharedRootsDraft.join('\n'));
        await applyPatch({ default_workspace_dir: defaultWorkspaceDraft.trim(), allowed_dirs: cleanDirs, shared_root_dirs: cleanDirs });
    }

    async function revokeRules(ruleId?: string) {
        if (saving || disposed) return;
        if (ruleId === undefined) {
            if (!policy || policy.permission_rules.length === 0) return;
            const confirmed = await confirmation.ask({
                title: t($locale, 'securityPolicy.rules.clearAllTitle'),
                description: t($locale, 'securityPolicy.rules.clearAllBody'),
                confirmLabel: t($locale, 'securityPolicy.rules.clearAll'),
                destructive: true,
            });
            if (!confirmed || disposed) return;
        }
        saving = true;
        errorText = '';
        noticeText = '';
        try {
            const updated = await revokeSecurityRule(ruleId, {}, api);
            if (!disposed) {
                if (updated) {
                    policy = updated;
                    cachedPolicy = updated;
                    syncDrafts(updated);
                } else if (policy) {
                    policy = { ...policy, permission_rules: ruleId ? policy.permission_rules.filter(r => r.id !== ruleId) : [] };
                    cachedPolicy = policy;
                }
                noticeText = t($locale, ruleId ? 'securityPolicy.rules.revokedNotice' : 'securityPolicy.rules.clearedNotice');
            }
        } catch (cause) {
            if (!disposed) errorText = formatUserError(cause, t($locale, 'securityPolicy.saveError'));
        } finally {
            if (!disposed) saving = false;
        }
    }

    async function loadDirectoryPicker(path?: string | null) {
        pickerLoading = true;
        pickerError = '';
        try {
            pickerListing = await listV2WorkspaceDirectories(path);
        } catch (cause) {
            pickerError = errorMessage(cause);
        } finally {
            pickerLoading = false;
        }
    }

    function openDirectoryPicker(target: 'default' | 'shared_root') {
        pickerTarget = target;
        const initialPath =
            target === 'default' && defaultWorkspaceDraft.trim() ? defaultWorkspaceDraft.trim() : null;
        void loadDirectoryPicker(initialPath);
    }

    function closeDirectoryPicker() {
        pickerTarget = null;
        pickerError = '';
        if (pickerDialog?.open) pickerDialog.close();
    }

    function applyPickedDirectory(selectedPath: string) {
        const trimmed = selectedPath.trim();
        if (!trimmed) return;
        if (pickerTarget === 'default') {
            defaultWorkspaceDraft = trimmed;
        } else if (pickerTarget === 'shared_root') {
            addSharedRoot(trimmed);
        }
        closeDirectoryPicker();
    }

    $effect(() => {
        const dlg = pickerDialog;
        if (!dlg) return;
        if (pickerTarget !== null && !dlg.open) {
            dlg.showModal();
        } else if (pickerTarget === null && dlg.open) {
            dlg.close();
        }
    });

    onMount(() => {
        void load();
        return () => {
            disposed = true;
            controller?.abort();
        };
    });
</script>

<ConfirmationDialog bind:this={confirmation} />

<section class="security-center" aria-busy={busy}>
    <header class="security-header card">
        <div class="security-header-row">
            <div>
                <h2>{t($locale, 'securityPolicy.title')}</h2>
                <p class="muted">{t($locale, 'securityPolicy.subtitle')}</p>
            </div>
            <button type="button" disabled={busy} onclick={load}>
                {t($locale, 'securityPolicy.reload')}
            </button>
        </div>

        <div class="subtab-bar" role="tablist" aria-label={t($locale, 'securityPolicy.title')}>
            {#each (['data_boundary', 'tool_permissions', 'saved_rules'] as const) as tab}
                <button
                    type="button"
                    role="tab"
                    id={`security-subtab-${tab}`}
                    aria-selected={activeSubTab === tab}
                    class:active={activeSubTab === tab}
                    onclick={() => (activeSubTab = tab)}
                >
                    {t($locale, `securityPolicy.tab.${tab}`)}
                    {#if tab === 'saved_rules' && policy && policy.permission_rules.length > 0}
                        <span class="subtab-count">{policy.permission_rules.length}</span>
                    {/if}
                </button>
            {/each}
        </div>

        {#if loading && !policy}
            <p class="status-line" role="status">{t($locale, 'securityPolicy.loading')}</p>
        {/if}
        {#if saving}
            <p class="status-line" role="status">{t($locale, 'securityPolicy.saving')}</p>
        {/if}
        {#if noticeText}
            <p class="notice-banner success" role="status">{noticeText}</p>
        {/if}
        {#if errorText}
            <p class="notice-banner error" role="alert">{errorText}</p>
        {/if}
    </header>

    {#if policy}
        <!-- SUB-TAB 1: Model Data Boundary -->
        {#if activeSubTab === 'data_boundary'}
            <section class="card policy-section" aria-labelledby="sec-trust-tier-title">
                <h3 id="sec-trust-tier-title">{t($locale, 'securityPolicy.trustTier.title')}</h3>
                <p class="muted">{t($locale, 'securityPolicy.trustTier.subtitle')}</p>

                <div class="tier-legend-grid">
                    {#each DATA_TRUST_TIERS as tier}
                        {@const meta = trustTierBadgeMeta(tier)}
                        <div class="tier-legend-card" data-tone={meta.tone}>
                            <span class="trust-badge" data-tone={meta.tone}>{t($locale, meta.labelKey)}</span>
                            <p class="muted">{t($locale, meta.descriptionKey)}</p>
                        </div>
                    {/each}
                </div>

                <div class="subsection">
                    <h4>{t($locale, 'securityPolicy.trustTier.connectionsHeading')}</h4>
                    {#if policy.connections.length === 0}
                        <p class="muted">{t($locale, 'securityPolicy.trustTier.noConnections')}</p>
                    {:else}
                        <ul class="policy-list">
                            {#each policy.connections as conn (conn.id)}
                                {@const badge = trustTierBadgeMeta(conn.trust_tier)}
                                <li class="policy-list-row">
                                    <div class="policy-row-info">
                                        <div class="policy-row-title">
                                            <strong>{conn.name}</strong>
                                            <span class="trust-badge" data-tone={badge.tone}>
                                                {t($locale, badge.labelKey)}
                                            </span>
                                        </div>
                                        <span class="muted small">{t($locale, badge.descriptionKey)}</span>
                                    </div>
                                    <select
                                        aria-label={conn.name}
                                        value={conn.trust_tier}
                                        disabled={busy}
                                        onchange={e => policy && void applyPatch({ connection_trust_tiers: { [conn.id]: e.currentTarget.value as DataTrustTier } })}
                                    >
                                        {#each DATA_TRUST_TIERS as tier}
                                            <option value={tier}>
                                                {t($locale, `securityPolicy.trustTier.${tier}`)}
                                            </option>
                                        {/each}
                                    </select>
                                </li>
                            {/each}
                        </ul>
                    {/if}
                </div>
            </section>

            <section class="card policy-section" aria-labelledby="sec-privacy-title">
                <h3 id="sec-privacy-title">{t($locale, 'securityPolicy.privacy.title')}</h3>

                <label class="pref-row">
                    <span>{t($locale, 'securityPolicy.pii.label')}</span>
                    <select
                        value={policy.pii_redaction_mode}
                        disabled={busy}
                        onchange={e => void applyPatch({ pii_redaction_mode: e.currentTarget.value as PiiRedactionMode })}
                    >
                        {#each PII_REDACTION_MODES as mode}
                            <option value={mode}>{t($locale, `securityPolicy.pii.${mode}`)}</option>
                        {/each}
                    </select>
                </label>
                <p class="muted small">{t($locale, 'securityPolicy.pii.hint')}</p>

                <label class="toggle-row">
                    <input
                        type="checkbox"
                        role="switch"
                        checked={policy.auto_recall_memory}
                        disabled={busy || (!policy.memory_host_allowed && !policy.auto_recall_memory)}
                        onchange={e => { const on = e.currentTarget.checked; if (!(policy && on && !policy.memory_host_allowed)) void applyPatch({ auto_recall_memory_default: on }); }}
                    />
                    <span>{t($locale, 'securityPolicy.memoryDefault')}</span>
                </label>
                {#if !policy.memory_host_allowed}
                    <p class="muted small" role="status">{t($locale, 'settings.memory.denied')}</p>
                {/if}

                <label class="toggle-row">
                    <input
                        type="checkbox"
                        role="switch"
                        checked={policy.retrieval_default}
                        disabled={busy}
                        onchange={e => void applyPatch({ retrieval_default: { mode: e.currentTarget.checked ? 'auto' : 'off' } })}
                    />
                    <span>{t($locale, 'securityPolicy.retrievalDefault')}</span>
                </label>
            </section>

            <section class="card policy-section" aria-labelledby="sec-ds-disclosure-title">
                <h3 id="sec-ds-disclosure-title">{t($locale, 'securityPolicy.dataSources.title')}</h3>
                <p class="muted">{t($locale, 'securityPolicy.dataSources.subtitle')}</p>

                {#if policy.data_sources.length === 0}
                    <p class="muted">{t($locale, 'securityPolicy.dataSources.empty')}</p>
                {:else}
                    <ul class="policy-list">
                        {#each policy.data_sources as ds (ds.id)}
                            <li class="policy-list-row">
                                <div class="policy-row-info">
                                    <strong>{ds.name}</strong>
                                    {#if ds.kind}<span class="muted small">{sourceKindLabel(ds.kind, $locale)}</span>{/if}
                                </div>
                                <div class="segmented" role="group" aria-label={ds.name}>
                                    <button type="button" class:selected={!ds.allow_cloud_context} disabled={busy} onclick={() => policy && void applyPatch({ data_source_privacy: { [ds.id]: 'local-only' } })}>
                                        {t($locale, 'securityPolicy.dataSources.localOnly')}
                                    </button>
                                    <button type="button" class:selected={ds.allow_cloud_context} disabled={busy} onclick={() => policy && void applyPatch({ data_source_privacy: { [ds.id]: 'allow-cloud-context' } })}>
                                        {t($locale, 'securityPolicy.dataSources.allowCloud')}
                                    </button>
                                </div>
                            </li>
                        {/each}
                    </ul>
                {/if}
            </section>
        {/if}

        <!-- SUB-TAB 2: Tool Execution Permissions -->
        {#if activeSubTab === 'tool_permissions'}
            <section class="card policy-section" aria-labelledby="sec-mode-title">
                <h3 id="sec-mode-title">{t($locale, 'securityPolicy.mode.title')}</h3>
                <div class="mode-grid" role="radiogroup" aria-labelledby="sec-mode-title">
                    {#each PERMISSION_PROFILE_MODES as mode}
                        <button
                            type="button"
                            role="radio"
                            aria-checked={policy.permission_profile === mode}
                            class="mode-card"
                            class:selected={policy.permission_profile === mode}
                            class:danger-mode={mode === 'allow_all'}
                            disabled={busy}
                            onclick={() => handlePermissionProfileChange(mode)}
                        >
                            <strong>{t($locale, `securityPolicy.mode.${mode}`)}</strong>
                            <span class="muted small">{t($locale, `securityPolicy.modeDesc.${mode}`)}</span>
                        </button>
                    {/each}
                </div>
            </section>

            <section class="card policy-section" aria-labelledby="sec-matrix-title">
                <h3 id="sec-matrix-title">{t($locale, 'securityPolicy.matrix.title')}</h3>
                <p class="muted">{t($locale, 'securityPolicy.matrix.subtitle')}</p>

                <ul class="policy-list">
                    {#each TOOL_DOMAINS as domain}
                        <li class="policy-list-row">
                            <div class="policy-row-info">
                                <strong>{t($locale, `securityPolicy.domain.${domain}`)}</strong>
                                <span class="muted small">{t($locale, `securityPolicy.domainDesc.${domain}`)}</span>
                            </div>
                            <div
                                class="segmented"
                                role="group"
                                aria-label={t($locale, `securityPolicy.domain.${domain}`)}
                            >
                                {#each TOOL_DOMAIN_DECISIONS as decision}
                                    <button
                                        type="button"
                                        class:selected={policy.tool_domains[domain] === decision}
                                        data-decision={decision}
                                        disabled={busy}
                                        onclick={() => policy && policy.tool_domains[domain] !== decision && void applyPatch({ domain_policies: { [domain]: decision } })}
                                    >
                                        {t($locale, `securityPolicy.decision.${decision}`)}
                                    </button>
                                {/each}
                            </div>
                        </li>
                    {/each}
                </ul>
            </section>

            <section class="card policy-section" aria-labelledby="sec-workspace-title">
                <h3 id="sec-workspace-title">{t($locale, 'securityPolicy.workspace.title')}</h3>

                <label class="toggle-row">
                    <input
                        type="checkbox"
                        role="switch"
                        checked={policy.enable_local_dev_tools}
                        disabled={busy}
                        onchange={e => void applyPatch({ enable_local_dev_tools: e.currentTarget.checked })}
                    />
                    <span>{t($locale, 'agentAccess.enableDevTools')}</span>
                </label>
                <p class="muted small">{t($locale, 'agentAccess.devHint')}</p>

                <div class="field-group">
                    <div class="field-label-row">
                        <label for="sec-default-workspace-dir">
                            {t($locale, 'agentAccess.defaultWorkspaceDir')}
                        </label>
                        {#if isUsingSandboxDefault}
                            <span class="sandbox-badge">
                                {t($locale, 'chatWorkspace.sandboxBadge')}
                            </span>
                        {/if}
                    </div>
                    <div class="dir-input-row">
                        <input
                            id="sec-default-workspace-dir"
                            type="text"
                            spellcheck="false"
                            bind:value={defaultWorkspaceDraft}
                            disabled={busy}
                            placeholder={t($locale, 'agentAccess.defaultWorkspacePlaceholder')}
                        />
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={busy}
                            onclick={() => openDirectoryPicker('default')}
                        >
                            {t($locale, 'agentAccess.browseDirs')}
                        </button>
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={busy || isUsingSandboxDefault}
                            onclick={() => (defaultWorkspaceDraft = '')}
                        >
                            {t($locale, 'agentAccess.useSandboxDefault')}
                        </button>
                    </div>
                </div>

                <div class="field-group">
                    <label for="sec-new-shared-root">{t($locale, 'agentAccess.sharedRootsLabel')}</label>
                    {#if sharedRootsDraft.length > 0}
                        <ul class="dir-chip-list">
                            {#each sharedRootsDraft as dir (dir)}
                                <li class="dir-chip-row">
                                    <code class="dir-chip-path">{dir}</code>
                                    <button
                                        type="button"
                                        class="dir-chip-remove"
                                        aria-label={`${t($locale, 'agentAccess.removeDirectory')}: ${dir}`}
                                        disabled={busy}
                                        onclick={() => (sharedRootsDraft = sharedRootsDraft.filter(item => item !== dir))}
                                    >
                                        ×
                                    </button>
                                </li>
                            {/each}
                        </ul>
                    {:else}
                        <p class="muted small">{t($locale, 'agentAccess.sharedRootsEmpty')}</p>
                    {/if}
                    <div class="dir-input-row">
                        <input
                            id="sec-new-shared-root"
                            type="text"
                            spellcheck="false"
                            bind:value={newRootDir}
                            disabled={busy}
                            placeholder={t($locale, 'agentAccess.addDirectoryPlaceholder')}
                            oncompositionend={() => {
                                newRootCompositionEndMs = Date.now();
                            }}
                            onkeydown={e => {
                                if (isImeComposingKeyEvent(e, newRootCompositionEndMs)) return;
                                if (e.key === 'Enter') {
                                    e.preventDefault();
                                    addSharedRoot(newRootDir);
                                }
                            }}
                        />
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={busy || !newRootDir.trim()}
                            onclick={() => addSharedRoot(newRootDir)}
                        >
                            {t($locale, 'agentAccess.addDirectory')}
                        </button>
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={busy}
                            onclick={() => openDirectoryPicker('shared_root')}
                        >
                            {t($locale, 'agentAccess.browseDirs')}
                        </button>
                    </div>
                    <p class="muted small">{t($locale, 'agentAccess.directoriesHint')}</p>
                </div>

                <div class="actions">
                    <button
                        type="button"
                        class="primary"
                        disabled={busy || !workspaceDirty}
                        onclick={saveWorkspaceSettings}
                    >
                        {t($locale, 'securityPolicy.workspace.save')}
                    </button>
                </div>
            </section>
        {/if}

        <!-- SUB-TAB 3: Saved Rules & Grants -->
        {#if activeSubTab === 'saved_rules'}
            <section class="card policy-section" aria-labelledby="sec-rules-title">
                <div class="section-head-row">
                    <div>
                        <h3 id="sec-rules-title">{t($locale, 'securityPolicy.rules.title')}</h3>
                        <p class="muted">{t($locale, 'securityPolicy.rules.subtitle')}</p>
                    </div>
                    {#if policy.permission_rules.length > 0}
                        <button
                            type="button"
                            class="danger"
                            disabled={busy}
                            onclick={() => void revokeRules()}
                        >
                            {t($locale, 'securityPolicy.rules.clearAll')}
                        </button>
                    {/if}
                </div>

                {#if policy.permission_rules.length === 0}
                    <p class="muted">{t($locale, 'securityPolicy.rules.empty')}</p>
                {:else}
                    <ul class="policy-list">
                        {#each policy.permission_rules as rule (rule.id)}
                            <li class="policy-list-row">
                                <div class="policy-row-info">
                                    <div class="policy-row-title">
                                        <code class="rule-tool">{rule.tool_pattern}</code>
                                        <span class="rule-action-pill">{ruleActionLabel(rule.action)}</span>
                                    </div>
                                    <code class="rule-resource">{rule.resource_pattern}</code>
                                </div>
                                <button
                                    type="button"
                                    class="danger-subtle"
                                    disabled={busy}
                                    onclick={() => void revokeRules(rule.id)}
                                >
                                    {t($locale, 'securityPolicy.rules.revoke')}
                                </button>
                            </li>
                        {/each}
                    </ul>
                {/if}
            </section>

            <section class="card policy-section" aria-labelledby="sec-prefixes-title">
                <h3 id="sec-prefixes-title">{t($locale, 'securityPolicy.prefixes.title')}</h3>
                <p class="muted">{t($locale, 'agentAccess.prefixHint')}</p>
                <textarea
                    rows="4"
                    spellcheck="false"
                    bind:value={bashPrefixesDraft}
                    disabled={busy}
                    placeholder={t($locale, 'securityPolicy.prefixes.placeholder')}
                ></textarea>
                <div class="actions">
                    <button
                        type="button"
                        class="primary"
                        disabled={busy || !prefixesDirty}
                        onclick={() => void applyPatch({ bash_prefixes: parseUniqueLines(bashPrefixesDraft) })}
                    >
                        {t($locale, 'securityPolicy.prefixes.save')}
                    </button>
                </div>
            </section>
        {/if}
    {/if}
</section>

<!-- Directory Picker Modal -->
<dialog
    bind:this={pickerDialog}
    use:ownDialog
    class="dir-picker-dialog"
    aria-label={t($locale, 'agentAccess.browseModalTitle')}
    oncancel={e => {
        e.preventDefault();
        closeDirectoryPicker();
    }}
    use:dialogBackdropDismiss={closeDirectoryPicker}
>
    {#if pickerTarget !== null}
        <div class="dir-picker-modal">
            <header class="dir-picker-header">
                <h3>{t($locale, 'agentAccess.browseModalTitle')}</h3>
                <button type="button" class="dir-action-btn" onclick={closeDirectoryPicker}>
                    {t($locale, 'chatWorkspace.close')}
                </button>
            </header>
            {#if pickerError}
                <p class="notice-banner error" role="alert">{pickerError}</p>
            {/if}
            {#if pickerListing}
                {#if pickerListing.path}
                    <div class="dir-picker-path">
                        <code>{pickerListing.path}</code>
                    </div>
                    <div class="dir-picker-nav">
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={pickerLoading || !pickerListing.parent}
                            onclick={() => void loadDirectoryPicker(pickerListing?.parent)}
                        >
                            ↑ {t($locale, 'chatWorkspace.parentDir')}
                        </button>
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={pickerLoading}
                            onclick={() => void loadDirectoryPicker()}
                        >
                            {t($locale, 'chatWorkspace.sharedRoots')}
                        </button>
                        <button
                            type="button"
                            class="primary"
                            disabled={pickerLoading}
                            onclick={() => applyPickedDirectory(pickerListing?.path ?? '')}
                        >
                            {t($locale, 'chatWorkspace.useCurrentDir')}
                        </button>
                    </div>
                {:else}
                    <span class="muted">{t($locale, 'chatWorkspace.sharedRoots')}</span>
                {/if}
                <div class="dir-picker-list">
                    {#if pickerListing.entries.length === 0}
                        <p class="muted">{t($locale, 'chatWorkspace.emptyDirs')}</p>
                    {:else}
                        {#each pickerListing.entries as entry (entry.path)}
                            <div class="dir-picker-row-wrap">
                                <button
                                    type="button"
                                    class="dir-picker-row"
                                    disabled={pickerLoading}
                                    onclick={() => void loadDirectoryPicker(entry.path)}
                                >
                                    <span class="dir-entry-label">{entry.name}</span>
                                    <span class="muted small dir-picker-row-path">{entry.path}</span>
                                </button>
                                <button
                                    type="button"
                                    class="dir-action-btn"
                                    disabled={pickerLoading}
                                    onclick={() => applyPickedDirectory(entry.path)}
                                >
                                    {t($locale, 'agentAccess.selectDirectory')}
                                </button>
                            </div>
                        {/each}
                    {/if}
                </div>
            {:else if pickerLoading}
                <p class="muted">…</p>
            {/if}
        </div>
    {/if}
</dialog>

<style>
    .security-center { display: grid; gap: 20px; min-width: 0; }
    .security-header,
    .policy-section { display: grid; gap: 14px; min-width: 0; }
    .security-header-row,
    .section-head-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .security-header h2,
    .policy-section h3,
    .subsection h4,
    .policy-section p,
    .dir-picker-header h3 { margin: 0; }
    .small { font-size: 12.5px; line-height: 1.45; }
    .subtab-bar,
    .segmented {
        display: inline-flex; align-items: center; gap: 2px; padding: 3px;
        border-radius: 999px; border: 1px solid var(--hairline);
        background: var(--glass-track-bg, rgba(128, 128, 128, 0.08));
    }
    .subtab-bar { flex-wrap: wrap; width: fit-content; max-width: 100%; }
    .segmented { flex-shrink: 0; flex-wrap: wrap; max-width: 100%; }
    .subtab-bar button {
        flex: 0 0 auto; display: inline-flex; align-items: center; justify-content: center; gap: 6px;
        min-height: 30px; padding: 5px 14px; border-radius: 999px; border: 1px solid transparent;
        background: transparent; color: var(--muted); font-size: 13px; font-weight: 500; box-shadow: none;
    }
    .subtab-bar button:not(.active):hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .subtab-bar button.active { background: var(--glass-pill-bg, var(--surface)); border-color: var(--hairline); box-shadow: none; color: var(--content); font-weight: 600; }
    .subtab-count { font-size: 11px; padding: 1px 6px; border-radius: 999px; background: var(--accent-subtle); color: var(--accent); }
    .status-line { margin: 0; font-size: 13px; color: var(--muted); }
    .notice-banner { margin: 0; padding: 8px 12px; border-radius: 8px; font-size: 13px; }
    .notice-banner.success { background: color-mix(in srgb, var(--success) 12%, transparent); color: var(--content); }
    .notice-banner.error { background: color-mix(in srgb, var(--danger) 12%, transparent); color: var(--danger); }
    .subsection { display: grid; gap: 10px; padding-top: 8px; border-top: 1px solid var(--hairline); }
    .tier-legend-grid,
    .mode-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 10px; }
    .tier-legend-card,
    .mode-card {
        display: grid; gap: 6px; align-content: start;
        border: 1px solid var(--hairline); background: color-mix(in srgb, var(--content) 4%, transparent);
    }
    .tier-legend-card { padding: 10px 12px; border-radius: 10px; }
    .mode-card { text-align: start; padding: 12px 14px; border-radius: 12px; background: color-mix(in srgb, var(--content) 4%, transparent); box-shadow: none; }
    .mode-card.selected { border-color: var(--accent); background: var(--accent-subtle); }
    .mode-card.danger-mode.selected { border-color: var(--danger); background: color-mix(in srgb, var(--danger) 8%, transparent); }
    .trust-badge { display: inline-flex; align-items: center; width: fit-content; padding: 2px 8px; border-radius: 999px; font-size: 11.5px; font-weight: 600; }
    .trust-badge[data-tone='trusted'] { background: color-mix(in srgb, var(--success) 14%, transparent); color: var(--success); }
    .trust-badge[data-tone='controlled'] { background: color-mix(in srgb, var(--info) 14%, transparent); color: var(--info); }
    .trust-badge[data-tone='isolated'] { background: color-mix(in srgb, var(--warning) 16%, transparent); color: var(--warning); }
    :global(:root[data-appearance='dark']) .trust-badge[data-tone='trusted'] { background: color-mix(in srgb, var(--success) 20%, transparent); }
    :global(:root[data-appearance='dark']) .trust-badge[data-tone='controlled'] { background: color-mix(in srgb, var(--info) 20%, transparent); }
    :global(:root[data-appearance='dark']) .trust-badge[data-tone='isolated'] { background: color-mix(in srgb, var(--warning) 20%, transparent); }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .trust-badge[data-tone='trusted'] { background: color-mix(in srgb, var(--success) 20%, transparent); }
        :global(:root:not([data-appearance='light'])) .trust-badge[data-tone='controlled'] { background: color-mix(in srgb, var(--info) 20%, transparent); }
        :global(:root:not([data-appearance='light'])) .trust-badge[data-tone='isolated'] { background: color-mix(in srgb, var(--warning) 20%, transparent); }
    }
    .pref-row { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px 16px; min-height: 44px; }
    .pref-row select { width: min(260px, 100%); min-height: 36px; }
    .toggle-row { display: flex; flex-direction: row-reverse; align-items: center; justify-content: space-between; gap: 12px; min-height: 40px; cursor: pointer; }
    .toggle-row input { width: auto; flex-shrink: 0; }
    .policy-list { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; }
    .policy-list-row {
        display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px 16px;
        padding: 10px 12px; border-radius: 10px; border: 1px solid var(--hairline); background: color-mix(in srgb, var(--content) 4%, transparent);
    }
    .policy-row-info { display: grid; gap: 3px; min-width: 0; flex: 1 1 200px; }
    .policy-row-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .segmented button { padding: 5px 11px; border-radius: 999px; border: 0; background: transparent; box-shadow: none; font-size: 12.5px; color: var(--muted); min-height: 30px; }
    .segmented button.selected { background: var(--glass-pill-bg, var(--surface)); color: var(--content); font-weight: 600; box-shadow: var(--glass-pill-shadow, 0 1px 2px rgba(0, 0, 0, 0.08)); }
    .segmented button.selected[data-decision='allow'] { color: var(--success); }
    .segmented button.selected[data-decision='deny'] { color: var(--danger); }
    .field-group { display: grid; gap: 8px; }
    .field-label-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
    .sandbox-badge { font-size: 11.5px; padding: 2px 8px; border-radius: 999px; background: var(--accent-subtle); color: var(--accent); font-weight: 500; }
    .dir-input-row,
    .dir-picker-nav { display: flex; gap: 8px; flex-wrap: wrap; }
    .dir-input-row input { flex: 1 1 220px; min-width: 0; }
    .dir-action-btn { white-space: nowrap; }
    .dir-chip-list { list-style: none; margin: 0; padding: 0; display: flex; flex-wrap: wrap; gap: 6px; }
    .dir-chip-row {
        display: inline-flex; align-items: center; gap: 6px; padding: 4px 8px; border-radius: 8px;
        border: 1px solid var(--hairline); background: var(--surface-subtle, rgba(128, 128, 128, 0.06)); max-width: 100%;
    }
    .dir-chip-path { font-size: 12px; overflow-wrap: anywhere; }
    .dir-chip-remove { padding: 0 4px; min-height: 22px; border: 0; background: transparent; box-shadow: none; color: var(--muted); }
    .rule-tool { font-size: 12.5px; font-weight: 600; }
    .rule-action-pill { font-size: 11px; padding: 1px 6px; border-radius: 999px; background: color-mix(in srgb, var(--success) 14%, transparent); color: var(--success); text-transform: uppercase; }
    .rule-resource { font-size: 12px; color: var(--muted); overflow-wrap: anywhere; }
    .danger-subtle { color: var(--danger-button-text, var(--danger)); border-color: color-mix(in srgb, var(--danger) 30%, transparent); background: transparent; }
    .danger-subtle:hover:not(:disabled) { background: var(--danger-hover-bg); }
    textarea { width: 100%; box-sizing: border-box; font-family: var(--font-mono, ui-monospace, monospace); font-size: 12.5px; }
    .actions { display: flex; justify-content: flex-end; gap: 8px; }
    .dir-picker-dialog { max-width: min(560px, 92vw); width: 100%; border-radius: 14px; border: 1px solid var(--hairline); padding: 0; }
    .dir-picker-modal { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; padding: 16px; }
    .dir-picker-header { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
    .dir-picker-path { padding: 6px 10px; border-radius: 8px; background: var(--surface-subtle, rgba(128, 128, 128, 0.08)); overflow-wrap: anywhere; }
    .dir-picker-path code { white-space: normal; overflow-wrap: anywhere; }
    .dir-picker-list { max-height: 280px; overflow-y: auto; display: grid; gap: 6px; }
    .dir-picker-row-wrap { display: flex; align-items: center; gap: 8px; }
    .dir-picker-row { flex: 1 1 auto; min-width: 0; display: grid; gap: 2px; text-align: start; padding: 6px 10px; border-radius: 10px; }
    .dir-picker-row-path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    @media (pointer: coarse), (max-width: 760px) {
        .subtab-bar button,
        .segmented button,
        .pref-row select,
        .dir-chip-remove { min-height: 44px; }
        .dir-chip-remove { min-width: 44px; padding: 0 8px; }
    }
</style>
