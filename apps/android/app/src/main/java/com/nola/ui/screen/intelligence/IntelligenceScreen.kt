package com.nola.ui.screen.intelligence

import com.nola.ui.components.dismissImeOnBlankTap
import com.nola.ui.screen.models.HostPairingSheet
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import com.nola.ui.components.GithubSkillSourceLink
import com.nola.ui.components.DiscardChangesDialog

import androidx.compose.animation.animateColorAsState
import com.nola.ui.components.rememberReduceMotionEnabled
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Extension
import androidx.compose.material.icons.filled.Lightbulb
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.domain.model.McpServerConfig
import com.nola.domain.model.UploadedContent
import com.nola.ui.components.NolaCompactEmptyState
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.NolaSwitch
import java.net.URI
import kotlinx.coroutines.launch

private data class IntelligenceEditor(
    val kind: IntelligenceEntryKind,
    val index: Int?,
    val initialValue: String
)

internal data class SkillEditor(val index: Int?, val skill: UploadedContent, val isEditable: Boolean = true,
    val snapshot: com.nola.data.local.AndroidApplicationRuntime.SkillEditorSnapshot? = null)
internal data class McpEditor(val index: Int?, val server: McpServerConfig, val isEditable: Boolean = true)
private sealed interface CapabilityDeletion {
    data class Skill(val skill: UploadedContent, val snapshot: com.nola.data.local.AndroidApplicationRuntime.SkillEditorSnapshot) : CapabilityDeletion
    data class Mcp(val index: Int, val name: String, val server: McpServerConfig) : CapabilityDeletion
}

enum class IntelligenceSection {
    MEMORY,
    EXTENSIONS
}

private enum class CapabilitySection {
    SKILLS,
    MCP,
    PLUGINS
}

internal const val INTELLIGENCE_CAPABILITY_SKILLS_TAB_TAG = "intelligence.capabilities.skills"
internal const val INTELLIGENCE_CAPABILITY_MCP_TAB_TAG = "intelligence.capabilities.mcp"

@Composable
fun IntelligenceScreen(
    viewModel: IntelligenceViewModel = hiltViewModel(),
    section: IntelligenceSection? = null,
    onBack: (() -> Unit)? = null,
    showHeaderTitle: Boolean = true,
) {
    val uriHandler = androidx.compose.ui.platform.LocalUriHandler.current
    val pluginHost by viewModel.pluginHostAddress.collectAsStateWithLifecycle(initialValue = "")
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val profile = state.profile
    val visibleSkillIndices = profile.uploadedSkills.indices.filter {
        state.skillAccess.getOrNull(it)?.canReadMetadata == true
    }
    val visibleMcpIndices = profile.mcpServers.indices.filter {
        state.mcpAccess.getOrNull(it)?.canReadMetadata == true
    }
    val readableEnabledSkillCount = visibleSkillIndices.count { index ->
        profile.uploadedSkills[index].enabled && state.skillAccess.getOrNull(index)?.canReadContent == true
    }
    val readableEnabledMcpCount = visibleMcpIndices.count { index ->
        profile.mcpServers[index].enabled && state.mcpAccess.getOrNull(index)?.canReadContent == true
    }
    var pairingHost by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
    var showGitHubSkillSheet by rememberSaveable { mutableStateOf(false) }
    var pendingGitHubAfterPairing by rememberSaveable { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    if (pairingHost) {
        HostPairingSheet(
            onDismiss = {
                pairingHost = false
                pendingGitHubAfterPairing = false
            },
            onVerified = { address ->
                pairingHost = false
                if (pendingGitHubAfterPairing) {
                    pendingGitHubAfterPairing = false
                    showGitHubSkillSheet = true
                } else {
                    viewModel.openPlugins(address, { pairingHost = true }, uriHandler::openUri)
                }
            }
        )
    }
    val newSkillTemplate = stringResource(R.string.chat_new_skill_template)
    val intelligenceEditorSaver = remember {
        listSaver<IntelligenceEditor?, Any?>(
            save = { item ->
                if (item == null) emptyList() else listOf(item.kind.name, item.index, item.initialValue)
            },
            restore = { saved ->
                if (saved.size < 3) null else {
                    val kind = runCatching { IntelligenceEntryKind.valueOf(saved[0] as String) }.getOrNull()
                    if (kind == null) null else IntelligenceEditor(kind, saved[1] as? Int, saved[2] as String)
                }
            },
        )
    }
    var editor by rememberSaveable(stateSaver = intelligenceEditorSaver) { mutableStateOf<IntelligenceEditor?>(null) }
    var skillEditor by remember { mutableStateOf<SkillEditor?>(null) }
    var savedSkillEditorOpen by rememberSaveable { mutableStateOf(false) }
    var savedSkillEditorIndex by rememberSaveable { mutableStateOf<Int?>(null) }
    var savedSkillEditorResourceId by rememberSaveable { mutableStateOf<String?>(null) }
    var savedMcpEditorOpen by rememberSaveable { mutableStateOf(false) }
    var savedMcpServerId by rememberSaveable { mutableStateOf<String?>(null) }
    var savedMcpRevision by rememberSaveable { mutableStateOf<Long?>(null) }
    val mcpEditor: McpEditor? = if (!savedMcpEditorOpen) null else {
        val id = savedMcpServerId
        if (id == null) {
            McpEditor(null, McpServerConfig(name = "", url = ""), isEditable = true)
        } else {
            val index = profile.mcpServers.indexOfFirst { it.serverId == id }
            val access = state.mcpAccess.getOrNull(index)
            profile.mcpServers.getOrNull(index)?.takeIf { access?.canReadContent == true }?.let { server ->
                McpEditor(index, server, isEditable = access?.canEditContent == true)
            }
        }
    }
    LaunchedEffect(savedSkillEditorOpen, savedSkillEditorResourceId, profile.uploadedSkills, state.isLoadingProfile, state.profileLoadError) {
        if (!savedSkillEditorOpen || skillEditor != null) return@LaunchedEffect
        val index = savedSkillEditorIndex
        if (index == null) {
            val resourceId = savedSkillEditorResourceId ?: java.util.UUID.randomUUID().toString().also {
                savedSkillEditorResourceId = it
            }
            skillEditor = SkillEditor(
                index = null,
                skill = UploadedContent(
                    name = "",
                    content = newSkillTemplate,
                    kind = "markdown",
                    resourceId = resourceId,
                ),
            )
        } else {
            val currentIndex = profile.uploadedSkills.indexOfFirst { it.resourceId == savedSkillEditorResourceId }
            val existing = profile.uploadedSkills.getOrNull(currentIndex)
            val permission = state.skillAccess.getOrNull(currentIndex)
            if (existing != null && permission?.canReadContent == true) {
                viewModel.openSkill(existing) { loaded, snapshot ->
                    if (savedSkillEditorOpen && savedSkillEditorResourceId == loaded.resourceId) {
                        skillEditor = SkillEditor(currentIndex, loaded, permission.canEditContent, snapshot)
                    }
                }
            } else if (!state.isLoadingProfile && state.profileLoadError == null) {
                savedSkillEditorOpen = false
                savedSkillEditorResourceId = null
                viewModel.reportStaleEditor()
            }
        }
    }
    var pendingDeletion by remember { mutableStateOf<CapabilityDeletion?>(null) }
    var pendingEntryDeletion by rememberSaveable(stateSaver = intelligenceEditorSaver) { mutableStateOf<IntelligenceEditor?>(null) }
    var activeSection by rememberSaveable(section) { mutableStateOf(section ?: IntelligenceSection.MEMORY) }
    var activeCapabilitySection by rememberSaveable { mutableStateOf(CapabilitySection.SKILLS) }
    val snackbarHostState = remember { SnackbarHostState() }
    LaunchedEffect(savedMcpEditorOpen, savedMcpServerId, mcpEditor, state.isLoadingProfile, state.profileLoadError) {
        if (savedMcpEditorOpen && savedMcpServerId != null && mcpEditor == null &&
            !state.isLoadingProfile && state.profileLoadError == null) {
            savedMcpEditorOpen = false
            savedMcpServerId = null
            viewModel.reportStaleEditor()
        }
    }
    val savedSnackbarMessage = stringResource(R.string.intelligence_changes_saved)
    var lastShownSaveRevision by remember { mutableStateOf(state.saveRevision) }
    LaunchedEffect(state.saveRevision) {
        if (state.saveRevision > lastShownSaveRevision) {
            lastShownSaveRevision = state.saveRevision
            snackbarHostState.showSnackbar(savedSnackbarMessage)
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize(),
        contentAlignment = Alignment.TopCenter
    ) {
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .widthIn(max = 1_020.dp),
            contentPadding = PaddingValues(
                start = 20.dp,
                end = 20.dp,
                top = if (showHeaderTitle) 20.dp else 8.dp,
                bottom = 20.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
        item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (onBack != null) {
                    IconButton(onClick = onBack) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = stringResource(R.string.common_back)
                        )
                    }
                    Spacer(Modifier.width(4.dp))
                }
                Column(modifier = Modifier.weight(1f)) {
                    if (showHeaderTitle) {
                        Text(
                            text = stringResource(when (section) {
                                IntelligenceSection.MEMORY -> R.string.intelligence_memories_title
                                IntelligenceSection.EXTENSIONS -> R.string.settings_capabilities
                                null -> R.string.intelligence_title
                            }),
                            style = MaterialTheme.typography.headlineSmall,
                            fontWeight = FontWeight.Bold
                        )
                    }
                    if (section != IntelligenceSection.EXTENSIONS) Text(
                        text = stringResource(R.string.intelligence_subtitle),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
                Box(
                    modifier = Modifier.size(28.dp),
                    contentAlignment = Alignment.Center
                ) {
                    if (state.isSaving || state.isLoadingProfile) {
                        CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp)
                    }
                }
            }
        }

        if (section == null) item {
            IntelligenceSectionSwitcher(
                selected = activeSection,
                onSelected = { activeSection = it }
            )
        }

        if (state.profileLoadError != null && (activeSection != IntelligenceSection.EXTENSIONS || activeCapabilitySection != CapabilitySection.PLUGINS)) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.intelligence_profile_load_failed), color = MaterialTheme.colorScheme.error)
                    OutlinedButton(onClick = viewModel::reloadProfile) { Text(stringResource(R.string.common_retry)) }
                }
            }
        }

        if (activeSection == IntelligenceSection.MEMORY) {
            item {
                IntelligenceHero(
                    preferences = profile.userPreferences.size,
                    memories = profile.longTermMemory.size,
                    knowledge = profile.uploadedDocuments.count { it.enabled }
                        + readableEnabledSkillCount
                        + readableEnabledMcpCount
                )
            }

            item {
                LearningStatusCard()
            }

            item {
                MemorySectionCard(
                    title = stringResource(R.string.intelligence_preferences_title),
                    subtitle = stringResource(R.string.intelligence_preferences_subtitle),
                    icon = Icons.Filled.Lightbulb,
                    tint = MaterialTheme.colorScheme.tertiary,
                    entries = profile.userPreferences,
                    emptyText = stringResource(R.string.intelligence_preferences_empty),
                    onAdd = { editor = IntelligenceEditor(IntelligenceEntryKind.Preference, null, "") },
                    onEdit = { index, value -> editor = IntelligenceEditor(IntelligenceEntryKind.Preference, index, value) },
                    onDelete = { pendingEntryDeletion = IntelligenceEditor(IntelligenceEntryKind.Preference, it, profile.userPreferences[it]) }
                )
            }

            item {
                MemorySectionCard(
                    title = stringResource(R.string.intelligence_memories_title),
                    subtitle = stringResource(R.string.intelligence_memories_subtitle),
                    icon = Icons.Filled.Psychology,
                    tint = MaterialTheme.colorScheme.primary,
                    entries = profile.longTermMemory,
                    emptyText = stringResource(R.string.intelligence_memories_empty),
                    onAdd = { editor = IntelligenceEditor(IntelligenceEntryKind.Memory, null, "") },
                    onEdit = { index, value -> editor = IntelligenceEditor(IntelligenceEntryKind.Memory, index, value) },
                    onDelete = { pendingEntryDeletion = IntelligenceEditor(IntelligenceEntryKind.Memory, it, profile.longTermMemory[it]) }
                )
            }

            item {
                KnowledgeAssetsCard(
                    documentCount = profile.uploadedDocuments.count { it.enabled }
                )
            }

            item {
                HowLearningWorksCard()
            }
        } else {
            item {
                CapabilityTypeSwitcher(activeCapabilitySection) { activeCapabilitySection = it }
            }
            when (activeCapabilitySection) {
                CapabilitySection.PLUGINS -> item {
                    if (pluginHost.isBlank()) Text(stringResource(R.string.harness_device_note),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton(
                        enabled = !state.openingPlugins,
                        onClick = { viewModel.openPlugins(pluginHost, { pairingHost = true }, uriHandler::openUri) },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("intelligence.harness.plugins")
                    ) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(pluginHost.ifBlank { stringResource(R.string.harness_connect) },
                                modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
                            if (state.openingPlugins) CircularProgressIndicator(modifier = Modifier.size(20.dp))
                        }
                    }
                }
                CapabilitySection.SKILLS -> item {
                    SkillLibraryCard(
                        skills = profile.uploadedSkills,
                        access = state.skillAccess,
                        onAdd = {
                            val resourceId = java.util.UUID.randomUUID().toString()
                            savedSkillEditorOpen = true
                            savedSkillEditorIndex = null
                            savedSkillEditorResourceId = resourceId
                            skillEditor = SkillEditor(
                                null,
                                UploadedContent(
                                    name = "",
                                    content = newSkillTemplate,
                                    kind = "markdown",
                                    resourceId = resourceId
                                )
                            )
                        },
                        onInstallFromGitHub = {
                            if (pluginHost.isBlank()) {
                                pendingGitHubAfterPairing = true
                                pairingHost = true
                            } else {
                                showGitHubSkillSheet = true
                            }
                        },
                        onEdit = { index, skill ->
                            val permission = state.skillAccess.getOrNull(index)
                            val editable = permission?.canEditContent == true
                            viewModel.openSkill(skill) { loaded, snapshot ->
                                savedSkillEditorOpen = true
                                savedSkillEditorIndex = index
                                savedSkillEditorResourceId = loaded.resourceId
                                skillEditor = SkillEditor(index, loaded, editable, snapshot)
                            }
                        },
                        onToggle = viewModel::setSkillEnabled,
                        onDelete = { _, skill ->
                            viewModel.openSkill(skill) { loaded, snapshot ->
                                pendingDeletion = CapabilityDeletion.Skill(loaded, snapshot)
                            }
                        }
                    )
                }
                CapabilitySection.MCP -> item {
                    McpLibraryCard(
                        servers = profile.mcpServers,
                        access = state.mcpAccess,
                        onAdd = {
                            savedMcpServerId = null
                            savedMcpRevision = null
                            savedMcpEditorOpen = true
                        },
                        onEdit = { _, server ->
                            savedMcpServerId = server.serverId
                            savedMcpRevision = server.canonicalRevision
                            savedMcpEditorOpen = true
                        },
                        onToggle = viewModel::setMcpEnabled,
                        onDelete = { index, server -> pendingDeletion = CapabilityDeletion.Mcp(index, server.name, server) }
                    )
                }
            }
        }
        }
        SnackbarHost(
            hostState = snackbarHostState,
            modifier = Modifier.align(Alignment.BottomCenter).padding(16.dp),
        )
    }

    pendingEntryDeletion?.let { target ->
        val entries = if (target.kind == IntelligenceEntryKind.Preference) profile.userPreferences else profile.longTermMemory
        val index = target.index
        val unchanged = index != null && entries.getOrNull(index) == target.initialValue
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { pendingEntryDeletion = null },
            title = { Text(stringResource(R.string.common_delete)) },
            text = { Column {
                Text(target.initialValue)
                Text(stringResource(if (unchanged) R.string.ui_delete_entry_message else R.string.ui_entry_changed))
            } },
            confirmButton = {
                Button(
                    enabled = unchanged,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                    onClick = {
                        if (index != null) viewModel.deleteEntry(target.kind, index, target.initialValue)
                        pendingEntryDeletion = null
                    },
                ) { Text(stringResource(R.string.common_delete)) }
            },
            dismissButton = { TextButton(onClick = { pendingEntryDeletion = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    editor?.let { activeEditor ->
        IntelligenceEditorDialog(
            editor = activeEditor,
            isSaving = state.isSaving,
            errorMessage = state.errorMessage,
            onDismiss = { editor = null; viewModel.clearError() },
            onSave = { value ->
                viewModel.saveEntry(activeEditor.kind, activeEditor.index, value) {
                    if (editor == activeEditor) editor = null
                }
            }
        )
    }

    skillEditor?.let { activeEditor ->
        SkillEditorDialog(
            editor = activeEditor,
            isSaving = state.isSaving,
            errorMessage = state.errorMessage,
            onDismiss = {
                skillEditor = null
                savedSkillEditorOpen = false
                savedSkillEditorIndex = null
                savedSkillEditorResourceId = null
                viewModel.clearError()
            },
            onSave = { name, description, content ->
                viewModel.saveSkill(activeEditor.skill, activeEditor.snapshot, name, description, content) {
                    if (skillEditor == activeEditor) {
                        skillEditor = null
                        savedSkillEditorOpen = false
                        savedSkillEditorIndex = null
                        savedSkillEditorResourceId = null
                    }
                }
            }
        )
    }

    mcpEditor?.let { activeEditor ->
        McpEditorDialog(
            editor = activeEditor,
            revisionChanged = activeEditor.index != null && (
                activeEditor.server.canonicalRevision != savedMcpRevision ||
                    state.rejectedMcpDraft == (activeEditor.server.serverId to savedMcpRevision)
                ),
            isSaving = state.isSaving,
            errorMessage = state.errorMessage,
            onDismiss = {
                savedMcpEditorOpen = false
                savedMcpServerId = null
                viewModel.clearError()
            },
            onSave = { name, url ->
                viewModel.saveMcpServer(activeEditor.server.takeIf { activeEditor.index != null }, name, url) {
                    if (savedMcpEditorOpen && savedMcpServerId == activeEditor.server.serverId.takeIf { activeEditor.index != null }) {
                        savedMcpEditorOpen = false
                        savedMcpServerId = null
                    }
                }
            }
        )
    }

    pendingDeletion?.let { target ->
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { pendingDeletion = null },
            title = { Text(stringResource(R.string.common_delete)) },
            text = {
                Text(
                    when (target) {
                        is CapabilityDeletion.Skill -> target.skill.name
                        is CapabilityDeletion.Mcp -> target.name
                    }
                )
            },
            confirmButton = {
                Button(
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                    onClick = {
                        when (target) {
                            is CapabilityDeletion.Skill -> viewModel.deleteSkill(target.skill, target.snapshot)
                            is CapabilityDeletion.Mcp -> viewModel.deleteMcpServer(target.server)
                        }
                        pendingDeletion = null
                    },
                ) { Text(stringResource(R.string.common_delete)) }
            },
            dismissButton = {
                TextButton(onClick = { pendingDeletion = null }) { Text(stringResource(R.string.common_cancel)) }
            }
        )
    }

    if (showGitHubSkillSheet) {
        val installedToastFormat = stringResource(R.string.skill_github_installed_success)
        GitHubSkillInstallSheet(
            state = state.gitHubSkillState,
            onDismiss = {
                showGitHubSkillSheet = false
                viewModel.clearGitHubSkillState()
            },
            onSearch = { query -> viewModel.searchGitHubSkills(query) },
            onInstall = { source, skillPath ->
                viewModel.installGitHubSkill(source, skillPath) { installed ->
                    val label = installed.name.ifBlank { source }
                    scope.launch {
                        snackbarHostState.showSnackbar(String.format(installedToastFormat, label))
                    }
                }
            },
        )
    }

    state.errorMessage?.takeIf { editor == null && skillEditor == null && mcpEditor == null }?.let { message ->
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = viewModel::clearError,
            title = { Text(stringResource(R.string.intelligence_save_error_title)) },
            text = { Text(message) },
            confirmButton = {
                TextButton(onClick = viewModel::clearError) { Text(stringResource(R.string.common_ok)) }
            }
        )
    }
}

@Composable
private fun CapabilityTypeSwitcher(selected: CapabilitySection, onSelect: (CapabilitySection) -> Unit) {
    val isDark = com.nola.ui.components.NolaColors.isDark
    val trackShape = CircleShape
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(com.nola.ui.components.NolaColors.segmentTrack, trackShape)
            .border(1.dp, com.nola.ui.components.NolaColors.glassBorder, trackShape)
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp)
    ) {
        CapabilitySection.entries.forEach { section ->
            val label = when (section) {
                CapabilitySection.SKILLS -> stringResource(R.string.chat_control_skills)
                CapabilitySection.MCP -> "MCP"
                CapabilitySection.PLUGINS -> stringResource(R.string.harness_plugins)
            }
            val tag = when (section) {
                CapabilitySection.SKILLS -> INTELLIGENCE_CAPABILITY_SKILLS_TAB_TAG
                CapabilitySection.MCP -> INTELLIGENCE_CAPABILITY_MCP_TAB_TAG
                CapabilitySection.PLUGINS -> "intelligence.capabilities.plugins"
            }
            val isSelected = section == selected
            val itemShape = CircleShape
            Surface(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 42.dp)
                    .clip(itemShape)
                    .testTag(tag)
                    .selectable(selected = isSelected, role = Role.Tab, onClick = { onSelect(section) }),
                shape = itemShape,
                color = if (isSelected) com.nola.ui.components.NolaColors.segmentSelected else Color.Transparent,
                contentColor = if (isSelected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant
            ) {
                Box(Modifier.padding(horizontal = 6.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
                    Text(
                        label,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        textAlign = androidx.compose.ui.text.style.TextAlign.Center
                    )
                }
            }
        }
    }
}

@Composable
private fun IntelligenceSectionSwitcher(
    selected: IntelligenceSection,
    onSelected: (IntelligenceSection) -> Unit
) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(999.dp),
        color = com.nola.ui.components.NolaColors.segmentTrack,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(3.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            IntelligenceSectionChoice(
                title = stringResource(R.string.intelligence_memories_title),
                icon = Icons.Filled.Psychology,
                selected = selected == IntelligenceSection.MEMORY,
                modifier = Modifier.weight(1f),
                onClick = { onSelected(IntelligenceSection.MEMORY) }
            )
            IntelligenceSectionChoice(
                title = stringResource(R.string.chat_skills_extended_context),
                icon = Icons.Filled.Extension,
                selected = selected == IntelligenceSection.EXTENSIONS,
                modifier = Modifier.weight(1f),
                onClick = { onSelected(IntelligenceSection.EXTENSIONS) }
            )
        }
    }
}

@Composable
private fun IntelligenceSectionChoice(
    title: String,
    icon: ImageVector,
    selected: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit
) {
    Surface(
        onClick = onClick,
        modifier = modifier.heightIn(min = 44.dp),
        shape = RoundedCornerShape(999.dp),
        color = selectionBackground(selected),
        tonalElevation = 0.dp
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.Center,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Icon(
                icon,
                contentDescription = null,
                modifier = Modifier.size(17.dp),
                tint = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant
            )
            Spacer(Modifier.width(7.dp))
            Text(
                title,
                style = MaterialTheme.typography.labelLarge,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                softWrap = true
            )
        }
    }
}

@Composable
private fun selectionBackground(selected: Boolean): Color {
    val reduceMotion = rememberReduceMotionEnabled()
    val color by animateColorAsState(
        targetValue = if (selected) MaterialTheme.colorScheme.primaryContainer else Color.Transparent,
        animationSpec = com.nola.ui.components.nolaTween(NolaMotion.fast, reduceMotion),
        label = "intelligence-selection-background"
    )
    return color
}

@Composable
private fun IntelligenceHero(preferences: Int, memories: Int, knowledge: Int) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        Column(
            modifier = Modifier
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(shape = RoundedCornerShape(15.dp), color = MaterialTheme.colorScheme.primary.copy(alpha = 0.11f)) {
                    Icon(
                        Icons.Filled.Psychology,
                        contentDescription = null,
                        modifier = Modifier.padding(12.dp),
                        tint = MaterialTheme.colorScheme.primary
                    )
                }
                Column {
                    Text(stringResource(R.string.intelligence_hero_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                    Text(stringResource(R.string.intelligence_hero_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                IntelligenceMetric(stringResource(R.string.intelligence_metric_preferences), preferences, Modifier.weight(1f))
                IntelligenceMetric(stringResource(R.string.intelligence_metric_memories), memories, Modifier.weight(1f))
                IntelligenceMetric(stringResource(R.string.intelligence_metric_knowledge), knowledge, Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun IntelligenceMetric(label: String, value: Int, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier
            .padding(horizontal = 4.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp)
    ) {
        Text(value.toString(), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun LearningStatusCard() {
    Surface(shape = RoundedCornerShape(12.dp), color = Color.Transparent) {
        Row(modifier = Modifier.padding(16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
            Icon(Icons.Filled.AutoAwesome, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.intelligence_learning_active), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold)
                Text(stringResource(R.string.intelligence_learning_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun MemorySectionCard(
    title: String,
    subtitle: String,
    icon: ImageVector,
    tint: Color,
    entries: List<String>,
    emptyText: String,
    onAdd: () -> Unit,
    onEdit: (Int, String) -> Unit,
    onDelete: (Int) -> Unit
) {
    val reduceMotion = rememberReduceMotionEnabled()
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
        modifier = Modifier.animateContentSize(
            animationSpec = com.nola.ui.components.nolaTween(NolaMotion.base, reduceMotion)
        )
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
                Surface(shape = RoundedCornerShape(12.dp), color = tint.copy(alpha = 0.10f)) {
                    Icon(icon, contentDescription = null, modifier = Modifier.padding(9.dp), tint = tint)
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                    Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                IconButton(onClick = onAdd) {
                    Icon(Icons.Filled.Add, stringResource(R.string.intelligence_add))
                }
            }

            if (entries.isEmpty()) {
                NolaCompactEmptyState(
                    icon = icon,
                    title = stringResource(R.string.intelligence_empty_title),
                    message = emptyText,
                    modifier = Modifier.padding(top = 4.dp)
                )
            } else {
                Column(modifier = Modifier.padding(top = 8.dp)) {
                    entries.forEachIndexed { index, value ->
                        if (index > 0) HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
                        IntelligenceEntryRow(
                            text = value,
                            onEdit = { onEdit(index, value) },
                            onDelete = { onDelete(index) }
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun IntelligenceEntryRow(text: String, onEdit: () -> Unit, onDelete: () -> Unit) {
    var menuExpanded by remember { mutableStateOf(false) }
    Row(modifier = Modifier.padding(vertical = 10.dp), verticalAlignment = Alignment.Top) {
        Box(
            modifier = Modifier
                .padding(top = 7.dp)
                .size(5.dp)
                .background(MaterialTheme.colorScheme.primary, RoundedCornerShape(50))
        )
        Spacer(Modifier.width(10.dp))
        Text(text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        Box {
            IconButton(onClick = { menuExpanded = true }, modifier = Modifier.size(48.dp)) {
                Icon(Icons.Filled.MoreVert, stringResource(R.string.intelligence_more))
            }
            DropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.intelligence_edit)) },
                    leadingIcon = { Icon(Icons.Filled.Edit, contentDescription = null) },
                    onClick = { menuExpanded = false; onEdit() }
                )
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.intelligence_delete), color = MaterialTheme.colorScheme.error) },
                    leadingIcon = { Icon(Icons.Filled.Delete, contentDescription = null, tint = MaterialTheme.colorScheme.error) },
                    onClick = { menuExpanded = false; onDelete() }
                )
            }
        }
    }
}

@Composable
private fun KnowledgeAssetsCard(documentCount: Int) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(13.dp)) {
            Text(stringResource(R.string.intelligence_knowledge_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            KnowledgeAssetRow(Icons.Filled.Description, stringResource(R.string.intelligence_documents_title), stringResource(R.string.intelligence_documents_count, documentCount))
        }
    }
}

@Composable
private fun SkillLibraryCard(
    skills: List<UploadedContent>,
    access: List<com.nola.core.AndroidManagedResourceAccessProjection>,
    onAdd: () -> Unit,
    onInstallFromGitHub: () -> Unit,
    onEdit: (Int, UploadedContent) -> Unit,
    onToggle: (UploadedContent, Boolean) -> Unit,
    onDelete: (Int, UploadedContent) -> Unit
) {
    CapabilityLibraryCard(
        title = stringResource(R.string.chat_skill_library),
        detail = stringResource(R.string.chat_skill_library_desc),
        addLabel = stringResource(R.string.chat_create_template_skill),
        onAdd = onAdd,
        secondaryAction = {
            OutlinedButton(
                onClick = onInstallFromGitHub,
                shape = CircleShape,
                modifier = Modifier.heightIn(min = 44.dp).testTag("intelligence.skills.github.open"),
            ) {
                Text(stringResource(R.string.skill_github_install_button))
            }
        },
        isEmpty = skills.indices.none { access.getOrNull(it)?.canReadMetadata == true },
        emptyTitle = stringResource(R.string.intelligence_capability_empty_title),
        emptyText = stringResource(R.string.chat_no_skill_help)
    ) {
        CapabilityGrid(skills.withIndex().filter { access.getOrNull(it.index)?.canReadMetadata == true }) { (index, skill), modifier ->
            val permission = access.getOrNull(index)
            CapabilityTile(
                title = skill.name.ifBlank { stringResource(R.string.chat_untitled_skill) },
                detail = if (permission?.canReadContent == true) {
                    skillGalleryPreview(skill.content)
                } else {
                    stringResource(R.string.intelligence_resource_content_locked)
                },
                icon = R.drawable.nola_file,
                enabled = skill.enabled,
                canReadContent = permission?.canReadContent == true,
                canEdit = permission?.canEditContent == true,
                canDelete = permission?.canDelete == true,
                modifier = modifier,
                onToggle = { onToggle(skill, it) },
                onEdit = { onEdit(index, skill) },
                onDelete = { onDelete(index, skill) }
            )
        }
    }
}

@Composable
private fun McpLibraryCard(
    servers: List<McpServerConfig>,
    access: List<com.nola.core.AndroidManagedResourceAccessProjection>,
    onAdd: () -> Unit,
    onEdit: (Int, McpServerConfig) -> Unit,
    onToggle: (McpServerConfig, Boolean) -> Unit,
    onDelete: (Int, McpServerConfig) -> Unit
) {
    CapabilityLibraryCard(
        title = stringResource(R.string.chat_mcp_endpoints),
        detail = stringResource(R.string.mcp_mobile_http_execution),
        addLabel = stringResource(R.string.chat_add_mcp_endpoint),
        onAdd = onAdd,
        isEmpty = servers.indices.none { access.getOrNull(it)?.canReadMetadata == true },
        emptyTitle = stringResource(R.string.intelligence_capability_empty_title),
        emptyText = stringResource(R.string.chat_no_mcp_endpoints)
    ) {
        CapabilityGrid(servers.withIndex().filter { access.getOrNull(it.index)?.canReadMetadata == true }) { (index, server), modifier ->
            val permission = access.getOrNull(index)
            CapabilityTile(
                title = server.name.ifBlank { stringResource(R.string.chat_new_mcp_server) },
                detail = if (permission?.canReadContent == true) {
                    server.url.ifBlank { stringResource(R.string.chat_mcp_endpoint_placeholder) }
                } else {
                    stringResource(R.string.intelligence_resource_content_locked)
                },
                icon = R.drawable.nola_link,
                enabled = server.enabled,
                canReadContent = permission?.canReadContent == true,
                canEdit = permission?.canEditContent == true,
                canDelete = permission?.canDelete == true,
                modifier = modifier,
                onToggle = { onToggle(server, it) },
                onEdit = { onEdit(index, server) },
                onDelete = { onDelete(index, server) }
            )
        }
    }
}

@Composable
private fun CapabilityLibraryCard(
    title: String,
    detail: String,
    addLabel: String,
    onAdd: () -> Unit,
    isEmpty: Boolean,
    emptyTitle: String,
    emptyText: String,
    secondaryAction: (@Composable () -> Unit)? = null,
    content: @Composable () -> Unit
) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Column {
            Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (isEmpty) {
            NolaEmptyState(
                icon = Icons.Filled.Extension,
                title = emptyTitle,
                message = emptyText,
                action = {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Button(
                            onClick = onAdd,
                            shape = CircleShape,
                            colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                            border = com.nola.ui.components.nolaPrimaryButtonBorder(),
                            elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                            contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp),
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) { Text(addLabel) }
                        secondaryAction?.invoke()
                    }
                },
            )
        } else {
            content()
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = onAdd) { Text(addLabel) }
                secondaryAction?.invoke()
            }
        }
    }
}

@Composable
private fun <T> CapabilityGrid(
    entries: List<IndexedValue<T>>,
    content: @Composable (IndexedValue<T>, Modifier) -> Unit
) {
    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        val columnCount = when {
            maxWidth >= 760.dp -> 3
            maxWidth >= 460.dp -> 2
            else -> 1
        }
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            entries.chunked(columnCount).forEach { rowItems ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.Top
                ) {
                    rowItems.forEach { entry ->
                        content(entry, Modifier.weight(1f))
                    }
                    repeat(columnCount - rowItems.size) {
                        Spacer(Modifier.weight(1f))
                    }
                }
            }
        }
    }
}

@Composable
private fun CapabilityTile(
    title: String,
    detail: String,
    icon: Int,
    enabled: Boolean,
    canReadContent: Boolean,
    canEdit: Boolean,
    canDelete: Boolean,
    modifier: Modifier = Modifier,
    onToggle: (Boolean) -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit
) {
    var menuExpanded by remember { mutableStateOf(false) }
    Surface(
        onClick = { if (canReadContent) onEdit() },
        enabled = canReadContent,
        modifier = modifier.heightIn(min = 132.dp),
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        tonalElevation = 0.dp,
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder)
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(9.dp)
        ) {
            Row(verticalAlignment = Alignment.Top) {
                Surface(
                    shape = RoundedCornerShape(11.dp),
                    color = MaterialTheme.colorScheme.primary.copy(alpha = 0.09f)
                ) {
                    Icon(
                        painterResource(icon),
                        contentDescription = null,
                        modifier = Modifier.padding(8.dp).size(18.dp),
                        tint = MaterialTheme.colorScheme.primary
                    )
                }
                Spacer(Modifier.weight(1f))
                NolaSwitch(
                    checked = enabled,
                    onCheckedChange = onToggle,
                    modifier = Modifier.semantics { contentDescription = title },
                    enabled = canEdit,
                )
            }

            Text(
                title,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis
            )

            if (detail.isNotBlank()) {
                Text(
                    detail.replace("\n", " ").trim(),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    stringResource(
                        when {
                            !canReadContent -> R.string.intelligence_locked
                            canEdit -> R.string.intelligence_edit
                            else -> R.string.intelligence_view
                        }
                    ),
                    modifier = Modifier.weight(1f),
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.primary
                )
                if (canDelete) Box {
                    com.nola.ui.components.NolaIconButton(label = stringResource(R.string.intelligence_more), onClick = { menuExpanded = true }, modifier = Modifier.size(48.dp)) {
                        Icon(painterResource(R.drawable.nola_more), contentDescription = stringResource(R.string.intelligence_more))
                    }
                    DropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
                        DropdownMenuItem(text = { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) }, leadingIcon = { Icon(Icons.Filled.Delete, null, tint = MaterialTheme.colorScheme.error) }, onClick = { menuExpanded = false; onDelete() })
                    }
                }
            }
        }
    }
}

private fun skillGalleryPreview(content: String): String = content
    .lineSequence()
    .map(String::trim)
    .filter { line ->
        line.isNotBlank()
            && line != "---"
            && !line.startsWith("#")
            && !line.startsWith("name:", ignoreCase = true)
            && !line.startsWith("description:", ignoreCase = true)
    }
    .take(3)
    .joinToString(" ")
    .replace(Regex("\\s+"), " ")
    .trim()

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SkillEditorDialog(editor: SkillEditor, isSaving: Boolean, errorMessage: String?, onDismiss: () -> Unit, onSave: (String, String, String) -> Unit) {
    val editorKey = editor.skill.resourceId ?: editor.index?.toString() ?: editor.skill.name
    var name by rememberSaveable(editorKey) { mutableStateOf(editor.skill.name) }
    var description by rememberSaveable(editorKey) { mutableStateOf(editor.skill.description) }
    var content by rememberSaveable(editorKey) { mutableStateOf(editor.skill.content) }
    var discard by rememberSaveable(editorKey) { mutableStateOf(false) }
    val dirty = editor.isEditable && (name != editor.skill.name || description != editor.skill.description || content != editor.skill.content)
    val requestDismiss = {
        if (!isSaving) {
            if (dirty) discard = true
            else onDismiss()
        }
    }
    if (discard) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { discard = false })
    val sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(isSaving, dirty) { discard = true }
    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        onDismissRequest = requestDismiss,
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .fillMaxHeight(0.9f)
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp),
        ) {
            Text(
                when {
                    !editor.isEditable -> stringResource(R.string.intelligence_view)
                    editor.index == null -> stringResource(R.string.chat_new_skill)
                    else -> stringResource(R.string.intelligence_edit)
                },
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(bottom = 12.dp),
            )
            Column(
                modifier = Modifier.weight(1f).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (isSaving) androidx.compose.material3.LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                if (errorMessage != null) Text(
                    errorMessage.ifBlank { stringResource(R.string.intelligence_editor_save_failed) },
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                )
                GithubSkillSourceLink(editor.skill)
                OutlinedTextField(name, { name = it }, modifier = Modifier.fillMaxWidth().testTag("skill.editor.name"), label = { Text(stringResource(R.string.chat_skill_name)) }, singleLine = true, enabled = editor.isEditable && !isSaving)
                OutlinedTextField(description, { description = it }, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.chat_skill_description)) }, maxLines = 3, enabled = editor.isEditable && !isSaving)
                OutlinedTextField(
                    value = content,
                    onValueChange = { content = it },
                    modifier = Modifier.fillMaxWidth().testTag("skill.editor.content"),
                    label = { Text(stringResource(R.string.chat_skill_content)) },
                    supportingText = { Text(stringResource(R.string.intelligence_skill_characters, content.length)) },
                    minLines = 6,
                    maxLines = 14,
                    enabled = editor.isEditable && !isSaving,
                )
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            Row(
                modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = requestDismiss, enabled = !isSaving) {
                    Text(stringResource(if (editor.isEditable) R.string.common_cancel else R.string.common_ok))
                }
                if (editor.isEditable) {
                    val saveSkillEnabled = !isSaving && name.isNotBlank() && content.isNotBlank()
                    Button(
                        onClick = { onSave(name, description, content) },
                        enabled = saveSkillEnabled,
                        shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                        colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                        border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = saveSkillEnabled),
                        elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                        modifier = Modifier.heightIn(min = 44.dp),
                    ) {
                        Text(stringResource(R.string.common_save))
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun McpEditorDialog(
    editor: McpEditor,
    revisionChanged: Boolean,
    isSaving: Boolean,
    errorMessage: String?,
    onDismiss: () -> Unit,
    onSave: (String, String) -> Unit
) {
    val editorKey = editor.server.resourceId ?: editor.index?.toString() ?: editor.server.serverId
    var name by rememberSaveable(editorKey) { mutableStateOf(editor.server.name) }
    var url by rememberSaveable(editorKey) { mutableStateOf(editor.server.url) }
    var discard by rememberSaveable(editorKey) { mutableStateOf(false) }
    val dirty = editor.isEditable && (name != editor.server.name || url != editor.server.url)
    val requestDismiss = {
        if (!isSaving) {
            if (dirty) discard = true
            else onDismiss()
        }
    }
    if (discard) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { discard = false })
    val normalizedUrl = url.trim()
    val isValidUrl = remember(normalizedUrl) {
        val parsed = runCatching { URI(normalizedUrl) }.getOrNull()
        parsed != null && parsed.scheme?.lowercase() in setOf("http", "https") && !parsed.host.isNullOrBlank()
    }
    val sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(isSaving, dirty) { discard = true }
    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        onDismissRequest = requestDismiss,
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                when {
                    !editor.isEditable -> stringResource(R.string.intelligence_view)
                    editor.index == null -> stringResource(R.string.chat_new_mcp_server)
                    else -> stringResource(R.string.intelligence_edit)
                },
                style = MaterialTheme.typography.titleLarge,
            )
            OutlinedTextField(name, { name = it }, modifier = Modifier.fillMaxWidth().testTag("mcp.editor.name"), label = { Text(stringResource(R.string.scheduled_name)) }, singleLine = true, enabled = editor.isEditable && !isSaving)
            OutlinedTextField(
                value = url,
                onValueChange = { url = it },
                modifier = Modifier.fillMaxWidth().testTag("mcp.editor.endpoint"),
                label = { Text(stringResource(R.string.chat_endpoint_url)) },
                placeholder = { Text(stringResource(R.string.chat_mcp_endpoint_placeholder)) },
                supportingText = {
                    if (url.isNotBlank() && !isValidUrl) {
                        Text(stringResource(R.string.chat_mcp_endpoint_invalid))
                    }
                },
                isError = url.isNotBlank() && !isValidUrl,
                singleLine = true,
                enabled = editor.isEditable && !isSaving,
            )
            if (isSaving) androidx.compose.material3.LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            val feedback = if (revisionChanged) stringResource(R.string.ui_edit_review_version) else errorMessage
            feedback?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
            Row(
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = requestDismiss, enabled = !isSaving) {
                    Text(stringResource(if (editor.isEditable) R.string.common_cancel else R.string.common_ok))
                }
                if (editor.isEditable) {
                    val saveMcpEnabled = !isSaving && !revisionChanged && name.isNotBlank() && isValidUrl
                    Button(
                        onClick = { onSave(name, normalizedUrl) },
                        enabled = saveMcpEnabled,
                        shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                        colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                        border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = saveMcpEnabled),
                        elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                        modifier = Modifier.heightIn(min = 44.dp),
                    ) {
                        Text(stringResource(R.string.common_save))
                    }
                }
            }
        }
    }
}

@Composable
private fun KnowledgeAssetRow(icon: ImageVector, title: String, detail: String) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
        Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
        Column {
            Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
            Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun HowLearningWorksCard() {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f),
        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
    ) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Filled.Check, contentDescription = null, modifier = Modifier.size(17.dp), tint = MaterialTheme.colorScheme.primary)
                Text(stringResource(R.string.intelligence_how_title), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
            }
            Text(stringResource(R.string.intelligence_how_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun IntelligenceEditorDialog(
    editor: IntelligenceEditor,
    isSaving: Boolean,
    errorMessage: String?,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit
) {
    var value by rememberSaveable(editor.kind, editor.index) { mutableStateOf(editor.initialValue) }
    var discard by rememberSaveable(editor.kind, editor.index) { mutableStateOf(false) }
    val requestDismiss = {
        if (!isSaving) {
            if (value != editor.initialValue) discard = true else onDismiss()
        }
    }
    if (discard) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { discard = false })
    val title = when (editor.kind) {
        IntelligenceEntryKind.Preference -> if (editor.index == null) stringResource(R.string.intelligence_add_preference) else stringResource(R.string.intelligence_edit_preference)
        IntelligenceEntryKind.Memory -> if (editor.index == null) stringResource(R.string.intelligence_add_memory) else stringResource(R.string.intelligence_edit_memory)
    }
    com.nola.ui.components.NolaAlertDialog(
        modifier = Modifier.dismissImeOnBlankTap().imePadding(),
        onDismissRequest = requestDismiss,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (isSaving) androidx.compose.material3.LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                errorMessage?.let {
                    Text(
                        it.ifBlank { stringResource(R.string.intelligence_editor_save_failed) },
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                TextField(
                    value = value,
                    onValueChange = { value = it },
                    modifier = Modifier.fillMaxWidth(),
                    placeholder = { Text(stringResource(R.string.intelligence_editor_placeholder)) },
                    minLines = 2,
                    maxLines = 5,
                    enabled = !isSaving,
                )
            }
        },
        dismissButton = {
            TextButton(onClick = requestDismiss, enabled = !isSaving) { Text(stringResource(R.string.common_cancel)) }
        },
        confirmButton = {
            val saveEntryEnabled = !isSaving && value.isNotBlank()
            Button(
                onClick = { onSave(value) },
                enabled = saveEntryEnabled,
                shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = saveEntryEnabled),
                elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                modifier = Modifier.heightIn(min = 44.dp),
            ) {
                Text(stringResource(R.string.intelligence_save))
            }
        }
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun GitHubSkillInstallSheet(
    state: GitHubSkillSheetState,
    onDismiss: () -> Unit,
    onSearch: (String) -> Unit,
    onInstall: (source: String, skillPath: String?) -> Unit,
) {
    var searchQuery by rememberSaveable { mutableStateOf("") }
    var directSource by rememberSaveable { mutableStateOf("") }
    var directSkillPath by rememberSaveable { mutableStateOf("") }
    val busy = state.isSearching || state.isInstalling

    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        onDismissRequest = { if (!state.isInstalling) onDismiss() },
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .fillMaxHeight(0.9f)
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp),
        ) {
            Text(
                text = stringResource(R.string.skill_github_sheet_title),
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = stringResource(R.string.skill_github_sheet_subtitle),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 4.dp, bottom = 12.dp),
            )

            Column(
                modifier = Modifier
                    .weight(1f)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                state.errorMessage?.takeIf { it.isNotBlank() }?.let { message ->
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.6f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.28f)),
                        modifier = Modifier.fillMaxWidth().testTag("skill.github.error"),
                    ) {
                        Text(
                            text = message,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(14.dp),
                        )
                    }
                }

                state.installedMessage?.takeIf { it.isNotBlank() }?.let { message ->
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.65f),
                        border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                        modifier = Modifier.fillMaxWidth().testTag("skill.github.success"),
                    ) {
                        Text(
                            text = message,
                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(14.dp),
                        )
                    }
                }

                Text(
                    text = stringResource(R.string.skill_github_search_section),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedTextField(
                        value = searchQuery,
                        onValueChange = { searchQuery = it },
                        modifier = Modifier.weight(1f).testTag("skill.github.search.input"),
                        shape = RoundedCornerShape(999.dp),
                        placeholder = { Text(stringResource(R.string.skill_github_search_placeholder)) },
                        leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                        singleLine = true,
                        enabled = !state.isSearching,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        keyboardActions = KeyboardActions(
                            onSearch = {
                                if (searchQuery.isNotBlank() && !state.isSearching) {
                                    onSearch(searchQuery)
                                }
                            }
                        ),
                    )
                    Button(
                        onClick = { onSearch(searchQuery) },
                        enabled = !state.isSearching && searchQuery.isNotBlank(),
                        shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                        colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                        border = com.nola.ui.components.nolaPrimaryButtonBorder(
                            enabled = !state.isSearching && searchQuery.isNotBlank(),
                        ),
                        elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                        modifier = Modifier.heightIn(min = 48.dp).testTag("skill.github.search.submit"),
                    ) {
                        Text(stringResource(R.string.skill_github_search_action))
                    }
                }

                if (state.isSearching) {
                    androidx.compose.material3.LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }

                if (state.results.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        state.results.forEach { item ->
                            val isThisInstalling = state.isInstalling && state.installingSource == item.repo
                            Surface(
                                shape = RoundedCornerShape(20.dp),
                                color = MaterialTheme.colorScheme.surface,
                                border = BorderStroke(1.dp, com.nola.ui.components.NolaColors.glassBorder),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Row(
                                    modifier = Modifier.padding(12.dp),
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(
                                        modifier = Modifier.weight(1f),
                                        verticalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Text(
                                                text = item.repo,
                                                style = MaterialTheme.typography.titleSmall,
                                                fontWeight = FontWeight.SemiBold,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                                modifier = Modifier.weight(1f, fill = false),
                                            )
                                            Row(
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(2.dp),
                                            ) {
                                                Icon(
                                                    imageVector = Icons.Filled.Star,
                                                    contentDescription = null,
                                                    modifier = Modifier.size(14.dp),
                                                    tint = MaterialTheme.colorScheme.primary,
                                                )
                                                Text(
                                                    text = item.stars.toString(),
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                )
                                            }
                                        }
                                        item.description?.takeIf { it.isNotBlank() }?.let { desc ->
                                            Text(
                                                text = desc,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                maxLines = 2,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                    }
                                    OutlinedButton(
                                        onClick = { onInstall(item.repo, null) },
                                        enabled = !state.isInstalling,
                                        shape = CircleShape,
                                        modifier = Modifier.heightIn(min = 40.dp),
                                    ) {
                                        if (isThisInstalling) {
                                            CircularProgressIndicator(
                                                modifier = Modifier.size(16.dp),
                                                strokeWidth = 2.dp,
                                            )
                                        } else {
                                            Text(stringResource(R.string.skill_github_install_action))
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if (state.hasSearched && !state.isSearching) {
                    Text(
                        text = stringResource(R.string.skill_github_search_empty),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                HorizontalDivider(
                    thickness = 0.5.dp,
                    color = MaterialTheme.colorScheme.outlineVariant,
                    modifier = Modifier.padding(vertical = 4.dp),
                )

                Text(
                    text = stringResource(R.string.skill_github_direct_title),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                OutlinedTextField(
                    value = directSource,
                    onValueChange = { directSource = it },
                    modifier = Modifier.fillMaxWidth().testTag("skill.github.direct.source"),
                    label = { Text(stringResource(R.string.skill_github_source_label)) },
                    placeholder = { Text(stringResource(R.string.skill_github_source_placeholder)) },
                    singleLine = true,
                    enabled = !state.isInstalling,
                )
                OutlinedTextField(
                    value = directSkillPath,
                    onValueChange = { directSkillPath = it },
                    modifier = Modifier.fillMaxWidth().testTag("skill.github.direct.path"),
                    label = { Text(stringResource(R.string.skill_github_path_label)) },
                    placeholder = { Text(stringResource(R.string.skill_github_path_placeholder)) },
                    singleLine = true,
                    enabled = !state.isInstalling,
                )
                val directInstallEnabled = !state.isInstalling && directSource.isNotBlank()
                Button(
                    onClick = { onInstall(directSource, directSkillPath.takeIf { it.isNotBlank() }) },
                    enabled = directInstallEnabled,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = directInstallEnabled),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("skill.github.direct.install"),
                ) {
                    if (state.isInstalling && state.installingSource == directSource.trim()) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                        )
                    } else {
                        Text(stringResource(R.string.skill_github_install_action))
                    }
                }
                Spacer(Modifier.size(8.dp))
            }

            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            Row(
                modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = onDismiss, enabled = !busy) {
                    Text(stringResource(R.string.common_close))
                }
            }
        }
    }
}
