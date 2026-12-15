// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.components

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
    val last = trimmed.substringAfterLast('/').substringAfterLast('\\')
    return last.ifBlank { trimmed }
}

internal fun hostWorkspaceCompactPath(workspaceRoot: String?, fallback: String): String {
    val trimmed = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
    if (trimmed.isEmpty()) return fallback
    val normalized = trimmed.replace('\\', '/')
    val homeMatch = Regex("^/(?:Users|home)/[^/]+(/.*)?$").matchEntire(normalized)
    if (homeMatch != null) {
        val tail = homeMatch.groupValues[1]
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
    androidx.compose.runtime.LaunchedEffect(directoryHostKey, selectedTab) {
        if (directoryHostKey != null && selectedTab == 0 && !loading) onBrowse(null)
    }
    var showCustomPathInput by rememberSaveable { mutableStateOf(false) }
    var customPathDraft by rememberSaveable { mutableStateOf(currentWorkspaceRoot.orEmpty()) }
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
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .testTag("chat.host.workspace.sheet"),
        ) {
            // 2-tab capsule segmented control: Directory | Host Models
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = NolaColors.segmentTrack,
                border = BorderStroke(1.dp, NolaColors.glassBorder),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 6.dp),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(3.dp),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    listOf(
                        0 to stringResource(R.string.host_sheet_tab_directory),
                        1 to stringResource(R.string.host_sheet_tab_models),
                    ).forEach { (index, title) ->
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
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 9.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = title,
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
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 12.dp)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                // Header strip: Current Host + green dot
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = stringResource(R.string.host_sheet_current_host_label),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        text = hostDisplayName,
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .clip(CircleShape)
                            .background(if (hostOnline) HostOnlineGreen else MaterialTheme.colorScheme.outline)
                    )
                    if (isScratchWorkspace && selectedTab == 0) {
                        Spacer(Modifier.width(4.dp))
                        NolaBadge(
                            text = stringResource(R.string.host_workspace_sandbox_badge),
                            tint = MaterialTheme.colorScheme.tertiary,
                        )
                    }
                }

                // Simple red error banner
                error?.takeIf { it.isNotBlank() }?.let { err ->
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.errorContainer,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f)),
                        modifier = Modifier.fillMaxWidth().testTag("host.sheet.error"),
                    ) {
                        Text(
                            text = err,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                        )
                    }
                }

                if (selectedTab == 0) {
                    // Active workspace highlighted blue card
                    val activePath = currentWorkspaceRoot?.takeIf { it.isNotBlank() }
                        ?: listing?.defaultWorkspaceDir?.takeIf { it.isNotBlank() }
                        ?: stringResource(R.string.host_workspace_sandbox_badge)
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = blueTint,
                        border = BorderStroke(1.dp, blueBorder),
                        modifier = Modifier.fillMaxWidth().testTag("host.sheet.active_workspace"),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 14.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                painter = painterResource(R.drawable.nola_folder),
                                contentDescription = null,
                                tint = HostAccentBlue,
                                modifier = Modifier.size(18.dp),
                            )
                            Text(
                                text = activePath,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                                color = MaterialTheme.colorScheme.onSurface,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            Icon(
                                imageVector = Icons.Filled.Check,
                                contentDescription = null,
                                tint = HostAccentBlue,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }

                    if (onSelectWorkspace != null) {
                        // Custom path input expandable section
                        Surface(
                            shape = RoundedCornerShape(20.dp),
                            color = MaterialTheme.colorScheme.surfaceContainerLow,
                            border = BorderStroke(1.dp, NolaColors.glassBorder),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(modifier = Modifier.fillMaxWidth()) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(enabled = !switching) {
                                            showCustomPathInput = !showCustomPathInput
                                        }
                                        .padding(horizontal = 14.dp, vertical = 12.dp)
                                        .testTag("host.sheet.custom_path_toggle"),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Filled.Edit,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(16.dp),
                                    )
                                    Text(
                                        text = stringResource(R.string.host_workspace_custom_path),
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                                AnimatedVisibility(visible = showCustomPathInput) {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(start = 12.dp, end = 12.dp, bottom = 12.dp),
                                        verticalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        OutlinedTextField(
                                            value = customPathDraft,
                                            onValueChange = { customPathDraft = it },
                                            singleLine = true,
                                            enabled = !switching,
                                            placeholder = {
                                                Text(stringResource(R.string.host_workspace_custom_path_placeholder))
                                            },
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .testTag("host.sheet.custom_path_input"),
                                        )
                                        Row(
                                            modifier = Modifier.fillMaxWidth(),
                                            horizontalArrangement = Arrangement.End,
                                        ) {
                                            val applyCustomPathEnabled = !switching && customPathDraft.trim().isNotEmpty()
                                            Button(
                                                onClick = {
                                                    val trimmed = customPathDraft.trim()
                                                    if (trimmed.isNotEmpty()) {
                                                        onSelectWorkspace(trimmed)
                                                    }
                                                },
                                                enabled = applyCustomPathEnabled,
                                                colors = nolaPrimaryButtonColors(),
                                                border = nolaPrimaryButtonBorder(enabled = applyCustomPathEnabled),
                                                elevation = nolaFlatButtonElevation(),
                                                modifier = Modifier.testTag("host.sheet.custom_path_apply"),
                                            ) {
                                                if (switching) {
                                                    CircularProgressIndicator(
                                                        modifier = Modifier.size(14.dp),
                                                        strokeWidth = 2.dp,
                                                        color = LocalContentColor.current,
                                                    )
                                                    Spacer(Modifier.width(6.dp))
                                                }
                                                Text(stringResource(R.string.host_workspace_apply_path))
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        OutlinedButton(
                            onClick = { onSelectWorkspace("default") },
                            enabled = !switching,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(stringResource(R.string.host_workspace_use_default))
                        }
                    }

                    if (!loading && listing == null && error != null) {
                        OutlinedButton(onClick = { onBrowse(null) }, enabled = !switching) {
                            Text(stringResource(R.string.common_retry))
                        }
                    }
                    if (loading && listing == null) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 24.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(modifier = Modifier.size(24.dp), strokeWidth = 2.dp)
                        }
                    }

                    listing?.let { dir ->
                        if (dir.sharedRootDirs.isNotEmpty()) {
                            Text(
                                text = stringResource(R.string.host_workspace_shared_roots),
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                dir.sharedRootDirs.forEach { rootDir ->
                                    val rootSelected = dir.path == rootDir
                                    FilterChip(
                                        selected = rootSelected,
                                        onClick = { onBrowse(rootDir) },
                                        enabled = !loading && !switching,
                                        shape = CircleShape,
                                        colors = nolaChoiceChipColors(),
                                        border = nolaChoiceChipBorder(enabled = !loading && !switching, selected = rootSelected),
                                        leadingIcon = {
                                            Icon(
                                                painter = painterResource(R.drawable.nola_folder),
                                                contentDescription = null,
                                                modifier = Modifier.size(15.dp),
                                            )
                                        },
                                        label = {
                                            Text(
                                                text = hostWorkspaceFolderLabel(rootDir, rootDir),
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        },
                                    )
                                }
                            }
                        }

                        if (dir.recentWorkspaces.isNotEmpty()) {
                            Text(
                                text = stringResource(R.string.host_workspace_recent),
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Surface(
                                shape = RoundedCornerShape(20.dp),
                                color = MaterialTheme.colorScheme.surfaceContainerLow,
                                border = BorderStroke(1.dp, NolaColors.glassBorder),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column {
                                    dir.recentWorkspaces.forEachIndexed { idx, recent ->
                                        val isCurrent = recent == currentWorkspaceRoot
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .clickable(enabled = !switching && onSelectWorkspace != null) {
                                                    onSelectWorkspace?.invoke(recent)
                                                }
                                                .padding(horizontal = 12.dp, vertical = 10.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        ) {
                                            Icon(
                                                painter = painterResource(R.drawable.nola_folder),
                                                contentDescription = null,
                                                tint = if (isCurrent) HostAccentBlue else MaterialTheme.colorScheme.onSurfaceVariant,
                                                modifier = Modifier.size(16.dp),
                                            )
                                            Text(
                                                text = hostWorkspaceCompactPath(recent, recent),
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurface,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                                modifier = Modifier.weight(1f),
                                            )
                                            if (isCurrent) {
                                                Icon(
                                                    imageVector = Icons.Filled.Check,
                                                    contentDescription = null,
                                                    tint = HostAccentBlue,
                                                    modifier = Modifier.size(16.dp),
                                                )
                                            }
                                        }
                                        if (idx != dir.recentWorkspaces.lastIndex) {
                                            HorizontalDivider(color = NolaColors.hairlineBorder)
                                        }
                                    }
                                }
                            }
                        }

                        HorizontalDivider(color = NolaColors.hairlineBorder)

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = stringResource(R.string.host_workspace_browse),
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            if (loading || switching) {
                                CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                            }
                        }

                        if (dir.path.isNotBlank()) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(
                                    text = dir.path,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                if (onSelectWorkspace != null) {
                                    val useCurrentEnabled = !switching
                                    Button(
                                        onClick = { onSelectWorkspace(dir.path) },
                                        enabled = useCurrentEnabled,
                                        colors = nolaPrimaryButtonColors(),
                                        border = nolaPrimaryButtonBorder(enabled = useCurrentEnabled),
                                        elevation = nolaFlatButtonElevation(),
                                        modifier = Modifier.heightIn(min = 36.dp),
                                    ) {
                                        Text(stringResource(R.string.host_workspace_use_current))
                                    }
                                }
                            }
                        }

                        dir.parent?.takeIf { it.isNotBlank() }?.let { parentPath ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(10.dp))
                                    .clickable(enabled = !loading && !switching) { onBrowse(parentPath) }
                                    .padding(horizontal = 10.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Filled.ArrowUpward,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(
                                    text = stringResource(R.string.host_workspace_parent),
                                    style = MaterialTheme.typography.bodyMedium,
                                )
                            }
                        }

                        if (dir.entries.isEmpty()) {
                            Text(
                                text = stringResource(R.string.host_workspace_empty),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(vertical = 6.dp),
                            )
                        } else {
                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                dir.entries.forEach { entry ->
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .clip(RoundedCornerShape(10.dp))
                                            .clickable(enabled = !loading && !switching) { onBrowse(entry.path) }
                                            .padding(horizontal = 10.dp, vertical = 8.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        Icon(
                                            painter = painterResource(R.drawable.nola_folder),
                                            contentDescription = null,
                                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                            modifier = Modifier.size(16.dp),
                                        )
                                        Text(
                                            text = entry.name.ifBlank { hostWorkspaceFolderLabel(entry.path, entry.path) },
                                            style = MaterialTheme.typography.bodyMedium,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f),
                                        )
                                        if (onSelectWorkspace != null) {
                                            TextButton(
                                                onClick = { onSelectWorkspace(entry.path) },
                                                enabled = !switching,
                                            ) {
                                                Text(stringResource(R.string.host_roster_switch))
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    Text(
                        text = stringResource(R.string.host_workspace_scope_note),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(top = 4.dp),
                    )
                } else {
                    // Tab 2: Host Models
                    if (hostModels.isEmpty()) {
                        Text(
                            text = stringResource(R.string.host_overview_no_models),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(vertical = 12.dp),
                        )
                    } else {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            hostModels.forEach { profile ->
                                val label = profile.displayName.ifBlank {
                                    profile.modelName.ifBlank { profile.profileId }
                                }
                                val modelValue = profile.modelName.ifBlank {
                                    profile.profileId.ifBlank { label }
                                }
                                val isDefault = hostDefaultModelName != null && (
                                    label.equals(hostDefaultModelName, ignoreCase = true) ||
                                        modelValue.equals(hostDefaultModelName, ignoreCase = true)
                                    )
                                val isActive = if (activeHostModelOverride.isNullOrBlank()) {
                                    isDefault
                                } else {
                                    activeHostModelOverride.equals(modelValue, ignoreCase = true) ||
                                        activeHostModelOverride.equals(profile.profileId, ignoreCase = true) ||
                                        activeHostModelOverride.equals(label, ignoreCase = true)
                                }
                                Surface(
                                    shape = RoundedCornerShape(20.dp),
                                    color = if (isActive) blueTint else MaterialTheme.colorScheme.surfaceContainerLow,
                                    border = BorderStroke(
                                        1.dp,
                                        if (isActive) blueBorder else NolaColors.glassBorder,
                                    ),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(20.dp))
                                        .clickable(enabled = !modelSwitching && onSelectModel != null) {
                                            onSelectModel?.invoke(if (isDefault) null else modelValue)
                                        }
                                        .testTag("host.sheet.model.${profile.profileId.ifBlank { modelValue }}"),
                                ) {
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(horizontal = 14.dp, vertical = 12.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Icon(
                                            painter = painterResource(R.drawable.nola_models),
                                            contentDescription = null,
                                            tint = if (isActive) HostAccentBlue else MaterialTheme.colorScheme.onSurfaceVariant,
                                            modifier = Modifier.size(18.dp),
                                        )
                                        Column(
                                            modifier = Modifier.weight(1f),
                                            verticalArrangement = Arrangement.spacedBy(2.dp),
                                        ) {
                                            Row(
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                            ) {
                                                Text(
                                                    text = label,
                                                    style = MaterialTheme.typography.bodyMedium,
                                                    fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Medium,
                                                    color = MaterialTheme.colorScheme.onSurface,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis,
                                                    modifier = Modifier.weight(1f, fill = false),
                                                )
                                                if (isDefault) {
                                                    NolaBadge(
                                                        text = stringResource(R.string.host_model_default_badge),
                                                        tint = HostAccentBlue,
                                                    )
                                                }
                                            }
                                            if (profile.modelName.isNotBlank() && profile.modelName != label) {
                                                Text(
                                                    text = profile.modelName,
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis,
                                                )
                                            }
                                        }
                                        if (modelSwitching && isActive) {
                                            CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                                        } else if (isActive) {
                                            Icon(
                                                imageVector = Icons.Filled.Check,
                                                contentDescription = null,
                                                tint = HostAccentBlue,
                                                modifier = Modifier.size(18.dp),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }

                    onManageHostModels?.let { openManage ->
                        OutlinedButton(
                            onClick = openManage,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(stringResource(R.string.model_connections_host_manage))
                        }
                    }
                }

                Spacer(modifier = Modifier.height(12.dp))
            }
        }
    }
}
