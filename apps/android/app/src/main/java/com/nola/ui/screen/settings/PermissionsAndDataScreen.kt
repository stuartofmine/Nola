// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.settings

import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Extension
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.Public
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaSectionTitle
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.NolaSwitch
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

enum class AndroidDataTrustTier(
    val wireValue: String,
    @StringRes val titleRes: Int,
    @StringRes val detailRes: Int,
) {
    LocalTrusted(
        "local_trusted",
        R.string.permissions_tier_local_trusted,
        R.string.permissions_tier_local_trusted_detail,
    ),
    ControlledCloud(
        "controlled_cloud",
        R.string.permissions_tier_controlled_cloud,
        R.string.permissions_tier_controlled_cloud_detail,
    ),
    StrictIsolated(
        "strict_isolated",
        R.string.permissions_tier_strict_isolated,
        R.string.permissions_tier_strict_isolated_detail,
    );

    companion object {
        fun fromWire(raw: String?): AndroidDataTrustTier =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: ControlledCloud
    }
}

enum class AndroidPiiRedactionMode(
    val wireValue: String,
    @StringRes val titleRes: Int,
) {
    Auto("auto", R.string.permissions_pii_auto),
    Always("always", R.string.permissions_pii_always),
    Never("never", R.string.permissions_pii_never);

    companion object {
        fun fromWire(raw: String?): AndroidPiiRedactionMode =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: Auto
    }
}

enum class AndroidUnifiedPermissionProfile(
    val wireValue: String,
    @StringRes val titleRes: Int,
    @StringRes val detailRes: Int,
) {
    Cautious(
        "cautious",
        R.string.permissions_profile_cautious,
        R.string.permissions_profile_cautious_detail,
    ),
    WorkspaceAuto(
        "workspace_auto",
        R.string.permissions_profile_workspace_auto,
        R.string.permissions_profile_workspace_auto_detail,
    ),
    AllowAll(
        "allow_all",
        R.string.permissions_profile_allow_all,
        R.string.permissions_profile_allow_all_detail,
    );

    companion object {
        fun fromWire(raw: String?): AndroidUnifiedPermissionProfile =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: WorkspaceAuto
    }
}

enum class AndroidToolDomainDecision(
    val wireValue: String,
    @StringRes val titleRes: Int,
) {
    Allow("allow", R.string.permissions_decision_allow),
    Ask("ask", R.string.permissions_decision_ask),
    Deny("deny", R.string.permissions_decision_deny);

    companion object {
        fun fromWire(raw: String?): AndroidToolDomainDecision =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: Ask
    }
}

enum class AndroidToolCapabilityDomain(
    val wireKey: String,
    @StringRes val titleRes: Int,
    @StringRes val detailRes: Int,
    val icon: ImageVector,
) {
    Files(
        "files",
        R.string.permissions_domain_files,
        R.string.permissions_domain_files_detail,
        Icons.Filled.Description,
    ),
    Shell(
        "shell",
        R.string.permissions_domain_shell,
        R.string.permissions_domain_shell_detail,
        Icons.Filled.Terminal,
    ),
    Network(
        "network",
        R.string.permissions_domain_network,
        R.string.permissions_domain_network_detail,
        Icons.Filled.Public,
    ),
    Mcp(
        "mcp",
        R.string.permissions_domain_mcp,
        R.string.permissions_domain_mcp_detail,
        Icons.Filled.Extension,
    ),
    BrowserDesktop(
        "browser_desktop",
        R.string.permissions_domain_browser_desktop,
        R.string.permissions_domain_browser_desktop_detail,
        Icons.Filled.Computer,
    ),
    ExternalAgents(
        "external_agents",
        R.string.permissions_domain_external_agents,
        R.string.permissions_domain_external_agents_detail,
        Icons.Filled.Memory,
    );
}

data class AndroidSecurityConnectionTrustEntry(
    val id: String,
    val displayName: String,
    val endpoint: String = "",
    val isLocalOrLan: Boolean = false,
    val trustTier: AndroidDataTrustTier = AndroidDataTrustTier.ControlledCloud,
)

data class AndroidSecurityDataSourceDisclosure(
    val id: String,
    val name: String,
    val kind: String = "http",
    val allowCloudContext: Boolean = false,
)

data class AndroidSavedPermissionRule(
    val id: String,
    val action: String,
    val toolPattern: String,
    val resourcePattern: String? = null,
    val source: String? = null,
)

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
    val connections: List<AndroidSecurityConnectionTrustEntry> = defaultExternalConnections(),
    val dataSources: List<AndroidSecurityDataSourceDisclosure> = emptyList(),
    val savedRules: List<AndroidSavedPermissionRule> = emptyList(),
    val bashPrefixes: List<String> = emptyList(),
    val usingLocalFallback: Boolean = false,
) {
    companion object {
        fun defaultExternalConnections(): List<AndroidSecurityConnectionTrustEntry> = listOf(
            AndroidSecurityConnectionTrustEntry("external:codex", "Codex", trustTier = AndroidDataTrustTier.ControlledCloud),
            AndroidSecurityConnectionTrustEntry("external:claude_code", "Claude Code", trustTier = AndroidDataTrustTier.ControlledCloud),
            AndroidSecurityConnectionTrustEntry("external:antigravity", "Antigravity", trustTier = AndroidDataTrustTier.ControlledCloud),
            AndroidSecurityConnectionTrustEntry("external:opencode", "OpenCode", trustTier = AndroidDataTrustTier.ControlledCloud),
        )

        fun localFallback(
            permissionProfileWire: String? = null,
        ): AndroidSecurityPolicyState = AndroidSecurityPolicyState(
            defaultPermissionProfile = AndroidUnifiedPermissionProfile.fromWire(permissionProfileWire),
            usingLocalFallback = true,
        )
    }
}

/** Pure Kotlin JSON codec for Rust Core `SecurityPolicySnapshot` (`schema_version = 1`). */
object AndroidSecurityPolicyCodec {

    fun decode(element: JsonElement): AndroidSecurityPolicyState? {
        val root = element as? JsonObject ?: return null
        val dataBoundary = root["data_boundary"] as? JsonObject
        val toolPolicy = root["tool_policy"] as? JsonObject
        val savedRulesObj = root["saved_rules"] as? JsonObject

        val piiMode = AndroidPiiRedactionMode.fromWire(
            dataBoundary?.stringOrNull("pii_redaction_mode") ?: root.stringOrNull("pii_redaction_mode"),
        )
        val autoRecall = dataBoundary?.boolOrNull("auto_recall_memory_default")
            ?: root.boolOrNull("auto_recall_memory_default")
            ?: false
        val retrievalRaw = dataBoundary?.get("retrieval_default")
            ?: dataBoundary?.get("assistant_retrieval_default")
            ?: root["retrieval_default"]
            ?: root["assistant_retrieval_default"]
        val retrievalEnabled = when (retrievalRaw) {
            is JsonPrimitive -> retrievalRaw.booleanOrNull ?: true
            is JsonObject -> {
                val mode = retrievalRaw.stringOrNull("mode")?.trim()?.lowercase()
                if (mode != null) {
                    mode != "off" && mode != "disabled" && mode != "never"
                } else {
                    retrievalRaw.boolOrNull("enabled") ?: true
                }
            }
            else -> true
        }

        val tierOverrides = (dataBoundary?.get("connection_trust_tiers") as? JsonObject)
            ?.mapNotNull { (k, v) -> (v as? JsonPrimitive)?.contentOrNull?.let { k to AndroidDataTrustTier.fromWire(it) } }
            ?.toMap()
            .orEmpty()

        val decodedConnections = (dataBoundary?.get("connections") as? JsonArray)?.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val id = obj.stringOrNull("id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val name = obj.stringOrNull("display_name")?.takeIf { it.isNotBlank() } ?: id
            val endpoint = obj.stringOrNull("endpoint").orEmpty()
            val isLocal = obj.boolOrNull("is_local_or_lan") ?: false
            val tier = tierOverrides[id]
                ?: AndroidDataTrustTier.fromWire(obj.stringOrNull("trust_tier"))
            AndroidSecurityConnectionTrustEntry(
                id = id,
                displayName = name,
                endpoint = endpoint,
                isLocalOrLan = isLocal,
                trustTier = tier,
            )
        }.orEmpty()

        val connections = if (decodedConnections.isNotEmpty()) {
            decodedConnections
        } else {
            AndroidSecurityPolicyState.defaultExternalConnections().map { entry ->
                entry.copy(trustTier = tierOverrides[entry.id] ?: entry.trustTier)
            }
        }

        val dataSources = (dataBoundary?.get("data_sources") as? JsonArray)?.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val id = obj.stringOrNull("id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val name = obj.stringOrNull("name")?.takeIf { it.isNotBlank() } ?: id
            val kind = obj.stringOrNull("kind").orEmpty().ifBlank { "http" }
            val privacy = obj.stringOrNull("privacy").orEmpty()
            AndroidSecurityDataSourceDisclosure(
                id = id,
                name = name,
                kind = kind,
                allowCloudContext = privacy.equals("allow-cloud-context", ignoreCase = true),
            )
        }.orEmpty()

        val profile = AndroidUnifiedPermissionProfile.fromWire(
            toolPolicy?.stringOrNull("default_permission_profile")
                ?: root.stringOrNull("default_permission_profile"),
        )
        val localDevTools = toolPolicy?.boolOrNull("enable_local_dev_tools")
            ?: root.boolOrNull("enable_local_dev_tools")
            ?: true

        val rawDomains = (toolPolicy?.get("domain_policies") as? JsonObject)
            ?: (root["domain_policies"] as? JsonObject)
        val domainDecisions = AndroidToolCapabilityDomain.entries.associateWith { domain ->
            val raw = rawDomains?.stringOrNull(domain.wireKey)
            if (raw != null) {
                AndroidToolDomainDecision.fromWire(raw)
            } else {
                when (domain) {
                    AndroidToolCapabilityDomain.Network,
                    AndroidToolCapabilityDomain.ExternalAgents -> AndroidToolDomainDecision.Allow
                    else -> AndroidToolDomainDecision.Ask
                }
            }
        }

        val savedRules = (savedRulesObj?.get("permission_rules") as? JsonArray)?.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val id = obj.stringOrNull("id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val toolPattern = obj.stringOrNull("tool_pattern")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val action = obj.stringOrNull("action").orEmpty().ifBlank { "allow" }
            val resourcePattern = obj.stringOrNull("resource_pattern")?.takeIf { it.isNotBlank() }
            val source = obj.stringOrNull("source")?.takeIf { it.isNotBlank() }
            AndroidSavedPermissionRule(
                id = id,
                action = action,
                toolPattern = toolPattern,
                resourcePattern = resourcePattern,
                source = source,
            )
        }.orEmpty()

        val bashPrefixes = (savedRulesObj?.get("bash_prefixes") as? JsonArray)
            ?.mapNotNull { (it as? JsonPrimitive)?.contentOrNull?.trim()?.takeIf(String::isNotEmpty) }
            .orEmpty()

        return AndroidSecurityPolicyState(
            defaultPermissionProfile = profile,
            piiRedactionMode = piiMode,
            autoRecallMemoryDefault = autoRecall,
            retrievalDefaultEnabled = retrievalEnabled,
            enableLocalDevTools = localDevTools,
            domainDecisions = domainDecisions,
            connections = connections,
            dataSources = dataSources,
            savedRules = savedRules,
            bashPrefixes = bashPrefixes,
            usingLocalFallback = false,
        )
    }

    fun patchCommand(patch: JsonObject): JsonObject = buildJsonObject {
        put("type", "security_policy_patch")
        put("input", patch)
        for ((k, v) in patch) {
            put(k, v)
        }
    }

    fun revokeRuleCommand(ruleId: String?): JsonObject = buildJsonObject {
        put("type", "security_policy_revoke_rule")
        if (!ruleId.isNullOrBlank()) {
            put("rule_id", ruleId)
        }
    }

    private fun JsonObject.stringOrNull(key: String): String? =
        (this[key] as? JsonPrimitive)?.contentOrNull

    private fun JsonObject.boolOrNull(key: String): Boolean? =
        (this[key] as? JsonPrimitive)?.booleanOrNull
}

@Composable
fun PermissionsAndDataScreen(
    onLoadPolicy: suspend () -> Result<AndroidSecurityPolicyState>,
    onPatchPolicy: suspend (JsonObject) -> Result<AndroidSecurityPolicyState>,
    onRevokeRule: suspend (String?) -> Result<AndroidSecurityPolicyState>,
    modifier: Modifier = Modifier,
) {
    PermissionsAndDataSection(
        onLoadPolicy = onLoadPolicy,
        onPatchPolicy = onPatchPolicy,
        onRevokeRule = onRevokeRule,
        modifier = modifier,
    )
}

@Composable
fun PermissionsAndDataSection(
    onLoadPolicy: suspend () -> Result<AndroidSecurityPolicyState>,
    onPatchPolicy: suspend (JsonObject) -> Result<AndroidSecurityPolicyState>,
    onRevokeRule: suspend (String?) -> Result<AndroidSecurityPolicyState>,
    modifier: Modifier = Modifier,
) {
    val scope = rememberCoroutineScope()
    var selectedTab by rememberSaveable { mutableIntStateOf(0) }
    var policy by remember { mutableStateOf(AndroidSecurityPolicyState.localFallback()) }
    var isLoading by remember { mutableStateOf(true) }
    var errorMessage by remember { mutableStateOf<String?>(null) }
    var newBashPrefix by rememberSaveable { mutableStateOf("") }

    fun reload() {
        scope.launch {
            isLoading = true
            onLoadPolicy()
                .onSuccess {
                    policy = it
                    errorMessage = null
                }
                .onFailure { failure ->
                    policy = AndroidSecurityPolicyState.localFallback()
                    errorMessage = failure.localizedMessage ?: failure.message ?: failure::class.java.simpleName
                }
            isLoading = false
        }
    }

    fun applyPatch(optimistic: (AndroidSecurityPolicyState) -> AndroidSecurityPolicyState, patch: JsonObject) {
        val previous = policy
        policy = optimistic(policy)
        scope.launch {
            onPatchPolicy(patch)
                .onSuccess {
                    policy = it
                    errorMessage = null
                }
                .onFailure { err ->
                    errorMessage = err.localizedMessage ?: err.message ?: err::class.java.simpleName
                    onLoadPolicy()
                        .onSuccess { reloaded -> policy = reloaded }
                        .onFailure { policy = previous }
                }
        }
    }

    LaunchedEffect(Unit) { reload() }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
    ) {
        NolaCard(plain = true) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Filled.Shield,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(20.dp),
                )
                Spacer(Modifier.width(8.dp))
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.settings_permissions_and_data),
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        text = stringResource(R.string.permissions_subtitle),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (isLoading) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                } else {
                    IconButton(onClick = { reload() }, modifier = Modifier.size(32.dp)) {
                        Icon(
                            imageVector = Icons.Filled.Refresh,
                            contentDescription = stringResource(R.string.common_retry),
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }

            if (policy.usingLocalFallback) {
                Spacer(Modifier.height(6.dp))
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = stringResource(R.string.permissions_offline_fallback),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    )
                }
            }

            if (!errorMessage.isNullOrBlank()) {
                Spacer(Modifier.height(6.dp))
                Text(
                    text = errorMessage.orEmpty(),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }

            Spacer(Modifier.height(10.dp))
            PermissionsSegmentedTabs(
                selectedIndex = selectedTab,
                onSelect = { selectedTab = it },
            )
        }

        when (selectedTab) {
            0 -> DataBoundaryTab(
                policy = policy,
                onSelectPiiMode = { mode ->
                    applyPatch(
                        optimistic = { it.copy(piiRedactionMode = mode) },
                        patch = buildJsonObject { put("pii_redaction_mode", mode.wireValue) },
                    )
                },
                onToggleAutoRecall = { enabled ->
                    applyPatch(
                        optimistic = { it.copy(autoRecallMemoryDefault = enabled) },
                        patch = buildJsonObject { put("auto_recall_memory_default", enabled) },
                    )
                },
                onToggleRetrieval = { enabled ->
                    applyPatch(
                        optimistic = { it.copy(retrievalDefaultEnabled = enabled) },
                        patch = buildJsonObject {
                            put("retrieval_default", buildJsonObject { put("mode", if (enabled) "auto" else "off") })
                        },
                    )
                },
                onSelectConnectionTier = { id, tier ->
                    val nextConnections = policy.connections.map {
                        if (it.id == id) it.copy(trustTier = tier) else it
                    }
                    applyPatch(
                        optimistic = { it.copy(connections = nextConnections) },
                        patch = buildJsonObject {
                            put(
                                "connection_trust_tiers",
                                buildJsonObject {
                                    nextConnections.forEach { put(it.id, it.trustTier.wireValue) }
                                },
                            )
                        },
                    )
                },
                onToggleDataSourceCloud = { id, allowCloud ->
                    val nextSources = policy.dataSources.map {
                        if (it.id == id) it.copy(allowCloudContext = allowCloud) else it
                    }
                    applyPatch(
                        optimistic = { it.copy(dataSources = nextSources) },
                        patch = buildJsonObject {
                            put(
                                "data_source_privacy",
                                buildJsonObject {
                                    put(id, if (allowCloud) "allow-cloud-context" else "local-only")
                                },
                            )
                        },
                    )
                },
            )
            1 -> ToolPermissionsTab(
                policy = policy,
                onSelectProfile = { profile ->
                    applyPatch(
                        optimistic = { it.copy(defaultPermissionProfile = profile) },
                        patch = buildJsonObject { put("default_permission_profile", profile.wireValue) },
                    )
                },
                onToggleLocalDevTools = { enabled ->
                    applyPatch(
                        optimistic = { it.copy(enableLocalDevTools = enabled) },
                        patch = buildJsonObject { put("enable_local_dev_tools", enabled) },
                    )
                },
                onSelectDomainDecision = { domain, decision ->
                    val nextDomains = policy.domainDecisions.toMutableMap().apply {
                        put(domain, decision)
                    }
                    applyPatch(
                        optimistic = { it.copy(domainDecisions = nextDomains) },
                        patch = buildJsonObject {
                            put(
                                "domain_policies",
                                buildJsonObject { put(domain.wireKey, decision.wireValue) },
                            )
                        },
                    )
                },
            )
            else -> SavedRulesTab(
                policy = policy,
                newBashPrefix = newBashPrefix,
                onNewBashPrefixChange = { newBashPrefix = it },
                onRevokeRule = { ruleId ->
                    val previous = policy
                    policy = policy.copy(savedRules = policy.savedRules.filterNot { it.id == ruleId })
                    scope.launch {
                        onRevokeRule(ruleId)
                            .onSuccess {
                                policy = it
                                errorMessage = null
                            }
                            .onFailure { err ->
                                errorMessage = err.localizedMessage ?: err.message ?: err::class.java.simpleName
                                onLoadPolicy()
                                    .onSuccess { reloaded -> policy = reloaded }
                                    .onFailure { policy = previous }
                            }
                    }
                },
                onClearAllRules = {
                    val previous = policy
                    policy = policy.copy(savedRules = emptyList())
                    scope.launch {
                        onRevokeRule(null)
                            .onSuccess {
                                policy = it
                                errorMessage = null
                            }
                            .onFailure { err ->
                                errorMessage = err.localizedMessage ?: err.message ?: err::class.java.simpleName
                                onLoadPolicy()
                                    .onSuccess { reloaded -> policy = reloaded }
                                    .onFailure { policy = previous }
                            }
                    }
                },
                onAddBashPrefix = {
                    val trimmed = newBashPrefix.trim()
                    if (trimmed.isNotEmpty() && trimmed !in policy.bashPrefixes) {
                        val nextPrefixes = policy.bashPrefixes + trimmed
                        newBashPrefix = ""
                        applyPatch(
                            optimistic = { it.copy(bashPrefixes = nextPrefixes) },
                            patch = buildJsonObject {
                                put("bash_prefixes", JsonArray(nextPrefixes.map(::JsonPrimitive)))
                            },
                        )
                    } else {
                        newBashPrefix = ""
                    }
                },
                onRemoveBashPrefix = { prefix ->
                    val nextPrefixes = policy.bashPrefixes.filterNot { it == prefix }
                    applyPatch(
                        optimistic = { it.copy(bashPrefixes = nextPrefixes) },
                        patch = buildJsonObject {
                            put("bash_prefixes", JsonArray(nextPrefixes.map(::JsonPrimitive)))
                        },
                    )
                },
            )
        }
    }
}

@Composable
private fun PermissionsSegmentedTabs(
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
) {
    val tabs = listOf(
        R.string.permissions_tab_data_boundary,
        R.string.permissions_tab_tool_permissions,
        R.string.permissions_tab_saved_rules,
    )
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(4.dp)
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            tabs.forEachIndexed { index, titleRes ->
                val selected = index == selectedIndex
                Surface(
                    shape = RoundedCornerShape(9.dp),
                    color = if (selected) MaterialTheme.colorScheme.surface else androidx.compose.ui.graphics.Color.Transparent,
                    shadowElevation = if (selected) 1.dp else 0.dp,
                    modifier = Modifier
                        .clip(RoundedCornerShape(9.dp))
                        .clickable { onSelect(index) },
                ) {
                    Box(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = stringResource(titleRes),
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                            color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                }
            }
        }
    }
}

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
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
        // PII Redaction & Memory Defaults
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_pii_memory))
            Text(
                text = stringResource(R.string.permissions_pii_label),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(6.dp))
            androidx.compose.foundation.layout.FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                AndroidPiiRedactionMode.entries.forEach { mode ->
                    val selected = policy.piiRedactionMode == mode
                    FilterChip(
                        selected = selected,
                        shape = CircleShape,
                        colors = com.nola.ui.components.nolaChoiceChipColors(),
                        border = com.nola.ui.components.nolaChoiceChipBorder(enabled = true, selected = selected),
                        onClick = { onSelectPiiMode(mode) },
                        label = { Text(stringResource(mode.titleRes), maxLines = 1) },
                    )
                }
            }
            HorizontalDivider(
                modifier = Modifier.padding(vertical = 8.dp),
                color = NolaColors.hairlineBorder,
            )
            PolicySwitchRow(
                title = stringResource(R.string.permissions_memory_auto_recall),
                subtitle = stringResource(R.string.permissions_memory_auto_recall_detail),
                checked = policy.autoRecallMemoryDefault,
                onCheckedChange = onToggleAutoRecall,
            )
            HorizontalDivider(
                modifier = Modifier.padding(vertical = 6.dp),
                color = NolaColors.hairlineBorder,
            )
            PolicySwitchRow(
                title = stringResource(R.string.permissions_retrieval_default),
                subtitle = stringResource(R.string.permissions_retrieval_default_detail),
                checked = policy.retrievalDefaultEnabled,
                onCheckedChange = onToggleRetrieval,
            )
        }

        // Data Trust Tiers per Connection / External Agent
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_trust_tiers))
            Text(
                text = stringResource(R.string.permissions_trust_tiers_desc),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(bottom = 8.dp),
            )
            policy.connections.forEachIndexed { idx, entry ->
                if (idx > 0) {
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = 8.dp),
                        color = NolaColors.hairlineBorder,
                    )
                }
                Column(modifier = Modifier.fillMaxWidth()) {
                    Text(
                        text = entry.displayName,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.Medium,
                    )
                    if (entry.endpoint.isNotBlank()) {
                        Text(
                            text = entry.endpoint,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Spacer(Modifier.height(6.dp))
                    androidx.compose.foundation.layout.FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AndroidDataTrustTier.entries.forEach { tier ->
                            val selected = entry.trustTier == tier
                            FilterChip(
                                selected = selected,
                                shape = CircleShape,
                                colors = com.nola.ui.components.nolaChoiceChipColors(),
                                border = com.nola.ui.components.nolaChoiceChipBorder(enabled = true, selected = selected),
                                onClick = { onSelectConnectionTier(entry.id, tier) },
                                label = { Text(stringResource(tier.titleRes), maxLines = 1) },
                            )
                        }
                    }
                    Text(
                        text = stringResource(entry.trustTier.detailRes),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }

        // Data-Source Cloud Disclosure
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_data_sources))
            if (policy.dataSources.isEmpty()) {
                Text(
                    text = stringResource(R.string.permissions_data_sources_empty),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                policy.dataSources.forEachIndexed { idx, source ->
                    if (idx > 0) {
                        HorizontalDivider(
                            modifier = Modifier.padding(vertical = 6.dp),
                            color = NolaColors.hairlineBorder,
                        )
                    }
                    PolicySwitchRow(
                        title = source.name,
                        subtitle = stringResource(
                            if (source.allowCloudContext) R.string.permissions_data_source_allow_cloud
                            else R.string.permissions_data_source_local_only,
                        ),
                        checked = source.allowCloudContext,
                        onCheckedChange = { onToggleDataSourceCloud(source.id, it) },
                    )
                }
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
        // Default Permission Mode + Local Dev Tools
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_default_profile))
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                AndroidUnifiedPermissionProfile.entries.forEach { profile ->
                    val selected = policy.defaultPermissionProfile == profile
                    FilterChip(
                        selected = selected,
                        shape = CircleShape,
                        colors = com.nola.ui.components.nolaChoiceChipColors(),
                        border = com.nola.ui.components.nolaChoiceChipBorder(enabled = true, selected = selected),
                        onClick = { onSelectProfile(profile) },
                        label = { Text(stringResource(profile.titleRes), maxLines = 1) },
                    )
                }
            }
            Spacer(Modifier.height(4.dp))
            Text(
                text = stringResource(policy.defaultPermissionProfile.detailRes),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            HorizontalDivider(
                modifier = Modifier.padding(vertical = 8.dp),
                color = NolaColors.hairlineBorder,
            )
            PolicySwitchRow(
                title = stringResource(R.string.permissions_local_dev_tools),
                subtitle = stringResource(R.string.permissions_local_dev_tools_detail),
                checked = policy.enableLocalDevTools,
                onCheckedChange = onToggleLocalDevTools,
            )
        }

        // 6-Domain Capability Matrix
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_domain_matrix))
            AndroidToolCapabilityDomain.entries.forEachIndexed { idx, domain ->
                if (idx > 0) {
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = 8.dp),
                        color = NolaColors.hairlineBorder,
                    )
                }
                val currentDecision = policy.domainDecisions[domain] ?: AndroidToolDomainDecision.Ask
                Column(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = domain.icon,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(18.dp),
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = stringResource(domain.titleRes),
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                            )
                            Text(
                                text = stringResource(domain.detailRes),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                    Spacer(Modifier.height(6.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AndroidToolDomainDecision.entries.forEach { decision ->
                            val selected = currentDecision == decision
                            FilterChip(
                                selected = selected,
                                shape = CircleShape,
                                colors = com.nola.ui.components.nolaChoiceChipColors(),
                                border = com.nola.ui.components.nolaChoiceChipBorder(enabled = true, selected = selected),
                                onClick = { onSelectDomainDecision(domain, decision) },
                                label = { Text(stringResource(decision.titleRes), maxLines = 1) },
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SavedRulesTab(
    policy: AndroidSecurityPolicyState,
    newBashPrefix: String,
    onNewBashPrefixChange: (String) -> Unit,
    onRevokeRule: (String) -> Unit,
    onClearAllRules: () -> Unit,
    onAddBashPrefix: () -> Unit,
    onRemoveBashPrefix: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
        // Saved "Always Allow" rules
        NolaCard(plain = true) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(modifier = Modifier.weight(1f)) {
                    NolaSectionTitle(title = stringResource(R.string.permissions_section_saved_rules))
                }
                if (policy.savedRules.isNotEmpty()) {
                    TextButton(onClick = onClearAllRules) {
                        Text(
                            text = stringResource(R.string.permissions_clear_all_rules),
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            }
            if (policy.savedRules.isEmpty()) {
                Text(
                    text = stringResource(R.string.permissions_saved_rules_empty),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                policy.savedRules.forEachIndexed { idx, rule ->
                    if (idx > 0) {
                        HorizontalDivider(
                            modifier = Modifier.padding(vertical = 6.dp),
                            color = NolaColors.hairlineBorder,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = rule.toolPattern,
                                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                                fontWeight = FontWeight.Medium,
                            )
                            if (!rule.resourcePattern.isNullOrBlank()) {
                                Text(
                                    text = rule.resourcePattern,
                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                        TextButton(onClick = { onRevokeRule(rule.id) }) {
                            Text(
                                text = stringResource(R.string.permissions_revoke_rule),
                                color = MaterialTheme.colorScheme.error,
                            )
                        }
                    }
                }
            }
        }

        // Allowed Bash Command Prefixes
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.permissions_section_bash_prefixes))
            Text(
                text = stringResource(R.string.permissions_bash_prefixes_detail),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(bottom = 8.dp),
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = newBashPrefix,
                    onValueChange = onNewBashPrefixChange,
                    placeholder = { Text(stringResource(R.string.permissions_bash_prefixes_placeholder)) },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                OutlinedButton(
                    onClick = onAddBashPrefix,
                    enabled = newBashPrefix.trim().isNotEmpty(),
                    shape = RoundedCornerShape(NolaRadius.md),
                ) {
                    Icon(Icons.Filled.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(stringResource(R.string.permissions_add))
                }
            }
            Spacer(Modifier.height(8.dp))
            if (policy.bashPrefixes.isEmpty()) {
                Text(
                    text = stringResource(R.string.permissions_bash_prefixes_empty),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                policy.bashPrefixes.forEachIndexed { idx, prefix ->
                    if (idx > 0) {
                        HorizontalDivider(
                            modifier = Modifier.padding(vertical = 4.dp),
                            color = NolaColors.hairlineBorder,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = prefix,
                            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(
                            onClick = { onRemoveBashPrefix(prefix) },
                            modifier = Modifier.size(32.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Filled.Close,
                                contentDescription = stringResource(R.string.permissions_remove),
                                tint = MaterialTheme.colorScheme.error,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PolicySwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        NolaSwitch(checked = checked, onCheckedChange = onCheckedChange)
    }
}
