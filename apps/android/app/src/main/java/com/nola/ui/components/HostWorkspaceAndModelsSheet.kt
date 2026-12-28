// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.remote.api.HostWorkspaceDirectoryListing
import com.nola.data.remote.dto.ExecutionBackendAvailability
import com.nola.data.remote.dto.ExecutionBackendDto
import com.nola.data.remote.dto.HostModelProfileDto
import com.nola.ui.screen.chat.reasoningEffortLabel
import kotlinx.coroutines.flow.collectLatest

internal val HostOnlineGreen: Color @Composable get() = NolaColors.success
internal val HostAccentBlue: Color @Composable get() = NolaColors.info
private val HOME_PREFIX_REGEX = Regex("^/(?:Users|home)/[^/]+(/.*)?$")

internal fun hostWorkspaceFolderLabel(workspaceRoot: String?, fallback: String): String {
    val trimmed = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
    return if (trimmed.isEmpty()) fallback else trimmed.substringAfterLast('/').substringAfterLast('\\').ifBlank { trimmed }
}

internal fun hostWorkspaceCompactPath(workspaceRoot: String?, fallback: String): String {
    val trimmed = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
    if (trimmed.isEmpty()) return fallback
    val normalized = trimmed.replace('\\', '/')
    HOME_PREFIX_REGEX.matchEntire(normalized)?.let { m -> return if (m.groupValues[1].isEmpty()) "~" else "~${m.groupValues[1]}" }
    val parts = normalized.split('/').filter { it.isNotEmpty() }
    return if (parts.size <= 2) normalized else "…/${parts.takeLast(2).joinToString("/")}"
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun HostWorkspaceAndModelsSheet(
    directoryHostKey: Long? = null, hostDisplayName: String, hostOnline: Boolean, initialTab: Int = 0,
    currentWorkspaceRoot: String?, isScratchWorkspace: Boolean, listing: HostWorkspaceDirectoryListing?,
    loading: Boolean, switching: Boolean, error: String?, hostModels: List<HostModelProfileDto>,
    hostDefaultModelName: String?, activeHostModelOverride: String?, modelSwitching: Boolean = false,
    executionBackends: List<ExecutionBackendDto> = emptyList(),
    currentExecutionBackend: String = "nola",
    selectedReasoningEffort: String? = null,
    onSelectBackend: ((String) -> Unit)? = null,
    onSelectReasoningEffort: ((String) -> Unit)? = null,
    onBrowse: (String?) -> Unit, onSelectWorkspace: ((String) -> Unit)?, onSelectModel: ((String?) -> Unit)?,
    onManageHostModels: (() -> Unit)? = null, onChooseConversation: (() -> Unit)? = null, onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var selectedTab by rememberSaveable(initialTab) { mutableIntStateOf(initialTab.coerceIn(0, 1)) }
    val chatDirectory = onSelectWorkspace != null || onChooseConversation != null
    var directoryRequested by remember(directoryHostKey) { mutableStateOf(false) }
    LaunchedEffect(directoryHostKey, selectedTab, chatDirectory) {
        if (selectedTab == 0 && !directoryRequested && !loading && (chatDirectory || (directoryHostKey != null && listing == null))) {
            directoryRequested = true
            onBrowse(null)
        }
    }
    val isDark = NolaColors.isDark
    val blueTint = HostAccentBlue.copy(alpha = if (isDark) 0.16f else 0.10f)
    val blueBorder = HostAccentBlue.copy(alpha = if (isDark) 0.65f else 0.50f)

    NolaModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding().testTag("chat.host.workspace.sheet")) {
            Surface(shape = RoundedCornerShape(999.dp), color = NolaColors.segmentTrack, border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp)) {
                Row(Modifier.fillMaxWidth().padding(3.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    listOf(0 to R.string.host_workspace_pill_default, 1 to R.string.tab_models).forEach { (i, res) ->
                        val sel = selectedTab == i
                        Surface(
                            shape = RoundedCornerShape(999.dp), color = if (sel) NolaColors.segmentSelected else Color.Transparent,
                            border = if (sel) BorderStroke(1.dp, NolaColors.glassBorder) else null,
                            modifier = Modifier.weight(1f).clip(RoundedCornerShape(999.dp)).clickable { selectedTab = i }
                                .testTag(if (i == 0) "host.sheet.tab.directory" else "host.sheet.tab.models"),
                        ) {
                            Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 9.dp), contentAlignment = Alignment.Center) {
                                Text(stringResource(res), style = MaterialTheme.typography.titleSmall, fontWeight = if (sel) FontWeight.SemiBold else FontWeight.Medium,
                                    color = if (sel) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                }
            }
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Icon(
                        painterResource(R.drawable.nola_host), stringResource(R.string.models_web_host),
                        Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(hostDisplayName, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, false))
                    Box(Modifier.size(8.dp).clip(CircleShape).background(if (hostOnline) HostOnlineGreen else MaterialTheme.colorScheme.outline))
                    if (isScratchWorkspace && selectedTab == 0 && onChooseConversation == null) { Spacer(Modifier.width(4.dp)); NolaBadge(text = stringResource(R.string.host_workspace_sandbox_badge), tint = MaterialTheme.colorScheme.tertiary) }
                }
                val isReadOnlyOverview = onSelectWorkspace == null && onSelectModel == null && onChooseConversation == null
                if (isReadOnlyOverview) {
                    Surface(
                        shape = RoundedCornerShape(16.dp),
                        color = blueTint,
                        border = BorderStroke(1.dp, blueBorder.copy(alpha = 0.45f)),
                        modifier = Modifier.fillMaxWidth().testTag("host.sheet.readonly_banner"),
                    ) {
                        Text(
                            text = stringResource(R.string.host_sheet_readonly_preview),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurface,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                        )
                    }
                }
                error?.takeIf { it.isNotBlank() }?.let { err ->
                    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.errorContainer, border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f)), modifier = Modifier.fillMaxWidth().testTag("host.sheet.error")) {
                        Text(err, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp))
                    }
                }
                if (selectedTab == 0) {
                    if (onChooseConversation != null) {
                        Text(stringResource(R.string.host_workspace_choose_conversation), style = MaterialTheme.typography.bodyLarge)
                        Button(
                            onClick = onChooseConversation,
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("host.sheet.chooseConversation"),
                        ) { Text(stringResource(R.string.chat_choose_conversation)) }
                    }
                    HostDirectoryTab(
                        currentWorkspaceRoot, listing, loading, switching, error, blueTint, blueBorder,
                        onBrowse, onSelectWorkspace, showCurrent = onChooseConversation == null,
                    )
                } else HostModelsTab(
                    hostModels = hostModels,
                    hostDefaultModelName = hostDefaultModelName,
                    activeHostModelOverride = activeHostModelOverride,
                    modelSwitching = modelSwitching,
                    blueTint = blueTint,
                    blueBorder = blueBorder,
                    executionBackends = executionBackends,
                    currentExecutionBackend = currentExecutionBackend,
                    selectedReasoningEffort = selectedReasoningEffort,
                    onSelectBackend = onSelectBackend,
                    onSelectReasoningEffort = onSelectReasoningEffort,
                    onSelectModel = onSelectModel,
                    onManageHostModels = onManageHostModels,
                )
                Spacer(Modifier.height(12.dp))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
private fun HostDirectoryTab(
    currentWorkspaceRoot: String?, listing: HostWorkspaceDirectoryListing?, loading: Boolean, switching: Boolean,
    error: String?, blueTint: Color, blueBorder: Color, onBrowse: (String?) -> Unit, onSelectWorkspace: ((String) -> Unit)?,
    showCurrent: Boolean,
) {
    var showCustomPath by rememberSaveable { mutableStateOf(false) }
    var customDraft by rememberSaveable { mutableStateOf(currentWorkspaceRoot.orEmpty()) }
    val activePath = currentWorkspaceRoot?.takeIf { it.isNotBlank() }

    if (showCurrent) Surface(shape = RoundedCornerShape(20.dp), color = blueTint, border = BorderStroke(1.dp, blueBorder), modifier = Modifier.fillMaxWidth().testTag("host.sheet.active_workspace")) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(painterResource(R.drawable.nola_folder), contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(18.dp))
            Text(
                activePath ?: stringResource(R.string.host_workspace_pill_default),
                style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium,
                color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f),
            )
            if (activePath != null) Icon(Icons.Filled.Check, contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(18.dp))
        }
    }

    if (onSelectWorkspace != null) {
        Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainerLow, border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.fillMaxWidth()) {
                Row(Modifier.fillMaxWidth().clickable(enabled = !switching) { showCustomPath = !showCustomPath }.padding(horizontal = 14.dp, vertical = 12.dp).testTag("host.sheet.custom_path_toggle"),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Icon(Icons.Filled.Edit, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                    Text(stringResource(R.string.host_workspace_custom_path), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
                }
                AnimatedVisibility(visible = showCustomPath) {
                    val pathField = remember { BringIntoViewRequester() }
                    var focused by remember { mutableStateOf(false) }
                    val ime = WindowInsets.ime
                    val density = LocalDensity.current
                    LaunchedEffect(focused, ime, density) {
                        if (!focused) return@LaunchedEffect
                        // Keep the entire field and its action visible as the IME resizes the sheet.
                        snapshotFlow { ime.getBottom(density) }.collectLatest { bottom ->
                            if (bottom > 0) {
                                withFrameNanos { }
                                pathField.bringIntoView()
                            }
                        }
                    }
                    OutlinedTextField(
                        value = customDraft, onValueChange = { customDraft = it },
                        singleLine = true, enabled = !switching, shape = RoundedCornerShape(14.dp),
                        keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(autoCorrectEnabled = false),
                        placeholder = { Text(stringResource(R.string.host_workspace_custom_path_placeholder)) },
                        modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, bottom = 12.dp)
                            .bringIntoViewRequester(pathField).onFocusChanged { focused = it.isFocused }
                            .testTag("host.sheet.custom_path_input"),
                        trailingIcon = {
                            FilledIconButton(
                                onClick = { customDraft.trim().takeIf { it.isNotEmpty() }?.let(onSelectWorkspace) },
                                modifier = Modifier.testTag("host.sheet.custom_path_apply"),
                                enabled = !switching && customDraft.isNotBlank(),
                            ) {
                                if (switching) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                                else Icon(Icons.Filled.Check, contentDescription = stringResource(R.string.host_workspace_apply_path))
                            }
                        },
                    )
                }
            }
        }
        OutlinedButton({ onSelectWorkspace("default") }, enabled = !switching, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.host_workspace_use_default)) }
    }

    if (!loading && listing == null && error != null) OutlinedButton({ onBrowse(null) }, enabled = !switching) { Text(stringResource(R.string.common_retry)) }
    if (loading && listing == null) Box(Modifier.fillMaxWidth().padding(vertical = 24.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) }

    listing?.let { dir ->
        if (dir.sharedRootDirs.isNotEmpty()) {
            SheetSectionLabel(R.string.host_workspace_shared_roots)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                dir.sharedRootDirs.forEach { root ->
                    NolaChoiceFilterChip(dir.path == root, { onBrowse(root) }, enabled = !loading && !switching,
                        leadingIcon = { Icon(painterResource(R.drawable.nola_folder), contentDescription = null, modifier = Modifier.size(15.dp)) },
                        label = { Text(hostWorkspaceFolderLabel(root, root), maxLines = 1, overflow = TextOverflow.Ellipsis) })
                }
            }
        }
        if (showCurrent && dir.recentWorkspaces.isNotEmpty()) {
            SheetSectionLabel(R.string.host_workspace_recent)
            Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainerLow, border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.fillMaxWidth()) {
                Column {
                    dir.recentWorkspaces.forEachIndexed { idx, recent ->
                        val isCur = recent == currentWorkspaceRoot
                        Row(Modifier.fillMaxWidth().clickable(enabled = !switching && onSelectWorkspace != null) { onSelectWorkspace?.invoke(recent) }.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Icon(painterResource(R.drawable.nola_folder), contentDescription = null, tint = if (isCur) HostAccentBlue else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                            Text(hostWorkspaceCompactPath(recent, recent), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                            if (isCur) Icon(Icons.Filled.Check, contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(16.dp))
                        }
                        if (idx != dir.recentWorkspaces.lastIndex) HorizontalDivider(color = NolaColors.hairlineBorder)
                    }
                }
            }
        }
        HorizontalDivider(color = NolaColors.hairlineBorder)
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            SheetSectionLabel(R.string.host_workspace_browse)
            if (loading || switching) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
        }
        if (dir.path.isNotBlank()) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(dir.path, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurface, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (onSelectWorkspace != null) NolaActionButton({ onSelectWorkspace(dir.path) }, enabled = !switching, modifier = Modifier.heightIn(min = 36.dp)) { Text(stringResource(R.string.host_workspace_use_current)) }
            }
        }
        dir.parent?.takeIf { it.isNotBlank() }?.let { parentPath ->
            Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(enabled = !loading && !switching) { onBrowse(parentPath) }.padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Filled.ArrowUpward, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                Text(stringResource(R.string.host_workspace_parent), style = MaterialTheme.typography.bodyMedium)
            }
        }
        if (dir.entries.isEmpty()) Text(stringResource(R.string.host_workspace_empty), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 6.dp))
        else Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            dir.entries.forEach { entry ->
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(enabled = !loading && !switching) { onBrowse(entry.path) }.padding(horizontal = 10.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Icon(painterResource(R.drawable.nola_folder), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                    Text(entry.name.ifBlank { hostWorkspaceFolderLabel(entry.path, entry.path) }, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    if (onSelectWorkspace != null) TextButton({ onSelectWorkspace(entry.path) }, enabled = !switching) { Text(stringResource(R.string.host_roster_switch)) }
                }
            }
        }
    }
    if (onSelectWorkspace != null) Text(stringResource(R.string.host_workspace_scope_note), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.fillMaxWidth().padding(top = 4.dp))
}

@Composable
private fun HostModelsTab(
    hostModels: List<HostModelProfileDto>, hostDefaultModelName: String?, activeHostModelOverride: String?,
    modelSwitching: Boolean, blueTint: Color, blueBorder: Color,
    executionBackends: List<ExecutionBackendDto>,
    currentExecutionBackend: String,
    selectedReasoningEffort: String?,
    onSelectBackend: ((String) -> Unit)?,
    onSelectReasoningEffort: ((String) -> Unit)?,
    onSelectModel: ((String?) -> Unit)?, onManageHostModels: (() -> Unit)?,
) {
    val isDark = NolaColors.isDark
    val primaryColor = MaterialTheme.colorScheme.primary
    fun backendAccent(id: String): Color = when (id) {
        "codex" -> if (isDark) Color(0xFF2DD4BF) else Color(0xFF0D9488)
        "claude_code" -> if (isDark) Color(0xFFE88B68) else Color(0xFFC96442)
        "antigravity" -> if (isDark) Color(0xFF818CF8) else Color(0xFF4F46E5)
        "opencode" -> if (isDark) Color(0xFFA5B4FC) else Color(0xFF6366F1)
        "dsh" -> if (isDark) Color(0xFF7C94FF) else Color(0xFF4D6BFE)
        "cursor_agent" -> if (isDark) Color(0xFF38BDF8) else Color(0xFF0284C7)
        "kimi_code" -> if (isDark) Color(0xFF22D3EE) else Color(0xFF0891B2)
        "qwen_code" -> if (isDark) Color(0xFFC084FC) else Color(0xFF7C3AED)
        "copilot_cli" -> if (isDark) Color(0xFF60A5FA) else Color(0xFF2563EB)
        "goose" -> if (isDark) Color(0xFFFBBF24) else Color(0xFFD97706)
        else -> primaryColor
    }
    val isExternal = currentExecutionBackend != "nola"
    val activeBackend = executionBackends.firstOrNull { it.id == currentExecutionBackend }
    val runtimeAccent = backendAccent(currentExecutionBackend)

    if (executionBackends.isNotEmpty()) {
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            executionBackends.forEach { backend ->
                val selected = backend.id == currentExecutionBackend
                val enabled = backend.availabilityState == ExecutionBackendAvailability.Available && onSelectBackend != null
                val chipTone = backendAccent(backend.id)
                Surface(
                    onClick = { if (enabled) onSelectBackend?.invoke(backend.id) },
                    enabled = backend.availabilityState == ExecutionBackendAvailability.Available && onSelectBackend != null,
                    shape = RoundedCornerShape(999.dp),
                    color = if (selected) chipTone.copy(alpha = 0.14f) else MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    border = BorderStroke(1.dp, if (selected) chipTone.copy(alpha = 0.45f) else Color.Transparent),
                ) {
                    Row(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Box(Modifier.size(6.dp).clip(CircleShape).background(if (backend.availabilityState == ExecutionBackendAvailability.Available) chipTone else MaterialTheme.colorScheme.outline.copy(alpha = 0.4f)))
                        Text(backend.displayName, style = MaterialTheme.typography.labelLarge, color = if (backend.availabilityState == ExecutionBackendAvailability.Available) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f))
                        backend.version?.takeIf { it.isNotBlank() && backend.id != "nola" }?.let { ver ->
                            Text("v$ver", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            }
        }
    }

    if (isExternal) {
        val backendModels = activeBackend?.models.orEmpty()
        if (backendModels.isEmpty()) {
            Text(stringResource(R.string.host_overview_no_models), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
        } else {
            var externalQuery by remember(currentExecutionBackend) { mutableStateOf("") }
            val filtered = remember(backendModels, externalQuery) {
                val q = externalQuery.trim()
                if (q.isEmpty()) backendModels
                else backendModels.filter { it.displayName.contains(q, ignoreCase = true) || it.id.contains(q, ignoreCase = true) }
            }
            if (backendModels.size > 8) {
                OutlinedTextField(
                    value = externalQuery,
                    onValueChange = { externalQuery = it },
                    singleLine = true,
                    placeholder = { Text(stringResource(R.string.common_search)) },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                filtered.forEach { m ->
                    val isDefault = m.id == activeBackend?.defaultModelId
                    val isSelected = if (activeHostModelOverride.isNullOrBlank()) isDefault else activeHostModelOverride == m.id
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = if (isSelected) runtimeAccent.copy(alpha = if (isDark) 0.16f else 0.10f) else MaterialTheme.colorScheme.surfaceContainerLow,
                        border = BorderStroke(1.dp, if (isSelected) runtimeAccent.copy(alpha = 0.55f) else NolaColors.glassBorder),
                        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp))
                            .clickable(enabled = !modelSwitching && onSelectModel != null) { onSelectModel?.invoke(if (isDefault) null else m.id) },
                    ) {
                        Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Text(m.displayName, style = MaterialTheme.typography.bodyMedium, fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                            m.contextWindow?.takeIf { it > 0 }?.let { ctx -> Text("${ctx / 1000}k", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                            if (isSelected) Icon(Icons.Filled.Check, contentDescription = null, tint = runtimeAccent, modifier = Modifier.size(18.dp))
                        }
                    }
                }
            }
        }
        val modelEfforts = (backendModels.firstOrNull { it.id == activeHostModelOverride }
            ?: backendModels.firstOrNull { it.id == activeBackend?.defaultModelId })?.reasoningEfforts
            ?: backendModels.firstOrNull()?.reasoningEfforts.orEmpty()
        if (modelEfforts.isNotEmpty() && onSelectReasoningEffort != null) {
            val activeEff = selectedReasoningEffort?.takeUnless { it.isBlank() || it.equals("automatic", ignoreCase = true) }
                ?: activeBackend?.defaultReasoningEffort
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                modelEfforts.forEach { level ->
                    val isSel = level.equals(activeEff, ignoreCase = true)
                    Surface(
                        onClick = { onSelectReasoningEffort(level) },
                        shape = RoundedCornerShape(999.dp),
                        color = if (isSel) runtimeAccent.copy(alpha = 0.14f) else MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                        border = BorderStroke(1.dp, if (isSel) runtimeAccent.copy(alpha = 0.45f) else Color.Transparent),
                    ) {
                        Text(reasoningEffortLabel(level), style = MaterialTheme.typography.labelMedium, color = if (isSel) runtimeAccent else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
                    }
                }
            }
        }
    } else {
        if (hostModels.isEmpty()) Text(stringResource(R.string.host_overview_no_models), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
        else Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            hostModels.forEach { profile ->
                val label = profile.displayName.ifBlank { profile.modelName.ifBlank { profile.profileId } }
                val targetId = profile.profileId.ifBlank { profile.modelName.ifBlank { label } }
                val isLocal = profile.source == "local" || profile.profileId.startsWith("local:")
                val isDefault = hostDefaultModelName != null && (label.equals(hostDefaultModelName, true) || profile.modelName.equals(hostDefaultModelName, true))
                val isActive = if (activeHostModelOverride.isNullOrBlank()) isDefault else listOf(targetId, profile.modelName, profile.profileId, label).any { activeHostModelOverride.equals(it, true) }
                Surface(
                    shape = RoundedCornerShape(20.dp), color = if (isActive) blueTint else MaterialTheme.colorScheme.surfaceContainerLow,
                    border = BorderStroke(1.dp, if (isActive) blueBorder else NolaColors.glassBorder),
                    modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp))
                        .clickable(enabled = !modelSwitching && onSelectModel != null) { onSelectModel?.invoke(if (isDefault) null else targetId) }
                        .testTag("host.sheet.model.${profile.profileId.ifBlank { targetId }}"),
                ) {
                    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Icon(painterResource(R.drawable.nola_models), contentDescription = null, tint = if (isActive) HostAccentBlue else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(label, style = MaterialTheme.typography.bodyMedium, fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, false))
                                if (isDefault) NolaBadge(text = stringResource(R.string.host_model_default_badge), tint = HostAccentBlue)
                            }
                            val sub = if (isLocal) stringResource(R.string.models_local_models) else profile.provider?.takeIf { it.isNotBlank() } ?: profile.modelName.takeIf { it.isNotBlank() && it != label }
                            if (!sub.isNullOrBlank()) Text(sub, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        if (modelSwitching && isActive) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                        else if (isActive) Icon(Icons.Filled.Check, contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
        if (onSelectReasoningEffort != null) {
            val activeEff = selectedReasoningEffort?.takeUnless { it.isBlank() } ?: "automatic"
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                listOf("automatic", "low", "medium", "high").forEach { level ->
                    val isSel = level.equals(activeEff, ignoreCase = true)
                    Surface(
                        onClick = { onSelectReasoningEffort(level) },
                        shape = RoundedCornerShape(999.dp),
                        color = if (isSel) blueTint else MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                        border = BorderStroke(1.dp, if (isSel) blueBorder else Color.Transparent),
                    ) {
                        Text(reasoningEffortLabel(level), style = MaterialTheme.typography.labelMedium, color = if (isSel) HostAccentBlue else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
                    }
                }
            }
        }
    }
    onManageHostModels?.let { OutlinedButton(it, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.model_connections_host_manage)) } }
}

@Composable
private fun SheetSectionLabel(@StringRes labelRes: Int) =
    Text(stringResource(labelRes), style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant)
