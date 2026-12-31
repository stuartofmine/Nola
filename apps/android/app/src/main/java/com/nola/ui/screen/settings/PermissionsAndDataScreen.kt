// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.settings

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.AndroidAgentPermissionMode
import com.nola.ui.components.*
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaIcons
import kotlinx.serialization.json.*

data class ConnectionDataRange(val id: String, val name: String, val endpoint: String, val tier: String)
data class SourceDisclosure(val id: String, val name: String, val allowCloud: Boolean)
data class SavedPermissionRule(
    val id: String, val action: String, val tool: String, val subject: String?,
    val outsideSandbox: Boolean, val oneChat: Boolean, val workspace: String?, val automation: String?, val toolDomain: String?,
)
data class ToolTypeSetting(val domain: String, val decision: String, val choices: List<String>)

/** What Core says about the permission settings (`security_policy_get`). */
data class SecurityPolicyState(
    val mode: AndroidAgentPermissionMode, val piiMode: String, val recallsMemory: Boolean, val devTools: Boolean,
    val toolTypes: List<ToolTypeSetting>, val connections: List<ConnectionDataRange>, val dataSources: List<SourceDisclosure>,
    val rules: List<SavedPermissionRule>, val prefixes: List<String>,
) {
    companion object {
        fun decode(root: JsonObject): SecurityPolicyState {
            val data = root.getValue("data_boundary").jsonObject
            val tools = root.getValue("tool_policy").jsonObject
            val saved = root.getValue("saved_rules").jsonObject
            val decisions = tools.getValue("domain_policies").jsonObject
            val choices = tools.getValue("domain_choices").jsonObject
            return SecurityPolicyState(
                mode = AndroidAgentPermissionMode.fromWireValue(tools.text("default_permission_profile")),
                piiMode = data.text("pii_redaction_mode"),
                recallsMemory = data.getValue("auto_recall_memory_default").jsonPrimitive.boolean,
                devTools = tools.getValue("enable_local_dev_tools").jsonPrimitive.boolean,
                toolTypes = toolTypeIcons.keys.filter(decisions::containsKey).map { domain ->
                    ToolTypeSetting(domain, decisions.text(domain), choices.getValue(domain).jsonArray.map { it.jsonPrimitive.content })
                },
                connections = data.rows("connections").map { ConnectionDataRange(it.text("id"), it.text("display_name"), it.optional("endpoint").orEmpty(), it.text("trust_tier")) },
                dataSources = data.rows("data_sources").map { SourceDisclosure(it.text("id"), it.text("name"), it.text("privacy") == "allow-cloud-context") },
                rules = saved.rows("permission_rules").map { rule ->
                    val covers = rule.getValue("covers").jsonObject
                    fun JsonObject.flag(key: String) = getValue(key).jsonPrimitive.boolean
                    SavedPermissionRule(rule.text("id"), rule.text("action"), rule.text("tool_pattern"),
                        covers.optional("subject")?.let { if (covers.flag("prefix")) "$it …" else it },
                        covers.flag("outside_sandbox"), covers.flag("one_chat"),
                        covers.optional("workspace"), covers.optional("automation"), covers.optional("tool_domain"))
                },
                prefixes = saved.getValue("bash_prefixes").jsonArray.map { it.jsonPrimitive.content },
            )
        }

        private fun JsonObject.text(key: String) = getValue(key).jsonPrimitive.content
        private fun JsonObject.optional(key: String) = (this[key] as? JsonPrimitive)?.contentOrNull?.takeIf(String::isNotBlank)
        private fun JsonObject.rows(key: String) = getValue(key).jsonArray.map { it.jsonObject }
    }
}

private val toolTypeIcons = linkedMapOf(
    "files" to NolaIcons.File, "shell" to NolaIcons.Execution, "network" to NolaIcons.Globe,
    "mcp" to NolaConcepts.Mcp, "browser_desktop" to NolaIcons.Host, "external_agents" to NolaIcons.Chip,
)
private val dataRanges = listOf("local_trusted", "controlled_cloud", "strict_isolated")
private val piiModes = listOf("auto", "always", "never")
private val permissionTabs = listOf("data_boundary", "tool_permissions", "saved_rules")

@Composable
internal fun PermissionsAndDataSection(
    policy: SecurityPolicyState?, failed: Boolean, reload: () -> Unit, change: (String, JsonElement) -> Unit,
    revokeRule: (String?) -> Unit,
    dataManagement: @Composable () -> Unit,
) {
    val words = rememberPermissionStrings()
    var tab by rememberSaveable { mutableStateOf(permissionTabs.first()) }
    LaunchedEffect(Unit) { reload() }
    NolaSlidingTabs(permissionTabs, tab, title = { words("tab.$it") }, tag = { "permissions.tab.$it" }, modifier = Modifier.padding(top = NolaSpacing.sm)) { tab = it }
    if (failed) Row(Modifier.padding(start = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
        Text(words(if (policy == null) "loadError" else "saveError"), Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        TextButton(reload) { Text(words("reload")) }
    }
    if (policy == null) { if (!failed) LinearProgressIndicator(Modifier.fillMaxWidth()) } else when (tab) {
        "data_boundary" -> ModelData(policy, words, change)
        "tool_permissions" -> ToolPermissions(policy, words, change)
        else -> SavedRules(policy, words, change, revokeRule)
    }
    if (tab == "data_boundary") dataManagement()
}

@Composable
private fun GroupNote(text: String) = Text(
    text, Modifier.padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
)

private fun forOne(id: String, value: String) = buildJsonObject { put(id, value) }

@Composable
private fun ModelData(policy: SecurityPolicyState, words: PermissionStrings, change: (String, JsonElement) -> Unit) {
    var comparing by rememberSaveable { mutableStateOf(false) }
    NolaGroup(words("trustTier.title")) {
        GroupNote(words(if (policy.connections.isEmpty()) "trustTier.noConnections" else "trustTier.subtitle"))
        policy.connections.forEach { connection ->
            NolaGroupDivider()
            NolaChoiceRow(connection.name, connection.tier, dataRanges.map { it to words("trustTier.$it") },
                { change("connection_trust_tiers", forOne(connection.id, it)) }, detail = connection.endpoint.ifBlank { null })
        }
        NolaGroupDivider()
        Row(
            Modifier.fillMaxWidth().clickable(role = Role.Button) { comparing = !comparing }.heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(words("trustTier.compare"), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            NolaDisclosureChevron(comparing)
        }
        AnimatedVisibility(comparing, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
            Column(Modifier.padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.md), verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
                dataRanges.forEach { range ->
                    Column {
                        Text(words("trustTier.$range"), style = MaterialTheme.typography.labelLarge)
                        Text(words("trustTierDesc.$range"), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
    NolaGroup(words("privacy.title")) {
        NolaChoiceRow(words("pii.label"), policy.piiMode, piiModes.map { it to words("pii.$it") }, { change("pii_redaction_mode", JsonPrimitive(it)) }, detail = words("pii.hint"))
        NolaGroupDivider()
        NolaToggleRow(words("memoryDefault"), policy.recallsMemory, { change("auto_recall_memory_default", JsonPrimitive(it)) }, detail = words("memoryHint"))
    }
    NolaGroup(words("dataSources.title")) {
        GroupNote(words(if (policy.dataSources.isEmpty()) "dataSources.empty" else "dataSources.subtitle"))
        policy.dataSources.forEach { source ->
            NolaGroupDivider()
            NolaToggleRow(source.name, source.allowCloud, { change("data_source_privacy", forOne(source.id, if (it) "allow-cloud-context" else "local-only")) },
                detail = words(if (source.allowCloud) "dataSources.allowCloud" else "dataSources.localOnly"))
        }
    }
}

@Composable
private fun ToolPermissions(policy: SecurityPolicyState, words: PermissionStrings, change: (String, JsonElement) -> Unit) {
    var confirming by rememberSaveable { mutableStateOf(false) }
    val choose = { mode: AndroidAgentPermissionMode -> change("default_permission_profile", JsonPrimitive(mode.wireValue)) }
    NolaGroup {
        NolaChoiceRow(words("mode.title"), policy.mode, AndroidAgentPermissionMode.entries.map { it to words.mode(it) },
            { if (it == AndroidAgentPermissionMode.AllowAll) confirming = true else choose(it) },
            Modifier.testTag("permissions.mode"), optionTag = { "permissions.mode.${it.wireValue}" }, detail = words.explain(policy.mode))
        NolaGroupDivider()
        NolaToggleRow(words("devTools.label"), policy.devTools, { change("enable_local_dev_tools", JsonPrimitive(it)) }, detail = words("devTools.hint"))
    }
    NolaGroup(words("matrix.title")) {
        GroupNote(words("matrix.subtitle"))
        policy.toolTypes.forEach { type ->
            NolaGroupDivider()
            NolaChoiceRow(words("domain.${type.domain}"), type.decision, type.choices.map { it to words("decision.$it") },
                { change("domain_policies", forOne(type.domain, it)) }, Modifier.testTag("permissions.type.${type.domain}"),
                detail = words("domainDesc.${type.domain}"), icon = toolTypeIcons[type.domain])
        }
    }
    if (confirming) NolaConfirmDialog(words("allowAll.title"), words("allowAll.body"), words("allowAll.confirm"), onDismiss = { confirming = false }) {
        confirming = false; choose(AndroidAgentPermissionMode.AllowAll)
    }
}

@Composable
private fun SavedRules(
    policy: SecurityPolicyState, words: PermissionStrings, change: (String, JsonElement) -> Unit, revokeRule: (String?) -> Unit,
) {
    val mono = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace)
    var confirming by rememberSaveable { mutableStateOf(false) }
    var added by rememberSaveable { mutableStateOf("") }
    val add = {
        val prefix = added.trim()
        if (prefix.isNotEmpty()) change("bash_prefixes_add", buildJsonArray { add(prefix) })
        added = ""
    }
    NolaGroup(words("rules.title")) {
        GroupNote(words(if (policy.rules.isEmpty()) "rules.empty" else "rules.subtitle"))
        policy.rules.forEach { rule ->
            NolaGroupDivider()
            Row(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).padding(vertical = NolaSpacing.sm)) {
                    Text(rule.toolDomain?.let { words("domain.$it") } ?: hostToolDisplayName(rule.tool), style = MaterialTheme.typography.bodyLarge)
                    rule.subject?.let { Text(it, style = mono, maxLines = 2, overflow = TextOverflow.Ellipsis) }
                    val scope = listOfNotNull(
                        if (rule.action in setOf("ask", "deny")) words("rules.action.${rule.action}") else null,
                        if (rule.outsideSandbox) words("rules.outsideSandbox") else null, if (rule.oneChat) words("rules.oneChat") else null,
                        rule.automation?.let { words("rules.automation") + " · " + it }, rule.workspace,
                    ).joinToString(" · ")
                    if (scope.isNotEmpty()) Text(scope, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                TextButton({ revokeRule(rule.id) }) { Text(words("rules.revoke"), color = MaterialTheme.colorScheme.error) }
            }
        }
        if (policy.rules.size > 1) {
            NolaGroupDivider()
            SettingsActionRow(words("rules.clearAll"), NolaIcons.Trash) { confirming = true }
        }
    }
    NolaGroup(words("prefixes.title")) {
        GroupNote(words("prefixes.hint"))
        policy.prefixes.forEach { prefix ->
            NolaGroupDivider()
            Row(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
                Text(prefix, Modifier.weight(1f), style = mono)
                IconButton({ change("bash_prefixes_remove", buildJsonArray { add(prefix) }) }) {
                    Icon(NolaIcons.Close, words("prefixes.remove"), Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        NolaGroupDivider()
        Row(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
            BasicTextField(
                added, { added = it }, Modifier.weight(1f).heightIn(min = NolaSize.rowCompact), singleLine = true,
                textStyle = mono.copy(color = MaterialTheme.colorScheme.onSurface), cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done), keyboardActions = KeyboardActions(onDone = { add() }),
            ) { field ->
                Box(Modifier.heightIn(min = NolaSize.rowCompact), contentAlignment = Alignment.CenterStart) {
                    if (added.isEmpty()) Text(words("prefixes.example"), style = mono, color = NolaColors.inkMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    field()
                }
            }
            IconButton(add, enabled = added.isNotBlank()) { Icon(NolaIcons.Plus, words("prefixes.add"), Modifier.size(20.dp)) }
        }
    }
    if (confirming) NolaConfirmDialog(words("rules.clearAllTitle"), words("rules.clearAllBody"), words("rules.clearAll"), onDismiss = { confirming = false }) {
        confirming = false; revokeRule(null)
    }
}
