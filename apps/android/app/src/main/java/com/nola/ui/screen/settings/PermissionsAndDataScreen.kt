// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.settings

import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.BasicTextField
import androidx.annotation.StringRes
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.components.*
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*

enum class AndroidDataTrustTier(val wireValue: String, @StringRes val titleRes: Int, @StringRes val detailRes: Int) {
    LocalTrusted("local_trusted", R.string.permissions_tier_local_trusted, R.string.permissions_tier_local_trusted_detail),
    ControlledCloud("controlled_cloud", R.string.permissions_tier_controlled_cloud, R.string.permissions_tier_controlled_cloud_detail),
    StrictIsolated("strict_isolated", R.string.permissions_tier_strict_isolated, R.string.permissions_tier_strict_isolated_detail),
}

enum class AndroidPiiRedactionMode(val wireValue: String, @StringRes val titleRes: Int) {
    Auto("auto", R.string.permissions_pii_auto),
    Always("always", R.string.permissions_pii_always),
    Never("never", R.string.permissions_pii_never),
}

enum class AndroidUnifiedPermissionProfile(val wireValue: String, @StringRes val titleRes: Int, @StringRes val detailRes: Int) {
    Cautious("cautious", R.string.permissions_profile_cautious, R.string.permissions_profile_cautious_detail),
    WorkspaceAuto("workspace_auto", R.string.permissions_profile_workspace_auto, R.string.permissions_profile_workspace_auto_detail),
    AllowAll("allow_all", R.string.permissions_profile_allow_all, R.string.permissions_profile_allow_all_detail);

    companion object {
        fun fromWire(raw: String?): AndroidUnifiedPermissionProfile =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: WorkspaceAuto
    }
}

enum class AndroidToolDomainDecision(val wireValue: String, @StringRes val titleRes: Int) {
    Allow("allow", R.string.permissions_decision_allow),
    Ask("ask", R.string.permissions_decision_ask),
    Deny("deny", R.string.permissions_decision_deny),
}

enum class AndroidToolCapabilityDomain(val wireKey: String, @StringRes val titleRes: Int, @StringRes val detailRes: Int, val icon: ImageVector) {
    Files("files", R.string.permissions_domain_files, R.string.permissions_domain_files_detail, NolaIcons.File),
    Shell("shell", R.string.permissions_domain_shell, R.string.permissions_domain_shell_detail, NolaIcons.Execution),
    Network("network", R.string.permissions_domain_network, R.string.permissions_domain_network_detail, NolaIcons.Globe),
    Mcp("mcp", R.string.permissions_domain_mcp, R.string.permissions_domain_mcp_detail, NolaConcepts.Mcp),
    BrowserDesktop("browser_desktop", R.string.permissions_domain_browser_desktop, R.string.permissions_domain_browser_desktop_detail, NolaIcons.Host),
    ExternalAgents("external_agents", R.string.permissions_domain_external_agents, R.string.permissions_domain_external_agents_detail, NolaIcons.Chip),
}

data class AndroidSecurityConnectionTrustEntry(
    val id: String, val displayName: String, val endpoint: String = "",
    val isLocalOrLan: Boolean = false, val trustTier: AndroidDataTrustTier = AndroidDataTrustTier.ControlledCloud,
)
data class AndroidSecurityDataSourceDisclosure(val id: String, val name: String, val kind: String = "http", val allowCloudContext: Boolean = false)
data class AndroidSavedPermissionRule(val id: String, val action: String, val toolPattern: String, val resourcePattern: String? = null, val source: String? = null)

data class AndroidSecurityPolicyState(
    val defaultPermissionProfile: AndroidUnifiedPermissionProfile = AndroidUnifiedPermissionProfile.WorkspaceAuto,
    val piiRedactionMode: AndroidPiiRedactionMode = AndroidPiiRedactionMode.Auto,
    val autoRecallMemoryDefault: Boolean = false,
    val retrievalDefaultEnabled: Boolean = true,
    val enableLocalDevTools: Boolean = true,
    val domainDecisions: Map<AndroidToolCapabilityDomain, AndroidToolDomainDecision> = mapOf(
        AndroidToolCapabilityDomain.Files to AndroidToolDomainDecision.Ask,
        AndroidToolCapabilityDomain.Shell to AndroidToolDomainDecision.Ask,
        AndroidToolCapabilityDomain.Network to AndroidToolDomainDecision.Allow,
        AndroidToolCapabilityDomain.Mcp to AndroidToolDomainDecision.Ask,
        AndroidToolCapabilityDomain.BrowserDesktop to AndroidToolDomainDecision.Ask,
        AndroidToolCapabilityDomain.ExternalAgents to AndroidToolDomainDecision.Allow,
    ),
    val connections: List<AndroidSecurityConnectionTrustEntry> = emptyList(),
    val dataSources: List<AndroidSecurityDataSourceDisclosure> = emptyList(),
    val savedRules: List<AndroidSavedPermissionRule> = emptyList(),
    val bashPrefixes: List<String> = emptyList(),
    val usingLocalFallback: Boolean = false,
) {
    companion object {
        fun localFallback(permissionProfileWire: String? = null): AndroidSecurityPolicyState =
            AndroidSecurityPolicyState(defaultPermissionProfile = AndroidUnifiedPermissionProfile.fromWire(permissionProfileWire), usingLocalFallback = true)
    }
}

/** Pure Kotlin JSON codec for Rust Core `SecurityPolicySnapshot` (`schema_version = 1`). */
object AndroidSecurityPolicyCodec {
    fun decode(element: JsonElement): AndroidSecurityPolicyState? {
        val root = element as? JsonObject ?: return null
        if (root.str("schema_version") != "1") return null
        val dataBoundary = root["data_boundary"] as? JsonObject ?: return null
        val toolPolicy = root["tool_policy"] as? JsonObject ?: return null
        val savedRulesObj = root["saved_rules"] as? JsonObject ?: return null
        val piiMode = AndroidPiiRedactionMode.entries.firstOrNull { it.wireValue == dataBoundary.str("pii_redaction_mode") } ?: return null
        val autoRecall = dataBoundary.bool("auto_recall_memory_default") ?: return null
        val retrieval = dataBoundary["retrieval_default"] as? JsonObject ?: return null
        val retrievalEnabled = retrieval.str("mode")?.trim()?.lowercase()?.let { it !in setOf("off", "disabled", "never") }
            ?: retrieval.bool("enabled") ?: true

        val connections = (dataBoundary["connections"] as? JsonArray ?: return null).map { item ->
            val o = item as? JsonObject ?: return null
            val id = o.str("id")?.takeIf { it.isNotBlank() } ?: return null
            val tier = AndroidDataTrustTier.entries.firstOrNull { it.wireValue == o.str("trust_tier") } ?: return null
            AndroidSecurityConnectionTrustEntry(id, o.str("display_name")?.takeIf { it.isNotBlank() } ?: id, o.str("endpoint").orEmpty(), o.bool("is_local_or_lan") ?: false, tier)
        }
        val dataSources = (dataBoundary["data_sources"] as? JsonArray ?: return null).map { item ->
            val o = item as? JsonObject ?: return null
            val id = o.str("id")?.takeIf { it.isNotBlank() } ?: return null
            AndroidSecurityDataSourceDisclosure(id, o.str("name")?.takeIf { it.isNotBlank() } ?: id, o.str("kind").orEmpty().ifBlank { "http" }, o.str("privacy").equals("allow-cloud-context", true))
        }
        val profile = AndroidUnifiedPermissionProfile.entries.firstOrNull { it.wireValue == toolPolicy.str("default_permission_profile") } ?: return null
        val localDevTools = toolPolicy.bool("enable_local_dev_tools") ?: return null
        val rawDomains = toolPolicy["domain_policies"] as? JsonObject ?: return null
        val domainDecisions = AndroidToolCapabilityDomain.entries.associateWith { d ->
            AndroidToolDomainDecision.entries.firstOrNull { it.wireValue == rawDomains.str(d.wireKey) } ?: return null
        }
        val savedRules = (savedRulesObj["permission_rules"] as? JsonArray ?: return null).map { item ->
            val o = item as? JsonObject ?: return null
            AndroidSavedPermissionRule(
                id = o.str("id")?.takeIf { it.isNotBlank() } ?: return null,
                action = o.str("action") ?: return null,
                toolPattern = o.str("tool_pattern")?.takeIf { it.isNotBlank() } ?: return null,
                resourcePattern = o.str("resource_pattern")?.takeIf { it.isNotBlank() },
                source = o.str("source")?.takeIf { it.isNotBlank() },
            )
        }
        val bashPrefixes = (savedRulesObj["bash_prefixes"] as? JsonArray)?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull?.trim()?.takeIf(String::isNotEmpty) }.orEmpty()
        return AndroidSecurityPolicyState(profile, piiMode, autoRecall, retrievalEnabled, localDevTools, domainDecisions, connections, dataSources, savedRules, bashPrefixes, false)
    }

    fun patchCommand(patch: JsonObject): JsonObject = buildJsonObject { put("type", "security_policy_patch"); put("input", patch) }
    fun revokeRuleCommand(ruleId: String?): JsonObject = buildJsonObject {
        put("type", "security_policy_revoke_rule"); if (!ruleId.isNullOrBlank()) put("rule_id", ruleId)
    }

    private fun JsonObject.str(key: String): String? = (this[key] as? JsonPrimitive)?.contentOrNull
    private fun JsonObject.bool(key: String): Boolean? = (this[key] as? JsonPrimitive)?.booleanOrNull
}

@Composable
fun PermissionsAndDataSection(
    onLoadPolicy: suspend () -> Result<AndroidSecurityPolicyState>,
    onPatchPolicy: suspend (JsonObject) -> Result<AndroidSecurityPolicyState>,
    onRevokeRule: suspend (String?) -> Result<AndroidSecurityPolicyState>,
    modifier: Modifier = Modifier,
    cachedPolicy: AndroidSecurityPolicyState? = null,
    cachedLoading: Boolean = false,
    cachedError: String? = null,
    onRefreshPolicy: (() -> Unit)? = null,
    onApplyPatch: ((JsonObject) -> Unit)? = null,
    onApplyPrefixEdit: (((List<String>) -> List<String>) -> Unit)? = null,
    onApplyRevokeRule: ((String?) -> Unit)? = null,
) {
    val scope = rememberCoroutineScope()
    val useHoistedState = onRefreshPolicy != null
    var selectedTab by rememberSaveable { mutableIntStateOf(0) }
    var localPolicy by remember { mutableStateOf<AndroidSecurityPolicyState?>(null) }
    var localIsLoading by remember { mutableStateOf(!useHoistedState) }
    var localErrorMessage by remember { mutableStateOf<String?>(null) }
    var newBashPrefix by rememberSaveable { mutableStateOf("") }
    val policy = if (useHoistedState) cachedPolicy else localPolicy
    val isLoading = if (useHoistedState) cachedLoading else localIsLoading
    val errorMessage = if (useHoistedState) cachedError else localErrorMessage
    val commands = remember { Mutex() }

    fun submit(refresh: Boolean = false, command: suspend () -> Result<AndroidSecurityPolicyState>) {
        scope.launch {
            commands.withLock {
                val existing = localPolicy
                if (!refresh && (existing == null || existing.usingLocalFallback)) return@withLock
                val showSpinner = existing == null
                if (showSpinner) localIsLoading = true
                try {
                    command().onSuccess { localPolicy = it; localErrorMessage = null }.onFailure { f ->
                        localErrorMessage = f.localizedMessage ?: f::class.java.simpleName
                        localPolicy = if (refresh) localPolicy ?: AndroidSecurityPolicyState.localFallback()
                        else onLoadPolicy().getOrElse { localPolicy ?: AndroidSecurityPolicyState.localFallback() }
                    }
                } finally { if (showSpinner) localIsLoading = false }
            }
        }
    }
    fun patch(key: String, value: JsonElement) {
        val obj = buildJsonObject { put(key, value) }
        if (onApplyPatch != null) onApplyPatch(obj) else submit { onPatchPolicy(obj) }
    }
    fun editPrefixes(edit: (List<String>) -> List<String>) {
        if (onApplyPrefixEdit != null) onApplyPrefixEdit(edit)
        else submit { onPatchPolicy(buildJsonObject { put("bash_prefixes", JsonArray(edit(localPolicy?.bashPrefixes.orEmpty()).map(::JsonPrimitive))) }) }
    }
    fun revokeRule(ruleId: String?) { if (onApplyRevokeRule != null) onApplyRevokeRule(ruleId) else submit { onRevokeRule(ruleId) } }
    fun reload() { if (onRefreshPolicy != null) onRefreshPolicy() else submit(true, onLoadPolicy) }
    LaunchedEffect(Unit) { reload() }

    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
        NolaSlidingTabs(
            items = permissionTabs.indices.toList(),
            selected = selectedTab,
            title = { stringResource(permissionTabs[it]) },
            tag = { "permissions.tab.$it" },
        ) { selectedTab = it }
        if (isLoading && policy == null) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (!errorMessage.isNullOrBlank() || policy?.usingLocalFallback == true) Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).padding(start = NolaSpacing.xs), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
                if (policy?.usingLocalFallback == true) Text(stringResource(R.string.permissions_offline_fallback),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (!errorMessage.isNullOrBlank()) Text(errorMessage, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            }
            TextButton({ reload() }) { Text(stringResource(R.string.common_retry)) }
        }
        val resolvedPolicy = policy
        if (resolvedPolicy == null || resolvedPolicy.usingLocalFallback) return@Column
        when (selectedTab) {
            0 -> DataBoundaryTab(
                resolvedPolicy,
                onSelectPiiMode = { patch("pii_redaction_mode", JsonPrimitive(it.wireValue)) },
                onToggleAutoRecall = { patch("auto_recall_memory_default", JsonPrimitive(it)) },
                onToggleRetrieval = { patch("retrieval_default", buildJsonObject { put("mode", if (it) "auto" else "off") }) },
                onSelectConnectionTier = { id, tier -> patch("connection_trust_tiers", buildJsonObject { put(id, tier.wireValue) }) },
                onToggleDataSourceCloud = { id, allow -> patch("data_source_privacy", buildJsonObject { put(id, if (allow) "allow-cloud-context" else "local-only") }) },
            )
            1 -> ToolPermissionsTab(
                resolvedPolicy,
                onSelectProfile = { patch("default_permission_profile", JsonPrimitive(it.wireValue)) },
                onToggleLocalDevTools = { patch("enable_local_dev_tools", JsonPrimitive(it)) },
                onSelectDomainDecision = { d, dec -> patch("domain_policies", buildJsonObject { put(d.wireKey, dec.wireValue) }) },
            )
            else -> SavedRulesTab(
                resolvedPolicy, newBashPrefix, { newBashPrefix = it }, ::revokeRule, { revokeRule(null) },
                onAddBashPrefix = {
                    val trimmed = newBashPrefix.trim()
                    if (trimmed.isNotEmpty()) editPrefixes { (it + trimmed).distinct() }
                    newBashPrefix = ""
                },
                onRemoveBashPrefix = { p -> editPrefixes { it.filterNot { item -> item == p } } },
            )
        }
    }
}

private val permissionTabs = listOf(R.string.permissions_tab_data_boundary, R.string.permissions_tab_tool_permissions, R.string.permissions_tab_saved_rules)

@Composable
private fun GroupNote(text: String) = Text(
    text, Modifier.padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
)

@Composable
private fun DataBoundaryTab(
    policy: AndroidSecurityPolicyState,
    onSelectPiiMode: (AndroidPiiRedactionMode) -> Unit,
    onToggleAutoRecall: (Boolean) -> Unit,
    onToggleRetrieval: (Boolean) -> Unit,
    onSelectConnectionTier: (String, AndroidDataTrustTier) -> Unit,
    onToggleDataSourceCloud: (String, Boolean) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.mxl)) {
        NolaGroup(stringResource(R.string.permissions_section_pii_memory)) {
            NolaChoiceRow(stringResource(R.string.permissions_pii_label), policy.piiRedactionMode,
                AndroidPiiRedactionMode.entries.map { it to stringResource(it.titleRes) }, onSelectPiiMode)
            NolaGroupDivider()
            NolaToggleRow(stringResource(R.string.permissions_memory_auto_recall), policy.autoRecallMemoryDefault, onToggleAutoRecall, detail = stringResource(R.string.permissions_memory_auto_recall_detail))
            NolaGroupDivider()
            NolaToggleRow(stringResource(R.string.permissions_retrieval_default), policy.retrievalDefaultEnabled, onToggleRetrieval, detail = stringResource(R.string.permissions_retrieval_default_detail))
        }
        if (policy.connections.isNotEmpty()) NolaGroup(stringResource(R.string.permissions_section_trust_tiers)) {
            GroupNote(stringResource(R.string.permissions_trust_tiers_desc))
            policy.connections.forEach { entry ->
                NolaGroupDivider()
                NolaChoiceRow(entry.displayName, entry.trustTier, AndroidDataTrustTier.entries.map { it to stringResource(it.titleRes) },
                    { onSelectConnectionTier(entry.id, it) }, detail = entry.endpoint)
            }
        }
        NolaGroup(stringResource(R.string.permissions_section_data_sources)) {
            if (policy.dataSources.isEmpty()) GroupNote(stringResource(R.string.permissions_data_sources_empty))
            policy.dataSources.forEachIndexed { idx, src ->
                if (idx > 0) NolaGroupDivider()
                NolaToggleRow(src.name, src.allowCloudContext, { onToggleDataSourceCloud(src.id, it) },
                    detail = stringResource(if (src.allowCloudContext) R.string.permissions_data_source_allow_cloud else R.string.permissions_data_source_local_only))
            }
        }
    }
}

@Composable
private fun ToolPermissionsTab(
    policy: AndroidSecurityPolicyState,
    onSelectProfile: (AndroidUnifiedPermissionProfile) -> Unit,
    onToggleLocalDevTools: (Boolean) -> Unit,
    onSelectDomainDecision: (AndroidToolCapabilityDomain, AndroidToolDomainDecision) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.mxl)) {
        NolaGroup {
            NolaChoiceRow(stringResource(R.string.permissions_section_default_profile), policy.defaultPermissionProfile,
                AndroidUnifiedPermissionProfile.entries.map { it to stringResource(it.titleRes) }, onSelectProfile,
                detail = stringResource(policy.defaultPermissionProfile.detailRes))
            NolaGroupDivider()
            NolaToggleRow(stringResource(R.string.permissions_local_dev_tools), policy.enableLocalDevTools, onToggleLocalDevTools, detail = stringResource(R.string.permissions_local_dev_tools_detail))
        }
        NolaGroup(stringResource(R.string.permissions_section_domain_matrix)) {
            AndroidToolCapabilityDomain.entries.forEachIndexed { idx, domain ->
                if (idx > 0) NolaGroupDivider(inset = 50.dp)
                NolaChoiceRow(stringResource(domain.titleRes), policy.domainDecisions[domain] ?: AndroidToolDomainDecision.Ask,
                    AndroidToolDomainDecision.entries.map { it to stringResource(it.titleRes) }, { onSelectDomainDecision(domain, it) },
                    detail = stringResource(domain.detailRes), icon = domain.icon)
            }
        }
    }
}

@Composable
private fun SavedRulesTab(
    policy: AndroidSecurityPolicyState, newBashPrefix: String, onNewBashPrefixChange: (String) -> Unit,
    onRevokeRule: (String) -> Unit, onClearAllRules: () -> Unit, onAddBashPrefix: () -> Unit, onRemoveBashPrefix: (String) -> Unit,
) {
    val mono = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace)
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.mxl)) {
        NolaGroup(stringResource(R.string.permissions_section_saved_rules)) {
            if (policy.savedRules.isEmpty()) GroupNote(stringResource(R.string.permissions_saved_rules_empty))
            policy.savedRules.forEachIndexed { idx, rule ->
                if (idx > 0) NolaGroupDivider()
                Row(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).padding(vertical = NolaSpacing.sm)) {
                        Text(rule.toolPattern, style = mono)
                        if (!rule.resourcePattern.isNullOrBlank()) Text(rule.resourcePattern, style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                    TextButton({ onRevokeRule(rule.id) }) { Text(stringResource(R.string.permissions_revoke_rule), color = MaterialTheme.colorScheme.error) }
                }
            }
            if (policy.savedRules.isNotEmpty()) {
                NolaGroupDivider()
                SettingsActionRow(stringResource(R.string.permissions_clear_all_rules), NolaIcons.Trash, onClick = onClearAllRules)
            }
        }
        NolaGroup(stringResource(R.string.permissions_section_bash_prefixes)) {
            GroupNote(stringResource(R.string.permissions_bash_prefixes_detail))
            policy.bashPrefixes.forEach { prefix ->
                NolaGroupDivider()
                Row(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
                    Text(prefix, style = mono, modifier = Modifier.weight(1f))
                    IconButton({ onRemoveBashPrefix(prefix) }) {
                        Icon(NolaIcons.Close, stringResource(R.string.permissions_remove), Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
            NolaGroupDivider()
            Row(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
                BasicTextField(
                    newBashPrefix, onNewBashPrefixChange, Modifier.weight(1f).heightIn(min = NolaSize.rowCompact), singleLine = true,
                    textStyle = mono.copy(color = MaterialTheme.colorScheme.onSurface), cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done), keyboardActions = KeyboardActions(onDone = { onAddBashPrefix() }),
                ) { field ->
                    Box(Modifier.heightIn(min = NolaSize.rowCompact), contentAlignment = Alignment.CenterStart) {
                        if (newBashPrefix.isEmpty()) Text(stringResource(R.string.permissions_bash_prefixes_placeholder), style = mono, color = NolaColors.inkMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        field()
                    }
                }
                IconButton(onAddBashPrefix, enabled = newBashPrefix.isNotBlank()) { Icon(NolaIcons.Plus, stringResource(R.string.permissions_add), Modifier.size(20.dp)) }
            }
        }
    }
}
