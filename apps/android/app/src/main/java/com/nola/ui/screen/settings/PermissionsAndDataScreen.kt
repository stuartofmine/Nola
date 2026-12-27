// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.settings

import androidx.annotation.StringRes
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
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
    Files("files", R.string.permissions_domain_files, R.string.permissions_domain_files_detail, Icons.Filled.Description),
    Shell("shell", R.string.permissions_domain_shell, R.string.permissions_domain_shell_detail, Icons.Filled.Terminal),
    Network("network", R.string.permissions_domain_network, R.string.permissions_domain_network_detail, Icons.Filled.Public),
    Mcp("mcp", R.string.permissions_domain_mcp, R.string.permissions_domain_mcp_detail, Icons.Filled.Extension),
    BrowserDesktop("browser_desktop", R.string.permissions_domain_browser_desktop, R.string.permissions_domain_browser_desktop_detail, Icons.Filled.Computer),
    ExternalAgents("external_agents", R.string.permissions_domain_external_agents, R.string.permissions_domain_external_agents_detail, Icons.Filled.Memory),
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
        NolaCard(plain = true) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Filled.Shield, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.settings_permissions_and_data), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                    Text(stringResource(R.string.permissions_subtitle), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (isLoading && policy == null) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                else IconButton({ reload() }, Modifier.size(32.dp)) { Icon(Icons.Filled.Refresh, stringResource(R.string.common_retry), Modifier.size(18.dp)) }
            }
            if (policy?.usingLocalFallback == true) {
                Spacer(Modifier.height(6.dp))
                Surface(shape = RoundedCornerShape(8.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f), modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.permissions_offline_fallback), style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp))
                }
            }
            if (!errorMessage.isNullOrBlank()) {
                Spacer(Modifier.height(6.dp)); Text(errorMessage, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            }
            Spacer(Modifier.height(10.dp))
            PermissionsSegmentedTabs(selectedTab) { selectedTab = it }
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

@Composable
private fun PermissionsSegmentedTabs(selectedIndex: Int, onSelect: (Int) -> Unit) {
    val tabs = listOf(R.string.permissions_tab_data_boundary, R.string.permissions_tab_tool_permissions, R.string.permissions_tab_saved_rules)
    Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f), modifier = Modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth().padding(4.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            tabs.forEachIndexed { index, titleRes ->
                val selected = index == selectedIndex
                Surface(
                    shape = RoundedCornerShape(9.dp), color = if (selected) MaterialTheme.colorScheme.surface else Color.Transparent,
                    shadowElevation = if (selected) 1.dp else 0.dp, modifier = Modifier.clip(RoundedCornerShape(9.dp)).clickable { onSelect(index) },
                ) {
                    Box(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
                        Text(stringResource(titleRes), style = MaterialTheme.typography.labelMedium, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                            color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, softWrap = false)
                    }
                }
            }
        }
    }
}

@Composable
private fun PolicyDivider(verticalPadding: Dp = 6.dp) =
    HorizontalDivider(Modifier.padding(vertical = verticalPadding), color = NolaColors.hairlineBorder)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DataBoundaryTab(
    policy: AndroidSecurityPolicyState,
    onSelectPiiMode: (AndroidPiiRedactionMode) -> Unit,
    onToggleAutoRecall: (Boolean) -> Unit,
    onToggleRetrieval: (Boolean) -> Unit,
    onSelectConnectionTier: (String, AndroidDataTrustTier) -> Unit,
    onToggleDataSourceCloud: (String, Boolean) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_pii_memory))
            Text(stringResource(R.string.permissions_pii_label), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.height(6.dp))
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                AndroidPiiRedactionMode.entries.forEach { mode ->
                    NolaChoiceFilterChip(policy.piiRedactionMode == mode, { onSelectPiiMode(mode) }, { Text(stringResource(mode.titleRes), maxLines = 1) })
                }
            }
            PolicyDivider(8.dp)
            PolicySwitchRow(stringResource(R.string.permissions_memory_auto_recall), stringResource(R.string.permissions_memory_auto_recall_detail), policy.autoRecallMemoryDefault, onToggleAutoRecall)
            PolicyDivider()
            PolicySwitchRow(stringResource(R.string.permissions_retrieval_default), stringResource(R.string.permissions_retrieval_default_detail), policy.retrievalDefaultEnabled, onToggleRetrieval)
        }
        if (policy.connections.isNotEmpty()) NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_trust_tiers))
            Text(stringResource(R.string.permissions_trust_tiers_desc), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(bottom = 8.dp))
            policy.connections.forEachIndexed { idx, entry ->
                if (idx > 0) PolicyDivider(8.dp)
                Column(Modifier.fillMaxWidth()) {
                    Text(entry.displayName, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                    if (entry.endpoint.isNotBlank()) Text(entry.endpoint, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Spacer(Modifier.height(6.dp))
                    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        AndroidDataTrustTier.entries.forEach { tier ->
                            NolaChoiceFilterChip(entry.trustTier == tier, { onSelectConnectionTier(entry.id, tier) }, { Text(stringResource(tier.titleRes), maxLines = 1) })
                        }
                    }
                    Text(stringResource(entry.trustTier.detailRes), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_data_sources))
            if (policy.dataSources.isEmpty()) {
                Text(stringResource(R.string.permissions_data_sources_empty), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else policy.dataSources.forEachIndexed { idx, src ->
                if (idx > 0) PolicyDivider()
                PolicySwitchRow(src.name, stringResource(if (src.allowCloudContext) R.string.permissions_data_source_allow_cloud else R.string.permissions_data_source_local_only),
                    src.allowCloudContext) { onToggleDataSourceCloud(src.id, it) }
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
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_default_profile))
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AndroidUnifiedPermissionProfile.entries.forEach { p ->
                    NolaChoiceFilterChip(policy.defaultPermissionProfile == p, { onSelectProfile(p) }, { Text(stringResource(p.titleRes), maxLines = 1) })
                }
            }
            Spacer(Modifier.height(4.dp))
            Text(stringResource(policy.defaultPermissionProfile.detailRes), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            PolicyDivider(8.dp)
            PolicySwitchRow(stringResource(R.string.permissions_local_dev_tools), stringResource(R.string.permissions_local_dev_tools_detail), policy.enableLocalDevTools, onToggleLocalDevTools)
        }
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_domain_matrix))
            AndroidToolCapabilityDomain.entries.forEachIndexed { idx, domain ->
                if (idx > 0) PolicyDivider(8.dp)
                val current = policy.domainDecisions[domain] ?: AndroidToolDomainDecision.Ask
                Column(Modifier.fillMaxWidth()) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(domain.icon, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(domain.titleRes), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                            Text(stringResource(domain.detailRes), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    Spacer(Modifier.height(6.dp))
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        AndroidToolDomainDecision.entries.forEach { dec ->
                            NolaChoiceFilterChip(current == dec, { onSelectDomainDecision(domain, dec) }, { Text(stringResource(dec.titleRes), maxLines = 1) }, Modifier.weight(1f))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SavedRulesTab(
    policy: AndroidSecurityPolicyState, newBashPrefix: String, onNewBashPrefixChange: (String) -> Unit,
    onRevokeRule: (String) -> Unit, onClearAllRules: () -> Unit, onAddBashPrefix: () -> Unit, onRemoveBashPrefix: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
        NolaCard(plain = true) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { NolaSectionTitle(title = stringResource(R.string.permissions_section_saved_rules)) }
                if (policy.savedRules.isNotEmpty()) TextButton(onClearAllRules) { Text(stringResource(R.string.permissions_clear_all_rules), color = MaterialTheme.colorScheme.error) }
            }
            if (policy.savedRules.isEmpty()) {
                Text(stringResource(R.string.permissions_saved_rules_empty), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else policy.savedRules.forEachIndexed { idx, rule ->
                if (idx > 0) PolicyDivider()
                Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(rule.toolPattern, style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace), fontWeight = FontWeight.Medium)
                        if (!rule.resourcePattern.isNullOrBlank()) {
                            Text(rule.resourcePattern, style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    TextButton({ onRevokeRule(rule.id) }) { Text(stringResource(R.string.permissions_revoke_rule), color = MaterialTheme.colorScheme.error) }
                }
            }
        }
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_bash_prefixes))
            Text(stringResource(R.string.permissions_bash_prefixes_detail), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(bottom = 8.dp))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(newBashPrefix, onNewBashPrefixChange, Modifier.weight(1f),
                    placeholder = { Text(stringResource(R.string.permissions_bash_prefixes_placeholder)) }, singleLine = true)
                OutlinedButton(onAddBashPrefix, enabled = newBashPrefix.trim().isNotEmpty(), shape = RoundedCornerShape(NolaRadius.md)) {
                    Icon(Icons.Filled.Add, null, Modifier.size(16.dp)); Spacer(Modifier.width(4.dp)); Text(stringResource(R.string.permissions_add))
                }
            }
            Spacer(Modifier.height(8.dp))
            if (policy.bashPrefixes.isEmpty()) {
                Text(stringResource(R.string.permissions_bash_prefixes_empty), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else policy.bashPrefixes.forEachIndexed { idx, prefix ->
                if (idx > 0) PolicyDivider(4.dp)
                Row(Modifier.fillMaxWidth().padding(vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(prefix, style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace), modifier = Modifier.weight(1f))
                    IconButton({ onRemoveBashPrefix(prefix) }, Modifier.size(32.dp)) {
                        Icon(Icons.Filled.Close, stringResource(R.string.permissions_remove), tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }
}

@Composable
private fun PolicySwitchRow(title: String, subtitle: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).padding(end = 12.dp), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        NolaSwitch(checked, onCheckedChange)
    }
}
