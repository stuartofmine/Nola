package com.nola.ui.screen.intelligence

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalFocusManager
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
    // An existing server may still be loading, be deleted, or lose access.
    // Only an explicit Add action is allowed to create a blank editor.
    val mcpEditor = when {
        !savedMcpEditorOpen -> null
        savedMcpServerId == null -> McpEditor(null, McpServerConfig(name = "", url = ""))
        else -> {
            val idx = profile.mcpServers.indexOfFirst { it.serverId == savedMcpServerId }
            val access = state.mcpAccess.getOrNull(idx)
            if (idx >= 0 && access?.canReadContent == true) McpEditor(idx, profile.mcpServers[idx], access.canEditContent)
            else null
        }
    }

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
    fun beginEntryDeletion(kind: IntelligenceEntryKind, index: Int, value: String) {
        val record = profile.entryRecord(kind, index)
        pendingEntryDeletion = IntelligenceEditor(kind, index, value, record?.id, record?.updatedAt)
    }
    var activeSection by rememberSaveable(section) { mutableStateOf(section ?: IntelligenceSection.MEMORY) }
    var activeCapabilitySection by rememberSaveable { mutableStateOf(CapabilitySection.SKILLS) }
    var skillQuery by rememberSaveable { mutableStateOf("") }
    var mcpQuery by rememberSaveable { mutableStateOf("") }
    val listState = rememberLazyListState()
    val focus = LocalFocusManager.current
    val snackbarHostState = remember { SnackbarHostState() }
    val coroutineScope = rememberCoroutineScope()
    LaunchedEffect(savedMcpEditorOpen, savedMcpServerId, mcpEditor, state.isLoadingProfile, state.profileLoadError) {
        if (savedMcpEditorOpen && savedMcpServerId != null && mcpEditor == null && !state.isLoadingProfile && state.profileLoadError == null) {
            savedMcpEditorOpen = false; savedMcpServerId = null; viewModel.reportStaleEditor()
        }
    }
    val savedSnackbarMessage = stringResource(R.string.intelligence_changes_saved)
    var lastShownSaveRevision by remember { mutableStateOf(state.saveRevision) }
    LaunchedEffect(state.saveRevision, activeSection, activeCapabilitySection) {
        if (state.saveRevision > lastShownSaveRevision) { lastShownSaveRevision = state.saveRevision; snackbarHostState.showSnackbar(savedSnackbarMessage) }
    }

    BoxWithConstraints(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        val columns = when {
            maxWidth >= 880.dp -> 3
            maxWidth >= 600.dp -> 2
            else -> 1
        }
        LazyColumn(
            modifier = Modifier.widthIn(max = 1_020.dp).fillMaxWidth(),
            state = listState,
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
                        CapabilityTypeSwitcher(activeCapabilitySection) {
                            if (activeCapabilitySection != it) {
                                focus.clearFocus()
                                activeCapabilitySection = it
                                listState.requestScrollToItem(0)
                            }
                        }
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
                        onDelete = { beginEntryDeletion(IntelligenceEntryKind.Preference, it, profile.userPreferences[it]) },
                    )
                }
                item {
                    MemorySectionCard(
                        stringResource(R.string.intelligence_memories_title), stringResource(R.string.intelligence_memories_subtitle),
                        Icons.Filled.Psychology, MaterialTheme.colorScheme.primary, profile.longTermMemory, stringResource(R.string.intelligence_memories_empty),
                        onAdd = { editor = IntelligenceEditor(IntelligenceEntryKind.Memory, null, "") },
                        onEdit = { i, v -> val r = profile.entryRecord(IntelligenceEntryKind.Memory, i); editor = IntelligenceEditor(IntelligenceEntryKind.Memory, i, v, r?.id, r?.updatedAt) },
                        onDelete = { beginEntryDeletion(IntelligenceEntryKind.Memory, it, profile.longTermMemory[it]) },
                    )
                }
                item { KnowledgeAssetsCard(profile.uploadedDocuments.count { it.enabled }) }
                item { HowLearningWorksCard() }
            } else when (activeCapabilitySection) {
                CapabilitySection.PLUGINS -> item(key = "plugins") {
                    val connected = pluginHost.isNotBlank()
                    NolaEmptyState(
                        Icons.Filled.Extension, stringResource(R.string.intelligence_plugins_title),
                        if (connected) runCatching { URI(pluginHost).host }.getOrNull() else stringResource(R.string.harness_device_note),
                    ) {
                        NolaEmptyAction(
                            stringResource(if (connected) R.string.intelligence_plugins_manage else R.string.harness_connect),
                            painterResource(if (connected) R.drawable.nola_link else R.drawable.nola_host),
                            { viewModel.openPlugins(pluginHost, { pairingHost = true }, uriHandler::openUri) },
                            Modifier.testTag("intelligence.harness.plugins"), enabled = !state.openingPlugins,
                        )
                        if (state.openingPlugins) CircularProgressIndicator(Modifier.padding(top = 12.dp).size(20.dp))
                    }
                }
                CapabilitySection.SKILLS -> {
                    managedCapabilityLibrary(
                        kind = CapabilitySection.SKILLS, columns = columns, entries = profile.uploadedSkills, access = state.skillAccess,
                        query = skillQuery, onQuery = { skillQuery = it }, busy = state.isSaving,
                        identity = { it.resourceId },
                        name = { it.name }, enabled = { it.enabled },
                        detail = { it.description.ifBlank { skillGalleryPreview(it.content) } },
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
                CapabilitySection.TOOLS -> item(key = "toolsets") {
                    CustomToolsAndToolsetsPanel(onShowMessage = { msg -> coroutineScope.launch { snackbarHostState.showSnackbar(msg) } })
                }
                CapabilitySection.MCP -> {
                    managedCapabilityLibrary(
                        kind = CapabilitySection.MCP, columns = columns, entries = profile.mcpServers, access = state.mcpAccess,
                        query = mcpQuery, onQuery = { mcpQuery = it }, busy = state.isSaving,
                        identity = { it.serverId }, name = { it.name }, enabled = { it.enabled }, detail = { it.url },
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

    pendingEntryDeletion?.takeIf { !state.isLoadingProfile }?.let { target ->
        val unchanged = target.index != null && state.profileLoadError == null &&
            profile.matchesEntry(target.kind, target.index, target.recordId, target.initialValue, target.updatedAt)
        NolaConfirmDialog(
            title = stringResource(R.string.common_delete),
            message = "${target.initialValue}\n${stringResource(if (unchanged) R.string.ui_delete_entry_message else R.string.ui_entry_changed)}",
            confirmLabel = stringResource(R.string.common_delete), enabled = unchanged,
            onDismiss = { pendingEntryDeletion = null },
            onConfirm = {
                if (unchanged) {
                    viewModel.deleteEntry(target.kind, target.index, target.recordId, target.initialValue, target.updatedAt)
                }
                pendingEntryDeletion = null
            },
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
    NolaSlidingTabs(
        items = CapabilitySection.entries,
        selected = selected,
        title = { section ->
            when (section) {
                CapabilitySection.SKILLS -> stringResource(R.string.chat_control_skills)
                CapabilitySection.TOOLS -> stringResource(R.string.custom_tools_tab_title)
                CapabilitySection.MCP -> "MCP"
                CapabilitySection.PLUGINS -> stringResource(R.string.harness_plugins)
            }
        },
        tag = { section ->
            when (section) {
                CapabilitySection.SKILLS -> INTELLIGENCE_CAPABILITY_SKILLS_TAB_TAG
                CapabilitySection.TOOLS -> INTELLIGENCE_CAPABILITY_TOOLS_TAB_TAG
                CapabilitySection.MCP -> INTELLIGENCE_CAPABILITY_MCP_TAB_TAG
                CapabilitySection.PLUGINS -> "intelligence.capabilities.plugins"
            }
        },
        modifier = Modifier.padding(top = 6.dp),
        onSelect = onSelect,
    )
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

private data class CapabilityEntry<T>(
    val key: String,
    val index: Int,
    val item: T,
    val access: AndroidManagedResourceAccessProjection,
)

private fun <T> LazyListScope.managedCapabilityLibrary(
    kind: CapabilitySection,
    columns: Int,
    entries: List<T>,
    access: List<AndroidManagedResourceAccessProjection>,
    query: String,
    onQuery: (String) -> Unit,
    busy: Boolean,
    identity: (T) -> String?,
    name: (T) -> String,
    enabled: (T) -> Boolean,
    detail: (T) -> String,
    onAdd: () -> Unit,
    onInstallFromGitHub: (() -> Unit)? = null,
    onEdit: (Int, T) -> Unit,
    onToggle: (T, Boolean) -> Unit,
    onDelete: (Int, T) -> Unit,
) {
    val skills = kind == CapabilitySection.SKILLS
    val addLabel = if (skills) R.string.chat_new_skill else R.string.chat_add_mcp_endpoint
    val visible = entries.mapIndexedNotNull { index, item ->
        val permission = access.getOrNull(index)?.takeIf { it.canReadMetadata } ?: return@mapIndexedNotNull null
        val id = identity(item) ?: return@mapIndexedNotNull null
        CapabilityEntry("$kind.$id", index, item, permission)
    }
    if (visible.isEmpty()) {
        item(key = "$kind.empty") {
            NolaEmptyState(
                if (skills) Icons.Filled.Extension else Icons.Filled.Storage,
                stringResource(if (skills) R.string.intelligence_capability_empty_title else R.string.chat_no_mcp_endpoints),
                stringResource(if (skills) R.string.intelligence_skills_help else R.string.mcp_mobile_http_execution),
            ) {
                NolaEmptyAction(
                    stringResource(addLabel), painterResource(R.drawable.nola_plus), onAdd,
                    Modifier.testTag("intelligence.capabilities.add"), enabled = !busy,
                )
                if (onInstallFromGitHub != null) {
                    TextButton(
                        onInstallFromGitHub, enabled = !busy,
                        modifier = Modifier.heightIn(min = 48.dp).testTag("intelligence.skills.github.open"),
                    ) { Text(stringResource(R.string.skill_github_install_button)) }
                }
            }
        }
        return
    }
    item(key = "$kind.actions") {
        val focus = LocalFocusManager.current
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            NolaListSearch(
                query, stringResource(R.string.intelligence_capability_search), onQuery,
                onSearch = { focus.clearFocus() }, onClear = { onQuery("") },
                modifier = Modifier.weight(1f).testTag("intelligence.capabilities.search"),
            )
            if (onInstallFromGitHub == null) {
                IconButton(onClick = onAdd, enabled = !busy, modifier = Modifier.testTag("intelligence.capabilities.add")) {
                    Icon(Icons.Filled.Add, stringResource(addLabel))
                }
            } else {
                var expanded by remember { mutableStateOf(false) }
                Box {
                    IconButton(
                        onClick = { focus.clearFocus(); expanded = true }, enabled = !busy,
                        modifier = Modifier.testTag("intelligence.skills.actions"),
                    ) {
                        Icon(Icons.Filled.Add, stringResource(R.string.intelligence_more))
                    }
                    DropdownMenu(expanded, { expanded = false }) {
                        DropdownMenuItem(
                            text = { Text(stringResource(addLabel)) }, onClick = { expanded = false; onAdd() },
                            leadingIcon = { Icon(Icons.Filled.Add, null) },
                            modifier = Modifier.testTag("intelligence.capabilities.add"),
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.skill_github_install_button)) },
                            onClick = { expanded = false; onInstallFromGitHub() },
                            leadingIcon = { Icon(painterResource(R.drawable.nola_link), null) },
                            modifier = Modifier.testTag("intelligence.skills.github.open"),
                        )
                    }
                }
            }
        }
    }
    val term = query.trim()
    val matches = if (term.isEmpty()) visible else visible.filter {
        name(it.item).contains(term, ignoreCase = true) ||
            (it.access.canReadContent && detail(it.item).contains(term, ignoreCase = true))
    }
    if (matches.isEmpty()) {
        item(key = "$kind.noMatches") {
            NolaEmptyState(Icons.Filled.Search, stringResource(R.string.intelligence_capability_no_match)) {
                NolaEmptyAction(stringResource(R.string.notifications_clear_search), painterResource(R.drawable.nola_close),
                    { onQuery("") }, Modifier.testTag("intelligence.capabilities.clear"))
            }
        }
        return
    }
    // Compose only rows in the viewport. Retain the original index for the
    // permission projection, even after searching or changing column count.
    items(matches.chunked(columns), key = { it.first().key }, contentType = { kind.name }) { row ->
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.Top) {
            for ((id, index, entry, permission) in row) key(id) {
                val description = if (permission.canReadContent) remember(entry) { detail(entry) }
                    else stringResource(R.string.intelligence_resource_content_locked)
                CapabilityTile(
                    title = name(entry).ifBlank { stringResource(if (skills) R.string.chat_untitled_skill else R.string.chat_new_mcp_server) },
                    detail = description, icon = if (skills) R.drawable.nola_file else R.drawable.nola_link,
                    enabled = enabled(entry), canReadContent = permission.canReadContent,
                    canEdit = permission.canEditContent && !busy, canDelete = permission.canDelete, busy = busy,
                    modifier = Modifier.weight(1f).testTag("intelligence.capabilities.row.$id"),
                    onToggle = { onToggle(entry, it) }, onEdit = { onEdit(index, entry) }, onDelete = { onDelete(index, entry) },
                )
            }
            repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
        }
    }
}

@Composable
private fun CapabilityTile(
    title: String, detail: String, icon: Int, enabled: Boolean,
    canReadContent: Boolean, canEdit: Boolean, canDelete: Boolean, busy: Boolean,
    modifier: Modifier = Modifier, onToggle: (Boolean) -> Unit, onEdit: () -> Unit, onDelete: () -> Unit,
) {
    var menuExpanded by remember { mutableStateOf(false) }
    Column(modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Column(
                Modifier.weight(1f).clickable(
                    enabled = canReadContent && !busy, onClick = onEdit,
                    onClickLabel = stringResource(if (canEdit) R.string.intelligence_edit else R.string.intelligence_view),
                ).heightIn(min = 48.dp).padding(vertical = 6.dp, horizontal = 2.dp),
                verticalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                    Icon(painterResource(icon), null, Modifier.size(17.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(title, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    if (canReadContent) Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (detail.isNotBlank()) {
                    val preview = remember(detail) { detail.take(512).replace('\n', ' ').trim() }
                    Text(preview, style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
            NolaSwitch(enabled, onToggle, Modifier.semantics { contentDescription = title }, enabled = canEdit)
            if (canDelete) Box {
                IconButton(onClick = { menuExpanded = true }, enabled = !busy) {
                    Icon(painterResource(R.drawable.nola_more), stringResource(R.string.intelligence_more))
                }
                DropdownMenu(menuExpanded, { menuExpanded = false }) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) },
                        onClick = { menuExpanded = false; onDelete() }, enabled = !busy,
                        leadingIcon = { Icon(Icons.Filled.Delete, null, tint = MaterialTheme.colorScheme.error) },
                    )
                }
            }
        }
        HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
    }
}

private fun skillGalleryPreview(content: String): String = content.take(4096).lineSequence().map(String::trim)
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
