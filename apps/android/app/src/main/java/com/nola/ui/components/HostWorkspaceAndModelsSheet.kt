// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.components

import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.remote.api.HostWorkspaceDirectoryListing
import com.nola.data.remote.dto.HostModelProfileDto

internal val HostOnlineGreen: Color @Composable get() = NolaColors.success
internal val HostAccentBlue: Color @Composable get() = NolaColors.info

internal fun hostWorkspaceFolderLabel(workspaceRoot: String?, fallback: String): String {
    val trimmed = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
    if (trimmed.isEmpty()) return fallback
    return trimmed.substringAfterLast('/').substringAfterLast('\\').ifBlank { trimmed }
}

internal fun hostWorkspaceCompactPath(workspaceRoot: String?, fallback: String): String {
    val trimmed = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
    if (trimmed.isEmpty()) return fallback
    val normalized = trimmed.replace('\\', '/')
    Regex("^/(?:Users|home)/[^/]+(/.*)?$").matchEntire(normalized)?.let { m ->
        val tail = m.groupValues[1]
        return if (tail.isEmpty()) "~" else "~$tail"
    }
    val parts = normalized.split('/').filter { it.isNotEmpty() }
    return if (parts.size <= 2) normalized else "…/${parts.takeLast(2).joinToString("/")}"
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun HostWorkspaceAndModelsSheet(
    directoryHostKey: Long? = null,
    hostDisplayName: String,
    hostOnline: Boolean,
    initialTab: Int = 0,
    currentWorkspaceRoot: String?,
    isScratchWorkspace: Boolean,
    listing: HostWorkspaceDirectoryListing?,
    loading: Boolean,
    switching: Boolean,
    error: String?,
    hostModels: List<HostModelProfileDto>,
    hostDefaultModelName: String?,
    activeHostModelOverride: String?,
    modelSwitching: Boolean = false,
    onBrowse: (String?) -> Unit,
    onSelectWorkspace: ((String) -> Unit)?,
    onSelectModel: ((String?) -> Unit)?,
    onManageHostModels: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var selectedTab by rememberSaveable(initialTab) { mutableIntStateOf(initialTab.coerceIn(0, 1)) }
    LaunchedEffect(directoryHostKey, selectedTab) {
        if (directoryHostKey != null && selectedTab == 0 && !loading) onBrowse(null)
    }
    val isDark = NolaColors.isDark
    val blueTint = HostAccentBlue.copy(alpha = if (isDark) 0.16f else 0.10f)
    val blueBorder = HostAccentBlue.copy(alpha = if (isDark) 0.65f else 0.50f)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = NolaDialogTokens.sheetShape,
        contentWindowInsets = { WindowInsets(0) },
    ) {
        Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding().testTag("chat.host.workspace.sheet")) {
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = NolaColors.segmentTrack,
                border = BorderStroke(1.dp, NolaColors.glassBorder),
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
            ) {
                Row(Modifier.fillMaxWidth().padding(3.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    listOf(0 to R.string.host_sheet_tab_directory, 1 to R.string.host_sheet_tab_models).forEach { (index, titleRes) ->
                        val selected = selectedTab == index
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = if (selected) NolaColors.segmentSelected else Color.Transparent,
                            border = if (selected) BorderStroke(1.dp, NolaColors.glassBorder) else null,
                            modifier = Modifier
                                .weight(1f)
                                .clip(RoundedCornerShape(999.dp))
                                .clickable { selectedTab = index }
                                .testTag(if (index == 0) "host.sheet.tab.directory" else "host.sheet.tab.models"),
                        ) {
                            Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 9.dp), contentAlignment = Alignment.Center) {
                                Text(
                                    stringResource(titleRes),
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                    color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            }

            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(stringResource(R.string.host_sheet_current_host_label), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(hostDisplayName, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    Box(Modifier.size(8.dp).clip(CircleShape).background(if (hostOnline) HostOnlineGreen else MaterialTheme.colorScheme.outline))
                    if (isScratchWorkspace && selectedTab == 0) {
                        Spacer(Modifier.width(4.dp))
                        NolaBadge(text = stringResource(R.string.host_workspace_sandbox_badge), tint = MaterialTheme.colorScheme.tertiary)
                    }
                }

                error?.takeIf { it.isNotBlank() }?.let { err ->
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.errorContainer,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f)),
                        modifier = Modifier.fillMaxWidth().testTag("host.sheet.error"),
                    ) {
                        Text(err, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp))
                    }
                }

                if (selectedTab == 0) {
                    HostDirectoryTab(currentWorkspaceRoot, listing, loading, switching, error, blueTint, blueBorder, onBrowse, onSelectWorkspace)
                } else {
                    HostModelsTab(hostModels, hostDefaultModelName, activeHostModelOverride, modelSwitching, blueTint, blueBorder, onSelectModel, onManageHostModels)
                }
                Spacer(Modifier.height(12.dp))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HostDirectoryTab(
    currentWorkspaceRoot: String?,
    listing: HostWorkspaceDirectoryListing?,
    loading: Boolean,
    switching: Boolean,
    error: String?,
    blueTint: Color,
    blueBorder: Color,
    onBrowse: (String?) -> Unit,
    onSelectWorkspace: ((String) -> Unit)?,
) {
    var showCustomPathInput by rememberSaveable { mutableStateOf(false) }
    var customPathDraft by rememberSaveable { mutableStateOf(currentWorkspaceRoot.orEmpty()) }
    val activePath = currentWorkspaceRoot?.takeIf { it.isNotBlank() }
        ?: listing?.defaultWorkspaceDir?.takeIf { it.isNotBlank() }
        ?: stringResource(R.string.host_workspace_sandbox_badge)

    Surface(shape = RoundedCornerShape(20.dp), color = blueTint, border = BorderStroke(1.dp, blueBorder), modifier = Modifier.fillMaxWidth().testTag("host.sheet.active_workspace")) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(painterResource(R.drawable.nola_folder), contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(18.dp))
            Text(activePath, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Icon(Icons.Filled.Check, contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(18.dp))
        }
    }

    if (onSelectWorkspace != null) {
        Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainerLow, border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.fillMaxWidth()) {
                Row(
                    modifier = Modifier.fillMaxWidth().clickable(enabled = !switching) { showCustomPathInput = !showCustomPathInput }.padding(horizontal = 14.dp, vertical = 12.dp).testTag("host.sheet.custom_path_toggle"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(Icons.Filled.Edit, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                    Text(stringResource(R.string.host_workspace_custom_path), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
                }
                AnimatedVisibility(visible = showCustomPathInput) {
                    Column(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = customPathDraft, onValueChange = { customPathDraft = it }, singleLine = true, enabled = !switching,
                            placeholder = { Text(stringResource(R.string.host_workspace_custom_path_placeholder)) },
                            modifier = Modifier.fillMaxWidth().testTag("host.sheet.custom_path_input"),
                        )
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                            val enabled = !switching && customPathDraft.trim().isNotEmpty()
                            Button(
                                onClick = { customPathDraft.trim().takeIf { it.isNotEmpty() }?.let(onSelectWorkspace) },
                                enabled = enabled, colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(enabled = enabled),
                                elevation = nolaFlatButtonElevation(), modifier = Modifier.testTag("host.sheet.custom_path_apply"),
                            ) {
                                if (switching) {
                                    CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                                    Spacer(Modifier.width(6.dp))
                                }
                                Text(stringResource(R.string.host_workspace_apply_path))
                            }
                        }
                    }
                }
            }
        }
        OutlinedButton(onClick = { onSelectWorkspace("default") }, enabled = !switching, modifier = Modifier.fillMaxWidth()) {
            Text(stringResource(R.string.host_workspace_use_default))
        }
    }

    if (!loading && listing == null && error != null) {
        OutlinedButton(onClick = { onBrowse(null) }, enabled = !switching) { Text(stringResource(R.string.common_retry)) }
    }
    if (loading && listing == null) {
        Box(Modifier.fillMaxWidth().padding(vertical = 24.dp), contentAlignment = Alignment.Center) {
            CircularProgressIndicator(modifier = Modifier.size(24.dp), strokeWidth = 2.dp)
        }
    }

    listing?.let { dir ->
        if (dir.sharedRootDirs.isNotEmpty()) {
            SheetSectionLabel(R.string.host_workspace_shared_roots)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                dir.sharedRootDirs.forEach { rootDir ->
                    val rootSelected = dir.path == rootDir
                    val chipEnabled = !loading && !switching
                    FilterChip(
                        selected = rootSelected, onClick = { onBrowse(rootDir) }, enabled = chipEnabled, shape = CircleShape,
                        colors = nolaChoiceChipColors(), border = nolaChoiceChipBorder(enabled = chipEnabled, selected = rootSelected),
                        leadingIcon = { Icon(painterResource(R.drawable.nola_folder), contentDescription = null, modifier = Modifier.size(15.dp)) },
                        label = { Text(hostWorkspaceFolderLabel(rootDir, rootDir), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    )
                }
            }
        }

        if (dir.recentWorkspaces.isNotEmpty()) {
            SheetSectionLabel(R.string.host_workspace_recent)
            Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainerLow, border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.fillMaxWidth()) {
                Column {
                    dir.recentWorkspaces.forEachIndexed { idx, recent ->
                        val isCurrent = recent == currentWorkspaceRoot
                        Row(
                            modifier = Modifier.fillMaxWidth().clickable(enabled = !switching && onSelectWorkspace != null) { onSelectWorkspace?.invoke(recent) }.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(painterResource(R.drawable.nola_folder), contentDescription = null, tint = if (isCurrent) HostAccentBlue else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                            Text(hostWorkspaceCompactPath(recent, recent), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                            if (isCurrent) Icon(Icons.Filled.Check, contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(16.dp))
                        }
                        if (idx != dir.recentWorkspaces.lastIndex) HorizontalDivider(color = NolaColors.hairlineBorder)
                    }
                }
            }
        }

        HorizontalDivider(color = NolaColors.hairlineBorder)

        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            SheetSectionLabel(R.string.host_workspace_browse)
            if (loading || switching) CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
        }

        if (dir.path.isNotBlank()) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(dir.path, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurface, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (onSelectWorkspace != null) {
                    Button(
                        onClick = { onSelectWorkspace(dir.path) }, enabled = !switching,
                        colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(enabled = !switching),
                        elevation = nolaFlatButtonElevation(), modifier = Modifier.heightIn(min = 36.dp),
                    ) { Text(stringResource(R.string.host_workspace_use_current)) }
                }
            }
        }

        dir.parent?.takeIf { it.isNotBlank() }?.let { parentPath ->
            Row(
                modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(enabled = !loading && !switching) { onBrowse(parentPath) }.padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Filled.ArrowUpward, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                Text(stringResource(R.string.host_workspace_parent), style = MaterialTheme.typography.bodyMedium)
            }
        }

        if (dir.entries.isEmpty()) {
            Text(stringResource(R.string.host_workspace_empty), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 6.dp))
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                dir.entries.forEach { entry ->
                    Row(
                        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(enabled = !loading && !switching) { onBrowse(entry.path) }.padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(painterResource(R.drawable.nola_folder), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                        Text(entry.name.ifBlank { hostWorkspaceFolderLabel(entry.path, entry.path) }, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                        if (onSelectWorkspace != null) {
                            TextButton(onClick = { onSelectWorkspace(entry.path) }, enabled = !switching) { Text(stringResource(R.string.host_roster_switch)) }
                        }
                    }
                }
            }
        }
    }

    Text(stringResource(R.string.host_workspace_scope_note), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.fillMaxWidth().padding(top = 4.dp))
}

@Composable
private fun HostModelsTab(
    hostModels: List<HostModelProfileDto>,
    hostDefaultModelName: String?,
    activeHostModelOverride: String?,
    modelSwitching: Boolean,
    blueTint: Color,
    blueBorder: Color,
    onSelectModel: ((String?) -> Unit)?,
    onManageHostModels: (() -> Unit)?,
) {
    if (hostModels.isEmpty()) {
        Text(stringResource(R.string.host_overview_no_models), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
    } else {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            hostModels.forEach { profile ->
                val label = profile.displayName.ifBlank { profile.modelName.ifBlank { profile.profileId } }
                val modelValue = profile.modelName.ifBlank { profile.profileId.ifBlank { label } }
                val isDefault = hostDefaultModelName != null && (label.equals(hostDefaultModelName, true) || modelValue.equals(hostDefaultModelName, true))
                val isActive = if (activeHostModelOverride.isNullOrBlank()) isDefault else {
                    listOf(modelValue, profile.profileId, label).any { activeHostModelOverride.equals(it, ignoreCase = true) }
                }
                Surface(
                    shape = RoundedCornerShape(20.dp),
                    color = if (isActive) blueTint else MaterialTheme.colorScheme.surfaceContainerLow,
                    border = BorderStroke(1.dp, if (isActive) blueBorder else NolaColors.glassBorder),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(20.dp))
                        .clickable(enabled = !modelSwitching && onSelectModel != null) { onSelectModel?.invoke(if (isDefault) null else modelValue) }
                        .testTag("host.sheet.model.${profile.profileId.ifBlank { modelValue }}"),
                ) {
                    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Icon(painterResource(R.drawable.nola_models), contentDescription = null, tint = if (isActive) HostAccentBlue else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(label, style = MaterialTheme.typography.bodyMedium, fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                                if (isDefault) NolaBadge(text = stringResource(R.string.host_model_default_badge), tint = HostAccentBlue)
                            }
                            if (profile.modelName.isNotBlank() && profile.modelName != label) {
                                Text(profile.modelName, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        if (modelSwitching && isActive) CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                        else if (isActive) Icon(Icons.Filled.Check, contentDescription = null, tint = HostAccentBlue, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }
    onManageHostModels?.let { openManage ->
        OutlinedButton(onClick = openManage, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.model_connections_host_manage)) }
    }
}

@Composable
private fun SheetSectionLabel(@StringRes labelRes: Int) {
    Text(stringResource(labelRes), style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
