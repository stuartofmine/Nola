package com.nola.ui.screen.intelligence

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.core.AndroidManagedResourceAccessProjection
import com.nola.data.local.AndroidApplicationRuntime.SkillEditorSnapshot
import com.nola.domain.model.McpServerConfig
import com.nola.domain.model.UploadedContent
import com.nola.ui.components.*
import com.nola.ui.screen.models.HostPairingSheet
import java.net.URI
import java.util.UUID
import kotlinx.coroutines.launch

private data class IntelligenceEditor(
    val kind: IntelligenceEntryKind, val index: Int?, val initialValue: String,
    val recordId: String? = null, val updatedAt: Long? = null,
)
internal data class SkillEditor(val index: Int?, val skill: UploadedContent, val isEditable: Boolean = true, val snapshot: SkillEditorSnapshot? = null)
internal data class McpEditor(val index: Int?, val server: McpServerConfig, val isEditable: Boolean = true)
private sealed interface CapabilityDeletion {
    data class Skill(val skill: UploadedContent, val snapshot: SkillEditorSnapshot) : CapabilityDeletion
    data class Mcp(val index: Int, val name: String, val server: McpServerConfig) : CapabilityDeletion
}

enum class IntelligenceSection { MEMORY, EXTENSIONS }
private enum class CapabilitySection { SKILLS, TOOLS, MCP, PLUGINS }

internal const val INTELLIGENCE_CAPABILITY_SKILLS_TAB_TAG = "intelligence.capabilities.skills"
internal const val INTELLIGENCE_CAPABILITY_TOOLS_TAB_TAG = "intelligence.capabilities.tools"
internal const val INTELLIGENCE_CAPABILITY_MCP_TAB_TAG = "intelligence.capabilities.mcp"

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun IntelligenceScreen(
    viewModel: IntelligenceViewModel = hiltViewModel(),
    section: IntelligenceSection? = null,
    onBack: (() -> Unit)? = null,
    showHeaderTitle: Boolean = true,
) {
    val uriHandler = LocalUriHandler.current
    val pluginHost by viewModel.pluginHostAddress.collectAsStateWithLifecycle(initialValue = "")
    val state = viewModel.uiState.collectAsStateWithLifecycle().value
    val profile = state.profile
    var pairingHost by rememberSaveable { mutableStateOf(false) }
    var showGitHubSkillSheet by rememberSaveable { mutableStateOf(false) }
    if (pairingHost) {
        HostPairingSheet(onDismiss = { pairingHost = false }, onVerified = { address ->
            pairingHost = false; viewModel.openPlugins(address, { pairingHost = true }, uriHandler::openUri)
        })
    }
    val newSkillTemplate = stringResource(R.string.chat_new_skill_template)
    val intelligenceEditorSaver = remember {
        listSaver<IntelligenceEditor?, Any?>(
            save = { if (it == null) emptyList() else listOf(it.kind.name, it.index, it.initialValue, it.recordId, it.updatedAt) },
            restore = { saved ->
                if (saved.size < 3) null else runCatching { IntelligenceEntryKind.valueOf(saved[0] as String) }.getOrNull()?.let { kind ->
                    IntelligenceEditor(kind, saved[1] as? Int, saved[2] as String, saved.getOrNull(3) as? String, saved.getOrNull(4) as? Long)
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
    val mcpEditor: McpEditor? = if (!savedMcpEditorOpen) null else savedMcpServerId?.let { id ->
        val idx = profile.mcpServers.indexOfFirst { it.serverId == id }
        val access = state.mcpAccess.getOrNull(idx)
        profile.mcpServers.getOrNull(idx)?.takeIf { access?.canReadContent == true }?.let { McpEditor(idx, it, access?.canEditContent == true) }
    } ?: McpEditor(null, McpServerConfig(name = "", url = ""), isEditable = true)

    LaunchedEffect(savedSkillEditorOpen, savedSkillEditorResourceId, profile.uploadedSkills, state.isLoadingProfile, state.profileLoadError) {
        if (!savedSkillEditorOpen || skillEditor != null) return@LaunchedEffect
        if (savedSkillEditorIndex == null) {
            val resourceId = savedSkillEditorResourceId ?: UUID.randomUUID().toString().also { savedSkillEditorResourceId = it }
            skillEditor = SkillEditor(null, UploadedContent(name = "", content = newSkillTemplate, kind = "markdown", resourceId = resourceId))
        } else {
            val idx = profile.uploadedSkills.indexOfFirst { it.resourceId == savedSkillEditorResourceId }
            val existing = profile.uploadedSkills.getOrNull(idx); val perm = state.skillAccess.getOrNull(idx)
            if (existing != null && perm?.canReadContent == true) {
                viewModel.openSkill(existing) { loaded, snap ->
                    if (savedSkillEditorOpen && savedSkillEditorResourceId == loaded.resourceId) skillEditor = SkillEditor(idx, loaded, perm.canEditContent, snap)
                }
            } else if (!state.isLoadingProfile && state.profileLoadError == null) {
                savedSkillEditorOpen = false; savedSkillEditorResourceId = null; viewModel.reportStaleEditor()
            }
        }
    }
    var pendingDeletion by remember { mutableStateOf<CapabilityDeletion?>(null) }
    var pendingEntryDeletion by rememberSaveable(stateSaver = intelligenceEditorSaver) { mutableStateOf<IntelligenceEditor?>(null) }
    var activeSection by rememberSaveable(section) { mutableStateOf(section ?: IntelligenceSection.MEMORY) }
    var activeCapabilitySection by rememberSaveable { mutableStateOf(CapabilitySection.SKILLS) }
    val snackbarHostState = remember { SnackbarHostState() }
    val coroutineScope = rememberCoroutineScope()
    LaunchedEffect(savedMcpEditorOpen, savedMcpServerId, mcpEditor, state.isLoadingProfile, state.profileLoadError) {
        if (savedMcpEditorOpen && savedMcpServerId != null && mcpEditor == null && !state.isLoadingProfile && state.profileLoadError == null) {
            savedMcpEditorOpen = false; savedMcpServerId = null; viewModel.reportStaleEditor()
        }
    }
    val savedSnackbarMessage = stringResource(R.string.intelligence_changes_saved)
    var lastShownSaveRevision by remember { mutableStateOf(state.saveRevision) }
    LaunchedEffect(state.saveRevision) {
        if (state.saveRevision > lastShownSaveRevision) { lastShownSaveRevision = state.saveRevision; snackbarHostState.showSnackbar(savedSnackbarMessage) }
    }

    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        LazyColumn(
            modifier = Modifier.widthIn(max = 1_020.dp).fillMaxWidth(),
            contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = if (showHeaderTitle) 20.dp else 8.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (onBack != null) {
                        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.common_back)) }
                        Spacer(Modifier.width(4.dp))
                    }
                    Column(Modifier.weight(1f)) {
                        if (showHeaderTitle) {
                            Text(
                                stringResource(when (section) {
                                    IntelligenceSection.MEMORY -> R.string.intelligence_memories_title
                                    IntelligenceSection.EXTENSIONS -> R.string.settings_capabilities
                                    null -> R.string.intelligence_title
                                }),
                                style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold,
                            )
                        }
                        if (section != IntelligenceSection.EXTENSIONS) {
                            Text(stringResource(R.string.intelligence_subtitle), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    Box(Modifier.size(28.dp), contentAlignment = Alignment.Center) {
                        if (state.isSaving || state.isLoadingProfile) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    }
                }
            }
            if (section == null) item { IntelligenceSectionSwitcher(activeSection) { activeSection = it } }
            if (activeSection == IntelligenceSection.EXTENSIONS) {
                stickyHeader {
                    Box(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.background)) {
                        CapabilityTypeSwitcher(activeCapabilitySection) { activeCapabilitySection = it }
                    }
                }
            }
            val needsProfile = activeSection == IntelligenceSection.MEMORY ||
                activeCapabilitySection == CapabilitySection.SKILLS || activeCapabilitySection == CapabilitySection.MCP
            if (needsProfile && state.profileLoadError != null) {
                item {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(stringResource(R.string.intelligence_profile_load_failed), color = MaterialTheme.colorScheme.error)
                        OutlinedButton(onClick = viewModel::reloadProfile) { Text(stringResource(R.string.common_retry)) }
                    }
                }
                return@LazyColumn
            }
            if (needsProfile && !state.hasLoadedProfile) return@LazyColumn

            if (activeSection == IntelligenceSection.MEMORY) {
                item { IntelligenceHero(profile.userPreferences.size, profile.longTermMemory.size, profile.uploadedDocuments.count { it.enabled }) }
                item { LearningStatusCard() }
                item {
                    MemorySectionCard(
                        stringResource(R.string.intelligence_preferences_title), stringResource(R.string.intelligence_preferences_subtitle),
                        Icons.Filled.Lightbulb, MaterialTheme.colorScheme.tertiary, profile.userPreferences, stringResource(R.string.intelligence_preferences_empty),
                        onAdd = { editor = IntelligenceEditor(IntelligenceEntryKind.Preference, null, "") },
                        onEdit = { i, v -> val r = profile.entryRecord(IntelligenceEntryKind.Preference, i); editor = IntelligenceEditor(IntelligenceEntryKind.Preference, i, v, r?.id, r?.updatedAt) },
                        onDelete = { pendingEntryDeletion = IntelligenceEditor(IntelligenceEntryKind.Preference, it, profile.userPreferences[it]) },
                    )
                }
                item {
                    MemorySectionCard(
                        stringResource(R.string.intelligence_memories_title), stringResource(R.string.intelligence_memories_subtitle),
                        Icons.Filled.Psychology, MaterialTheme.colorScheme.primary, profile.longTermMemory, stringResource(R.string.intelligence_memories_empty),
                        onAdd = { editor = IntelligenceEditor(IntelligenceEntryKind.Memory, null, "") },
                        onEdit = { i, v -> val r = profile.entryRecord(IntelligenceEntryKind.Memory, i); editor = IntelligenceEditor(IntelligenceEntryKind.Memory, i, v, r?.id, r?.updatedAt) },
                        onDelete = { pendingEntryDeletion = IntelligenceEditor(IntelligenceEntryKind.Memory, it, profile.longTermMemory[it]) },
                    )
                }
                item { KnowledgeAssetsCard(profile.uploadedDocuments.count { it.enabled }) }
                item { HowLearningWorksCard() }
            } else when (activeCapabilitySection) {
                CapabilitySection.PLUGINS -> item {
                    if (pluginHost.isBlank()) Text(stringResource(R.string.harness_device_note), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton(
                        enabled = !state.openingPlugins,
                        onClick = { viewModel.openPlugins(pluginHost, { pairingHost = true }, uriHandler::openUri) },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("intelligence.harness.plugins"),
                    ) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(pluginHost.ifBlank { stringResource(R.string.harness_connect) }, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
                            if (state.openingPlugins) CircularProgressIndicator(Modifier.size(20.dp))
                        }
                    }
                }
                CapabilitySection.SKILLS -> item {
                    SkillLibraryCard(
                        skills = profile.uploadedSkills, access = state.skillAccess,
                        onAdd = {
                            val id = UUID.randomUUID().toString()
                            savedSkillEditorOpen = true; savedSkillEditorIndex = null; savedSkillEditorResourceId = id
                            skillEditor = SkillEditor(null, UploadedContent(name = "", content = newSkillTemplate, kind = "markdown", resourceId = id))
                        },
                        onInstallFromGitHub = { showGitHubSkillSheet = true },
                        onEdit = { idx, skill ->
                            val editable = state.skillAccess.getOrNull(idx)?.canEditContent == true
                            viewModel.openSkill(skill) { loaded, snap ->
                                savedSkillEditorOpen = true; savedSkillEditorIndex = idx; savedSkillEditorResourceId = loaded.resourceId
                                skillEditor = SkillEditor(idx, loaded, editable, snap)
                            }
                        },
                        onToggle = viewModel::setSkillEnabled,
                        onDelete = { _, skill -> viewModel.openSkill(skill) { loaded, snap -> pendingDeletion = CapabilityDeletion.Skill(loaded, snap) } },
                    )
                }
                CapabilitySection.TOOLS -> item {
                    CustomToolsAndToolsetsPanel(onShowMessage = { msg -> coroutineScope.launch { snackbarHostState.showSnackbar(msg) } })
                }
                CapabilitySection.MCP -> item {
                    McpLibraryCard(
                        servers = profile.mcpServers, access = state.mcpAccess,
                        onAdd = { savedMcpServerId = null; savedMcpRevision = null; savedMcpEditorOpen = true },
                        onEdit = { _, s -> savedMcpServerId = s.serverId; savedMcpRevision = s.canonicalRevision; savedMcpEditorOpen = true },
                        onToggle = viewModel::setMcpEnabled,
                        onDelete = { idx, s -> pendingDeletion = CapabilityDeletion.Mcp(idx, s.name, s) },
                    )
                }
            }
        }
        SnackbarHost(snackbarHostState, Modifier.align(Alignment.BottomCenter).padding(16.dp))
    }

    pendingEntryDeletion?.let { target ->
        val entries = if (target.kind == IntelligenceEntryKind.Preference) profile.userPreferences else profile.longTermMemory
        val unchanged = target.index != null && entries.getOrNull(target.index) == target.initialValue
        NolaConfirmDialog(
            title = stringResource(R.string.common_delete),
            message = "${target.initialValue}\n${stringResource(if (unchanged) R.string.ui_delete_entry_message else R.string.ui_entry_changed)}",
            confirmLabel = stringResource(R.string.common_delete), enabled = unchanged,
            onDismiss = { pendingEntryDeletion = null },
            onConfirm = { if (target.index != null) viewModel.deleteEntry(target.kind, target.index, target.initialValue); pendingEntryDeletion = null },
        )
    }
    editor?.let { active ->
        IntelligenceEditorDialog(active, state.isSaving, state.errorMessage, onDismiss = { editor = null; viewModel.clearError() }) { value ->
            viewModel.saveEntry(active.kind, active.index, value, active.recordId, active.initialValue, active.updatedAt) { if (editor == active) editor = null }
        }
    }
    skillEditor?.let { active ->
        SkillEditorDialog(
            active, state.isSaving, state.errorMessage,
            onDismiss = { skillEditor = null; savedSkillEditorOpen = false; savedSkillEditorIndex = null; savedSkillEditorResourceId = null; viewModel.clearError() },
            onSave = { name, desc, content ->
                viewModel.saveSkill(active.skill, active.snapshot, name, desc, content) {
                    if (skillEditor == active) { skillEditor = null; savedSkillEditorOpen = false; savedSkillEditorIndex = null; savedSkillEditorResourceId = null }
                }
            },
        )
    }
    mcpEditor?.let { active ->
        McpEditorDialog(
            active,
            revisionChanged = active.index != null && (active.server.canonicalRevision != savedMcpRevision || state.rejectedMcpDraft == (active.server.serverId to savedMcpRevision)),
            isSaving = state.isSaving, errorMessage = state.errorMessage,
            onDismiss = { savedMcpEditorOpen = false; savedMcpServerId = null; viewModel.clearError() },
            onSave = { name, url ->
                viewModel.saveMcpServer(active.server.takeIf { active.index != null }, name, url) {
                    if (savedMcpEditorOpen && savedMcpServerId == active.server.serverId.takeIf { active.index != null }) {
                        savedMcpEditorOpen = false; savedMcpServerId = null
                    }
                }
            },
        )
    }
    pendingDeletion?.let { target ->
        NolaConfirmDialog(
            title = stringResource(R.string.common_delete),
            message = when (target) { is CapabilityDeletion.Skill -> target.skill.name; is CapabilityDeletion.Mcp -> target.name },
            confirmLabel = stringResource(R.string.common_delete),
            onDismiss = { pendingDeletion = null },
            onConfirm = {
                when (target) {
                    is CapabilityDeletion.Skill -> viewModel.deleteSkill(target.skill, target.snapshot)
                    is CapabilityDeletion.Mcp -> viewModel.deleteMcpServer(target.server)
                }
                pendingDeletion = null
            },
        )
    }
    if (showGitHubSkillSheet) {
        GitHubSkillInstallSheet(
            state.gitHubSkillState,
            onDismiss = { showGitHubSkillSheet = false; viewModel.clearGitHubSkillState() },
            onSearch = viewModel::searchGitHubSkills,
            onInstall = viewModel::installGitHubSkill,
        )
    }
    state.errorMessage?.takeIf { editor == null && skillEditor == null && mcpEditor == null }?.let { message ->
        NolaAlertDialog(
            onDismissRequest = viewModel::clearError, title = { Text(stringResource(R.string.intelligence_save_error_title)) },
            text = { Text(message) }, confirmButton = { TextButton(viewModel::clearError) { Text(stringResource(R.string.common_ok)) } },
        )
    }
}

@Composable
private fun CapabilityTypeSwitcher(selected: CapabilitySection, onSelect: (CapabilitySection) -> Unit) {
    NolaListTabs {
        CapabilitySection.entries.forEach { section ->
            val label = when (section) {
                CapabilitySection.SKILLS -> stringResource(R.string.chat_control_skills)
                CapabilitySection.TOOLS -> stringResource(R.string.custom_tools_tab_title)
                CapabilitySection.MCP -> "MCP"
                CapabilitySection.PLUGINS -> stringResource(R.string.harness_plugins)
            }
            val tag = when (section) {
                CapabilitySection.SKILLS -> INTELLIGENCE_CAPABILITY_SKILLS_TAB_TAG
                CapabilitySection.TOOLS -> INTELLIGENCE_CAPABILITY_TOOLS_TAB_TAG
                CapabilitySection.MCP -> INTELLIGENCE_CAPABILITY_MCP_TAB_TAG
                CapabilitySection.PLUGINS -> "intelligence.capabilities.plugins"
            }
            NolaListTab(label, section == selected, { onSelect(section) }, modifier = Modifier.testTag(tag))
        }
    }
}

@Composable
private fun IntelligenceSectionSwitcher(selected: IntelligenceSection, onSelected: (IntelligenceSection) -> Unit) {
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(999.dp), color = NolaColors.segmentTrack, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Row(Modifier.fillMaxWidth().padding(3.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            IntelligenceSectionChoice(stringResource(R.string.intelligence_memories_title), Icons.Filled.Psychology, selected == IntelligenceSection.MEMORY, Modifier.weight(1f)) { onSelected(IntelligenceSection.MEMORY) }
            IntelligenceSectionChoice(stringResource(R.string.chat_skills_extended_context), Icons.Filled.Extension, selected == IntelligenceSection.EXTENSIONS, Modifier.weight(1f)) { onSelected(IntelligenceSection.EXTENSIONS) }
        }
    }
}

@Composable
private fun IntelligenceSectionChoice(title: String, icon: ImageVector, selected: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val bg by animateColorAsState(if (selected) MaterialTheme.colorScheme.primaryContainer else Color.Transparent, nolaTween(NolaMotion.fast), label = "intelligence-selection-background")
    val fg = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant
    Surface(onClick = onClick, modifier = modifier.heightIn(min = 44.dp), shape = RoundedCornerShape(999.dp), color = bg, tonalElevation = 0.dp) {
        Row(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, Modifier.size(17.dp), tint = fg); Spacer(Modifier.width(7.dp))
            Text(title, style = MaterialTheme.typography.labelLarge, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, color = fg, softWrap = true)
        }
    }
}

@Composable
private fun IntelligenceHero(preferences: Int, memories: Int, documents: Int) {
    Surface(shape = RoundedCornerShape(18.dp), color = MaterialTheme.colorScheme.surface) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(shape = RoundedCornerShape(15.dp), color = MaterialTheme.colorScheme.primary.copy(alpha = 0.11f)) {
                    Icon(Icons.Filled.Psychology, null, Modifier.padding(12.dp), tint = MaterialTheme.colorScheme.primary)
                }
                Column {
                    Text(stringResource(R.string.intelligence_hero_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                    Text(stringResource(R.string.intelligence_hero_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                IntelligenceMetric(stringResource(R.string.intelligence_metric_preferences), preferences, Modifier.weight(1f))
                IntelligenceMetric(stringResource(R.string.intelligence_metric_memories), memories, Modifier.weight(1f))
                IntelligenceMetric(stringResource(R.string.intelligence_documents_title), documents, Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun IntelligenceMetric(label: String, value: Int, modifier: Modifier = Modifier) {
    Column(modifier.padding(horizontal = 4.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(value.toString(), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun LearningStatusCard() {
    Surface(shape = RoundedCornerShape(12.dp), color = Color.Transparent) {
        Row(Modifier.padding(16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
            Icon(Icons.Filled.AutoAwesome, null, tint = MaterialTheme.colorScheme.primary)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.intelligence_learning_active), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold)
                Text(stringResource(R.string.intelligence_learning_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun MemorySectionCard(
    title: String, subtitle: String, icon: ImageVector, tint: Color, entries: List<String>, emptyText: String,
    onAdd: () -> Unit, onEdit: (Int, String) -> Unit, onDelete: (Int) -> Unit,
) {
    Surface(shape = RoundedCornerShape(18.dp), color = MaterialTheme.colorScheme.surface, modifier = Modifier.animateContentSize(nolaTween(NolaMotion.base))) {
        Column(Modifier.padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
                Surface(shape = RoundedCornerShape(12.dp), color = tint.copy(alpha = 0.10f)) { Icon(icon, null, Modifier.padding(9.dp), tint = tint) }
                Column(Modifier.weight(1f)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                    Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                IconButton(onClick = onAdd) { Icon(Icons.Filled.Add, stringResource(R.string.intelligence_add)) }
            }
            if (entries.isEmpty()) {
                NolaCompactEmptyState(icon, stringResource(R.string.intelligence_empty_title), emptyText, Modifier.padding(top = 4.dp))
            } else {
                Column(Modifier.padding(top = 8.dp)) {
                    entries.forEachIndexed { index, value ->
                        if (index > 0) HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
                        IntelligenceEntryRow(value, onEdit = { onEdit(index, value) }, onDelete = { onDelete(index) })
                    }
                }
            }
        }
    }
}

@Composable
private fun IntelligenceEntryRow(text: String, onEdit: () -> Unit, onDelete: () -> Unit) {
    var menuExpanded by remember { mutableStateOf(false) }
    Row(Modifier.padding(vertical = 10.dp), verticalAlignment = Alignment.Top) {
        Box(Modifier.padding(top = 7.dp).size(5.dp).background(MaterialTheme.colorScheme.primary, RoundedCornerShape(50)))
        Spacer(Modifier.width(10.dp))
        Text(text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        Box {
            IconButton({ menuExpanded = true }, Modifier.size(48.dp)) { Icon(Icons.Filled.MoreVert, stringResource(R.string.intelligence_more)) }
            DropdownMenu(menuExpanded, { menuExpanded = false }) {
                DropdownMenuItem({ Text(stringResource(R.string.intelligence_edit)) }, { menuExpanded = false; onEdit() }, leadingIcon = { Icon(Icons.Filled.Edit, null) })
                DropdownMenuItem({ Text(stringResource(R.string.intelligence_delete), color = MaterialTheme.colorScheme.error) }, { menuExpanded = false; onDelete() },
                    leadingIcon = { Icon(Icons.Filled.Delete, null, tint = MaterialTheme.colorScheme.error) })
            }
        }
    }
}

@Composable
private fun KnowledgeAssetsCard(documentCount: Int) {
    Surface(shape = RoundedCornerShape(18.dp), color = MaterialTheme.colorScheme.surface) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(13.dp)) {
            Text(stringResource(R.string.intelligence_knowledge_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
                Icon(Icons.Filled.Description, null, tint = MaterialTheme.colorScheme.primary)
                Column {
                    Text(stringResource(R.string.intelligence_documents_title), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                    Text(stringResource(R.string.intelligence_documents_count, documentCount), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}

@Composable
private fun SkillLibraryCard(
    skills: List<UploadedContent>, access: List<AndroidManagedResourceAccessProjection>,
    onAdd: () -> Unit, onInstallFromGitHub: () -> Unit, onEdit: (Int, UploadedContent) -> Unit,
    onToggle: (UploadedContent, Boolean) -> Unit, onDelete: (Int, UploadedContent) -> Unit,
) {
    ManagedCapabilityLibrary(
        title = stringResource(R.string.chat_skill_library), detail = stringResource(R.string.chat_skill_library_desc),
        addLabel = stringResource(R.string.chat_create_template_skill), emptyText = stringResource(R.string.chat_no_skill_help),
        items = skills, access = access, icon = R.drawable.nola_file,
        itemTitle = { it.name.ifBlank { stringResource(R.string.chat_untitled_skill) } },
        itemDetail = { skillGalleryPreview(it.content) }, itemEnabled = { it.enabled },
        onAdd = onAdd, onEdit = onEdit, onToggle = onToggle, onDelete = onDelete,
        secondaryAction = {
            OutlinedButton(onInstallFromGitHub, shape = CircleShape, modifier = Modifier.heightIn(min = 44.dp).testTag("intelligence.skills.github.open")) {
                Text(stringResource(R.string.skill_github_install_button))
            }
        },
    )
}

@Composable
private fun McpLibraryCard(
    servers: List<McpServerConfig>, access: List<AndroidManagedResourceAccessProjection>,
    onAdd: () -> Unit, onEdit: (Int, McpServerConfig) -> Unit,
    onToggle: (McpServerConfig, Boolean) -> Unit, onDelete: (Int, McpServerConfig) -> Unit,
) {
    ManagedCapabilityLibrary(
        title = stringResource(R.string.chat_mcp_endpoints), detail = stringResource(R.string.mcp_mobile_http_execution),
        addLabel = stringResource(R.string.chat_add_mcp_endpoint), emptyText = stringResource(R.string.chat_no_mcp_endpoints),
        items = servers, access = access, icon = R.drawable.nola_link,
        itemTitle = { it.name.ifBlank { stringResource(R.string.chat_new_mcp_server) } },
        itemDetail = { it.url.ifBlank { stringResource(R.string.chat_mcp_endpoint_placeholder) } }, itemEnabled = { it.enabled },
        onAdd = onAdd, onEdit = onEdit, onToggle = onToggle, onDelete = onDelete,
    )
}

@Composable
private fun <T> ManagedCapabilityLibrary(
    title: String, detail: String, addLabel: String, emptyText: String,
    items: List<T>, access: List<AndroidManagedResourceAccessProjection>, icon: Int,
    itemTitle: @Composable (T) -> String, itemDetail: @Composable (T) -> String, itemEnabled: (T) -> Boolean,
    onAdd: () -> Unit, onEdit: (Int, T) -> Unit, onToggle: (T, Boolean) -> Unit, onDelete: (Int, T) -> Unit,
    secondaryAction: (@Composable () -> Unit)? = null,
) {
    val visible = items.withIndex().filter { access.getOrNull(it.index)?.canReadMetadata == true }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Column {
            Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (visible.isEmpty()) {
            NolaEmptyState(Icons.Filled.Extension, stringResource(R.string.intelligence_capability_empty_title), emptyText) {
                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Button(onAdd, shape = CircleShape, colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(),
                        elevation = nolaFlatButtonElevation(), contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp), modifier = Modifier.heightIn(min = 48.dp)) { Text(addLabel) }
                    secondaryAction?.invoke()
                }
            }
        } else {
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val cols = when { maxWidth >= 760.dp -> 3; maxWidth >= 460.dp -> 2; else -> 1 }
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    visible.chunked(cols).forEach { rowItems ->
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.Top) {
                            rowItems.forEach { (index, item) ->
                                val perm = access.getOrNull(index)
                                CapabilityTile(
                                    title = itemTitle(item),
                                    detail = if (perm?.canReadContent == true) itemDetail(item) else stringResource(R.string.intelligence_resource_content_locked),
                                    icon = icon, enabled = itemEnabled(item),
                                    canReadContent = perm?.canReadContent == true, canEdit = perm?.canEditContent == true, canDelete = perm?.canDelete == true,
                                    modifier = Modifier.weight(1f),
                                    onToggle = { onToggle(item, it) }, onEdit = { onEdit(index, item) }, onDelete = { onDelete(index, item) },
                                )
                            }
                            repeat(cols - rowItems.size) { Spacer(Modifier.weight(1f)) }
                        }
                    }
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = onAdd) { Text(addLabel) }
                secondaryAction?.invoke()
            }
        }
    }
}

@Composable
private fun CapabilityTile(
    title: String, detail: String, icon: Int, enabled: Boolean,
    canReadContent: Boolean, canEdit: Boolean, canDelete: Boolean,
    modifier: Modifier = Modifier, onToggle: (Boolean) -> Unit, onEdit: () -> Unit, onDelete: () -> Unit,
) {
    var menuExpanded by remember { mutableStateOf(false) }
    Surface(onClick = { if (canReadContent) onEdit() }, enabled = canReadContent, modifier = modifier, color = Color.Transparent) {
        Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(painterResource(icon), null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                NolaSwitch(enabled, onToggle, Modifier.semantics { contentDescription = title }, enabled = canEdit)
            }
            if (detail.isNotBlank()) {
                Text(detail.replace("\n", " ").trim(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    stringResource(when { !canReadContent -> R.string.intelligence_locked; canEdit -> R.string.intelligence_edit; else -> R.string.intelligence_view }),
                    Modifier.weight(1f), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary,
                )
                if (canDelete) Box {
                    NolaIconButton(stringResource(R.string.intelligence_more), { menuExpanded = true }, Modifier.size(48.dp)) {
                        Icon(painterResource(R.drawable.nola_more), stringResource(R.string.intelligence_more))
                    }
                    DropdownMenu(menuExpanded, { menuExpanded = false }) {
                        DropdownMenuItem({ Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) }, { menuExpanded = false; onDelete() },
                            leadingIcon = { Icon(Icons.Filled.Delete, null, tint = MaterialTheme.colorScheme.error) })
                    }
                }
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
        }
    }
}

private fun skillGalleryPreview(content: String): String = content.lineSequence().map(String::trim)
    .filter { it.isNotBlank() && it != "---" && !it.startsWith("#") && !it.startsWith("name:", true) && !it.startsWith("description:", true) }
    .take(3).joinToString(" ").replace(Regex("\\s+"), " ").trim()

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GuardedLibraryEditorSheet(
    editorKey: String, title: String, isEditable: Boolean, isSaving: Boolean, dirty: Boolean,
    canSave: Boolean, fullHeight: Boolean, onDismiss: () -> Unit, onSave: () -> Unit,
    fields: @Composable ColumnScope.() -> Unit,
) {
    var discard by rememberSaveable(editorKey) { mutableStateOf(false) }
    val requestDismiss = { if (!isSaving) { if (dirty) discard = true else onDismiss() } }
    if (discard) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { discard = false })
    val sheetState = rememberGuardedEditorSheetState(isSaving, dirty) { discard = true }
    NolaModalBottomSheet(onDismissRequest = requestDismiss, sheetState = sheetState) {
        val actions: @Composable () -> Unit = {
            Row(Modifier.fillMaxWidth().padding(vertical = if (fullHeight) 12.dp else 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                TextButton(requestDismiss, enabled = !isSaving) { Text(stringResource(if (isEditable) R.string.common_cancel else R.string.common_ok)) }
                if (isEditable) NolaActionButton(onSave, Modifier.heightIn(min = 44.dp), enabled = !isSaving && canSave) { Text(stringResource(R.string.common_save)) }
            }
        }
        if (fullHeight) {
            Column(Modifier.fillMaxWidth().fillMaxHeight(0.9f).imePadding().navigationBarsPadding().padding(horizontal = 20.dp)) {
                Text(title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.padding(bottom = 12.dp))
                Column(Modifier.weight(1f).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp), content = fields)
                HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                actions()
            }
        } else {
            Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(title, style = MaterialTheme.typography.titleLarge); fields(); actions()
            }
        }
    }
}

@Composable
internal fun SkillEditorDialog(editor: SkillEditor, isSaving: Boolean, errorMessage: String?, onDismiss: () -> Unit, onSave: (String, String, String) -> Unit) {
    val editorKey = editor.skill.resourceId ?: editor.index?.toString() ?: editor.skill.name
    var name by rememberSaveable(editorKey) { mutableStateOf(editor.skill.name) }
    var description by rememberSaveable(editorKey) { mutableStateOf(editor.skill.description) }
    var content by rememberSaveable(editorKey) { mutableStateOf(editor.skill.content) }
    GuardedLibraryEditorSheet(
        editorKey, stringResource(when { !editor.isEditable -> R.string.intelligence_view; editor.index == null -> R.string.chat_new_skill; else -> R.string.intelligence_edit }),
        editor.isEditable, isSaving, editor.isEditable && (name != editor.skill.name || description != editor.skill.description || content != editor.skill.content),
        name.isNotBlank() && content.isNotBlank(), fullHeight = true, onDismiss = onDismiss, onSave = { onSave(name, description, content) },
    ) {
        if (isSaving) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (errorMessage != null) Text(errorMessage.ifBlank { stringResource(R.string.intelligence_editor_save_failed) }, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        GithubSkillSourceLink(editor.skill)
        OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth().testTag("skill.editor.name"), label = { Text(stringResource(R.string.chat_skill_name)) }, singleLine = true, enabled = editor.isEditable && !isSaving)
        OutlinedTextField(description, { description = it }, Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.chat_skill_description)) }, maxLines = 3, enabled = editor.isEditable && !isSaving)
        OutlinedTextField(content, { content = it }, Modifier.fillMaxWidth().testTag("skill.editor.content"), label = { Text(stringResource(R.string.chat_skill_content)) },
            supportingText = { Text(stringResource(R.string.intelligence_skill_characters, content.length)) }, minLines = 6, maxLines = 14, enabled = editor.isEditable && !isSaving)
    }
}

@Composable
internal fun McpEditorDialog(
    editor: McpEditor, revisionChanged: Boolean, isSaving: Boolean, errorMessage: String?, onDismiss: () -> Unit, onSave: (String, String) -> Unit,
) {
    val editorKey = editor.server.resourceId ?: editor.index?.toString() ?: editor.server.serverId
    var name by rememberSaveable(editorKey) { mutableStateOf(editor.server.name) }
    var url by rememberSaveable(editorKey) { mutableStateOf(editor.server.url) }
    val normalizedUrl = url.trim()
    val isValidUrl = remember(normalizedUrl) {
        runCatching { URI(normalizedUrl) }.getOrNull()?.let { it.scheme?.lowercase() in setOf("http", "https") && !it.host.isNullOrBlank() } == true
    }
    GuardedLibraryEditorSheet(
        editorKey, stringResource(when { !editor.isEditable -> R.string.intelligence_view; editor.index == null -> R.string.chat_new_mcp_server; else -> R.string.intelligence_edit }),
        editor.isEditable, isSaving, editor.isEditable && (name != editor.server.name || url != editor.server.url),
        !revisionChanged && name.isNotBlank() && isValidUrl, fullHeight = false, onDismiss = onDismiss, onSave = { onSave(name, normalizedUrl) },
    ) {
        OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth().testTag("mcp.editor.name"), label = { Text(stringResource(R.string.scheduled_name)) }, singleLine = true, enabled = editor.isEditable && !isSaving)
        OutlinedTextField(url, { url = it }, Modifier.fillMaxWidth().testTag("mcp.editor.endpoint"), label = { Text(stringResource(R.string.chat_endpoint_url)) },
            placeholder = { Text(stringResource(R.string.chat_mcp_endpoint_placeholder)) },
            supportingText = { if (url.isNotBlank() && !isValidUrl) Text(stringResource(R.string.chat_mcp_endpoint_invalid)) },
            isError = url.isNotBlank() && !isValidUrl, singleLine = true, enabled = editor.isEditable && !isSaving)
        if (isSaving) LinearProgressIndicator(Modifier.fillMaxWidth())
        (if (revisionChanged) stringResource(R.string.ui_edit_review_version) else errorMessage)?.let {
            Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        }
    }
}

@Composable
private fun HowLearningWorksCard() {
    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Filled.Check, null, Modifier.size(17.dp), tint = MaterialTheme.colorScheme.primary)
                Text(stringResource(R.string.intelligence_how_title), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
            }
            Text(stringResource(R.string.intelligence_how_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun IntelligenceEditorDialog(editor: IntelligenceEditor, isSaving: Boolean, errorMessage: String?, onDismiss: () -> Unit, onSave: (String) -> Unit) {
    var value by rememberSaveable(editor.kind, editor.index) { mutableStateOf(editor.initialValue) }
    var discard by rememberSaveable(editor.kind, editor.index) { mutableStateOf(false) }
    val requestDismiss = { if (!isSaving) { if (value != editor.initialValue) discard = true else onDismiss() } }
    if (discard) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { discard = false })
    val titleRes = when (editor.kind) {
        IntelligenceEntryKind.Preference -> if (editor.index == null) R.string.intelligence_add_preference else R.string.intelligence_edit_preference
        IntelligenceEntryKind.Memory -> if (editor.index == null) R.string.intelligence_add_memory else R.string.intelligence_edit_memory
    }
    NolaAlertDialog(
        modifier = Modifier.dismissImeOnBlankTap().imePadding(), onDismissRequest = requestDismiss, title = { Text(stringResource(titleRes)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (isSaving) LinearProgressIndicator(Modifier.fillMaxWidth())
                errorMessage?.let { Text(it.ifBlank { stringResource(R.string.intelligence_editor_save_failed) }, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                TextField(value, { value = it }, Modifier.fillMaxWidth(), placeholder = { Text(stringResource(R.string.intelligence_editor_placeholder)) }, minLines = 2, maxLines = 5, enabled = !isSaving)
            }
        },
        dismissButton = { TextButton(requestDismiss, enabled = !isSaving) { Text(stringResource(R.string.common_cancel)) } },
        confirmButton = { NolaActionButton({ onSave(value) }, Modifier.heightIn(min = 44.dp), enabled = !isSaving && value.isNotBlank()) { Text(stringResource(R.string.intelligence_save)) } },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun GitHubSkillInstallSheet(
    state: GitHubSkillSheetState, onDismiss: () -> Unit, onSearch: (String) -> Unit, onInstall: (source: String, skillPath: String?) -> Unit,
) {
    var searchQuery by rememberSaveable { mutableStateOf("") }
    var directSource by rememberSaveable { mutableStateOf("") }
    var directSkillPath by rememberSaveable { mutableStateOf("") }
    val busy = state.isSearching || state.isInstalling

    NolaModalBottomSheet(onDismissRequest = { if (!state.isInstalling) onDismiss() }) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(0.9f).imePadding().navigationBarsPadding().padding(horizontal = 20.dp)) {
            Text(stringResource(R.string.skill_github_sheet_title), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
            Text(stringResource(R.string.skill_github_sheet_subtitle), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp, bottom = 12.dp))
            Column(Modifier.weight(1f).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                @Composable
                fun statusBanner(msg: String, container: Color, border: Color, contentColor: Color, tag: String) {
                    Surface(shape = RoundedCornerShape(20.dp), color = container, border = BorderStroke(1.dp, border), modifier = Modifier.fillMaxWidth().testTag(tag)) {
                        Text(msg, color = contentColor, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(14.dp))
                    }
                }
                state.errorMessage?.takeIf { it.isNotBlank() }?.let {
                    statusBanner(it, MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.6f), MaterialTheme.colorScheme.error.copy(alpha = 0.28f), MaterialTheme.colorScheme.onErrorContainer, "skill.github.error")
                }
                state.installedMessage?.takeIf { it.isNotBlank() }?.let {
                    statusBanner(it, MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.65f), NolaColors.glassBorder, MaterialTheme.colorScheme.onPrimaryContainer, "skill.github.success")
                }
                Text(stringResource(R.string.skill_github_search_section), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    OutlinedTextField(
                        searchQuery, { searchQuery = it }, Modifier.weight(1f).testTag("skill.github.search.input"), shape = RoundedCornerShape(999.dp),
                        placeholder = { Text(stringResource(R.string.skill_github_search_placeholder)) }, leadingIcon = { Icon(Icons.Filled.Search, null) },
                        singleLine = true, enabled = !state.isSearching, keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        keyboardActions = KeyboardActions(onSearch = { if (searchQuery.isNotBlank() && !state.isSearching) onSearch(searchQuery) }),
                    )
                    NolaActionButton({ onSearch(searchQuery) }, Modifier.heightIn(min = 48.dp).testTag("skill.github.search.submit"), enabled = !state.isSearching && searchQuery.isNotBlank()) {
                        Text(stringResource(R.string.skill_github_search_action))
                    }
                }
                if (state.isSearching) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (state.results.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        state.results.forEach { item ->
                            val installing = state.isInstalling && state.installingSource == item.repo
                            Surface(shape = RoundedCornerShape(18.dp), color = MaterialTheme.colorScheme.surface, modifier = Modifier.fillMaxWidth()) {
                                Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                            Text(item.repo, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, false))
                                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                                                Icon(Icons.Filled.Star, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
                                                Text(item.stars.toString(), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                            }
                                        }
                                        item.description?.takeIf { it.isNotBlank() }?.let {
                                            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                        }
                                    }
                                    OutlinedButton({ onInstall(item.repo, null) }, enabled = !state.isInstalling, shape = CircleShape, modifier = Modifier.heightIn(min = 40.dp)) {
                                        if (installing) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp) else Text(stringResource(R.string.skill_github_install_action))
                                    }
                                }
                            }
                        }
                    }
                } else if (state.hasSearched && !state.isSearching) {
                    Text(stringResource(R.string.skill_github_search_empty), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant, modifier = Modifier.padding(vertical = 4.dp))
                Text(stringResource(R.string.skill_github_direct_title), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                OutlinedTextField(directSource, { directSource = it }, Modifier.fillMaxWidth().testTag("skill.github.direct.source"),
                    label = { Text(stringResource(R.string.skill_github_source_label)) }, placeholder = { Text(stringResource(R.string.skill_github_source_placeholder)) }, singleLine = true, enabled = !state.isInstalling)
                OutlinedTextField(directSkillPath, { directSkillPath = it }, Modifier.fillMaxWidth().testTag("skill.github.direct.path"),
                    label = { Text(stringResource(R.string.skill_github_path_label)) }, placeholder = { Text(stringResource(R.string.skill_github_path_placeholder)) }, singleLine = true, enabled = !state.isInstalling)
                NolaActionButton(
                    { onInstall(directSource, directSkillPath.takeIf { it.isNotBlank() }) },
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("skill.github.direct.install"),
                    enabled = !state.isInstalling && directSource.isNotBlank(),
                ) {
                    if (state.isInstalling && state.installingSource == directSource.trim()) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    else Text(stringResource(R.string.skill_github_install_action))
                }
                Spacer(Modifier.size(8.dp))
            }
            HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            Row(Modifier.fillMaxWidth().padding(vertical = 12.dp), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                TextButton(onDismiss, enabled = !busy) { Text(stringResource(R.string.common_close)) }
            }
        }
    }
}
