package com.nola.ui.screen.intelligence

import com.nola.data.local.isBuiltInSkill
import com.nola.data.local.isRewrittenSkill
import com.nola.data.local.shownDescription
import com.nola.data.local.shownName
import com.nola.data.local.skillKind
import com.nola.data.local.title
import android.content.Intent
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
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
import com.nola.domain.model.SkillKind
import com.nola.domain.model.UploadedContent
import com.nola.ui.components.*
import com.nola.ui.screen.models.HostPairingSheet
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaIcons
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
    data class Mcp(val server: McpServerConfig) : CapabilityDeletion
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
    section: IntelligenceSection,
    onBack: (() -> Unit)? = null,
    showHeaderTitle: Boolean = true,
) {
    val uriHandler = LocalUriHandler.current
    val pluginHost by viewModel.pluginHostAddress.collectAsStateWithLifecycle(initialValue = "")
    val state = viewModel.uiState.collectAsStateWithLifecycle().value
    val profile = state.profile
    var pairingHost by rememberSaveable { mutableStateOf(false) }
    var showGitHubSkillSheet by rememberSaveable { mutableStateOf(false) }
    var showsLearned by rememberSaveable { mutableStateOf(false) }
    if (showsLearned) PersonalIntelligenceDialog { showsLearned = false }
    if (pairingHost) {
        HostPairingSheet(onDismiss = { pairingHost = false }, onVerified = { address ->
            pairingHost = false; viewModel.openPlugins(address, { pairingHost = true }, uriHandler::openUri)
        })
    }
    val newSkillTemplate = stringResource(R.string.chat_new_skill_template)
    val language = LocalConfiguration.current.locales[0].toLanguageTag()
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
    LaunchedEffect(state.saveRevision, section, activeCapabilitySection) {
        if (state.saveRevision > lastShownSaveRevision) { lastShownSaveRevision = state.saveRevision; snackbarHostState.showSnackbar(savedSnackbarMessage) }
    }

    Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
    val pageTitle = stringResource(when (section) {
        IntelligenceSection.MEMORY -> R.string.intelligence_memories_title
        IntelligenceSection.EXTENSIONS -> R.string.settings_capabilities
    })
    val addSkill = {
        val id = UUID.randomUUID().toString()
        savedSkillEditorOpen = true; savedSkillEditorIndex = null; savedSkillEditorResourceId = id
        skillEditor = SkillEditor(null, UploadedContent(name = "", content = newSkillTemplate, kind = "markdown", resourceId = id))
    }
    val addMcpServer = { savedMcpServerId = null; savedMcpRevision = null; savedMcpEditorOpen = true }
    val actions: @Composable RowScope.() -> Unit = {
        if (state.isSaving || state.isLoadingProfile) Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        }
        // An empty list offers the same action in the middle of the page.
        if (section == IntelligenceSection.EXTENSIONS && state.hasLoadedProfile && state.profileLoadError == null) when (activeCapabilitySection) {
            CapabilitySection.SKILLS -> if (state.skillAccess.any { it.canReadMetadata }) AddSkillMenu(!state.isSaving, addSkill) { showGitHubSkillSheet = true }
            CapabilitySection.MCP -> if (state.mcpAccess.any { it.canReadMetadata }) {
                val label = stringResource(R.string.chat_add_mcp_endpoint)
                NolaIconButton(label, addMcpServer, Modifier.testTag("intelligence.capabilities.add"), !state.isSaving) { Icon(NolaIcons.Plus, label, Modifier.size(20.dp)) }
            }
            else -> Unit
        }
    }
    if (onBack != null) NolaTopAppBar(pageTitle, Modifier.widthIn(max = 1_020.dp), onBack = onBack, actions = actions)
    else if (showHeaderTitle) NolaRootPageTitle(pageTitle, Modifier.widthIn(max = 1_020.dp).padding(horizontal = 20.dp), actions)
    BoxWithConstraints(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
        val columns = when {
            maxWidth >= 880.dp -> 3
            maxWidth >= 600.dp -> 2
            else -> 1
        }
        LazyColumn(
            modifier = Modifier.widthIn(max = 1_020.dp).fillMaxWidth(),
            state = listState,
            contentPadding = PaddingValues(start = 20.dp, end = 20.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.Top,
        ) {
            if (section != IntelligenceSection.EXTENSIONS) item {
                Text(stringResource(R.string.intelligence_subtitle), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (section == IntelligenceSection.EXTENSIONS) {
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
            val needsProfile = section == IntelligenceSection.MEMORY ||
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

            if (section == IntelligenceSection.MEMORY) {
                fun edit(kind: IntelligenceEntryKind, index: Int, value: String) {
                    val record = profile.entryRecord(kind, index)
                    editor = IntelligenceEditor(kind, index, value, record?.id, record?.updatedAt)
                }
                memoryEntries(IntelligenceEntryKind.Preference, profile.userPreferences, { editor = IntelligenceEditor(IntelligenceEntryKind.Preference, null, "") }, ::edit, ::beginEntryDeletion)
                memoryEntries(IntelligenceEntryKind.Memory, profile.longTermMemory, { editor = IntelligenceEditor(IntelligenceEntryKind.Memory, null, "") }, ::edit, ::beginEntryDeletion)
                item(key = "learning") {
                    NolaGroup(modifier = Modifier.padding(top = 20.dp)) {
                        NolaValueRow(stringResource(R.string.personal_intelligence_title), "", { showsLearned = true },
                            Modifier.testTag("memory.learned"), opensPage = true)
                    }
                    Text(
                        stringResource(R.string.personal_intelligence_hero_detail), Modifier.padding(horizontal = NolaSpacing.xs, vertical = NolaSpacing.md),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            } else when (activeCapabilitySection) {
                CapabilitySection.PLUGINS -> item(key = "plugins") {
                    val connected = pluginHost.isNotBlank()
                    NolaEmptyState(
                        NolaConcepts.Capabilities, stringResource(R.string.intelligence_plugins_title),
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
                        name = { it.shownName(language) }, enabled = { it.enabled },
                        detail = { it.shownDescription(language).ifBlank { skillGalleryPreview(it.content) } },
                        onAdd = addSkill,
                        onInstallFromGitHub = { showGitHubSkillSheet = true },
                        onEdit = { idx, skill ->
                            val editable = state.skillAccess.getOrNull(idx)?.canEditContent == true
                            viewModel.openSkill(skill) { loaded, snap ->
                                savedSkillEditorOpen = true; savedSkillEditorIndex = idx; savedSkillEditorResourceId = loaded.resourceId
                                skillEditor = SkillEditor(idx, loaded, editable, snap)
                            }
                        },
                        onToggle = viewModel::setSkillEnabled,
                        kinds = profile.skillKinds, kindOf = { it.skillKind }, language = language,
                    )
                    if (profile.removedBuiltInSkills > 0 && skillQuery.isBlank()) item(key = "skills.removed") {
                        NolaGroup(modifier = Modifier.padding(top = NolaSpacing.lg)) {
                            Row(
                                Modifier.fillMaxWidth().clickable(!state.isSaving, role = Role.Button, onClick = viewModel::restoreBuiltInSkills)
                                    .heightIn(min = 48.dp).padding(horizontal = NolaSpacing.lg).testTag("intelligence.skills.restore"),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(rememberSkillWords()("restoreRemoved"), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                                Text(profile.removedBuiltInSkills.toString(), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                CapabilitySection.TOOLS -> item(key = "toolsets") {
                    Spacer(Modifier.height(14.dp))
                    CustomToolsAndToolsetsPanel(onShowMessage = { msg -> coroutineScope.launch { snackbarHostState.showSnackbar(msg) } })
                }
                CapabilitySection.MCP -> {
                    managedCapabilityLibrary(
                        kind = CapabilitySection.MCP, columns = columns, entries = profile.mcpServers, access = state.mcpAccess,
                        query = mcpQuery, onQuery = { mcpQuery = it }, busy = state.isSaving,
                        identity = { it.serverId }, name = { it.name }, enabled = { it.enabled }, detail = { it.url },
                        onAdd = addMcpServer,
                        onEdit = { _, s -> savedMcpServerId = s.serverId; savedMcpRevision = s.canonicalRevision; savedMcpEditorOpen = true },
                        status = { if (it.enabled) McpState(it) },
                        onToggle = viewModel::setMcpEnabled,
                    )
                }
            }
        }
        SnackbarHost(snackbarHostState, Modifier.align(Alignment.BottomCenter).padding(16.dp))
    }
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
    val closeSkillEditor = { skillEditor = null; savedSkillEditorOpen = false; savedSkillEditorIndex = null; savedSkillEditorResourceId = null }
    skillEditor?.let { active ->
        val saved = active.snapshot?.takeIf { active.index != null }
        SkillEditorDialog(
            active, state.isSaving, state.errorMessage, language,
            onDismiss = { closeSkillEditor(); viewModel.clearError() },
            onDelete = saved?.takeIf { state.skillAccess.getOrNull(active.index!!)?.canDelete == true }?.let { { pendingDeletion = CapabilityDeletion.Skill(active.skill, it) } },
            onReset = saved?.let { { viewModel.resetSkill(active.skill, it) { if (skillEditor == active) closeSkillEditor() } } },
            onSave = { name, desc, content ->
                viewModel.saveSkill(active.skill, active.snapshot, name, desc, content) { if (skillEditor == active) closeSkillEditor() }
            },
        )
    }
    mcpEditor?.let { active ->
        val context = LocalContext.current
        McpEditorDialog(
            active,
            // The state is about the saved server.
            connection = if (active.index == null || !active.server.enabled) null else { ->
                McpConnection(active.server, state.mcpContact, onCheck = { viewModel.checkMcp(active.server) },
                    onSignIn = { viewModel.signInMcp(active.server) { context.startActivity(Intent(Intent.ACTION_VIEW, it)) } },
                    onSignOut = { viewModel.signOutMcp(active.server) })
            },
            revisionChanged = active.index != null && (active.server.canonicalRevision != savedMcpRevision || state.rejectedMcpDraft == (active.server.serverId to savedMcpRevision)),
            isSaving = state.isSaving, errorMessage = state.errorMessage,
            onDismiss = { savedMcpEditorOpen = false; savedMcpServerId = null; viewModel.clearError() },
            onDelete = active.index?.takeIf { state.mcpAccess.getOrNull(it)?.canDelete == true }?.let { { pendingDeletion = CapabilityDeletion.Mcp(active.server) } },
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
            message = when (target) {
                is CapabilityDeletion.Skill -> target.skill.shownName(language) + if (target.skill.isBuiltInSkill) "\n" + rememberSkillWords()("removeBuiltIn") else ""
                is CapabilityDeletion.Mcp -> target.server.name
            },
            confirmLabel = stringResource(R.string.common_delete),
            onDismiss = { pendingDeletion = null },
            onConfirm = {
                when (target) {
                    is CapabilityDeletion.Skill -> { closeSkillEditor(); viewModel.deleteSkill(target.skill, target.snapshot) }
                    is CapabilityDeletion.Mcp -> { savedMcpEditorOpen = false; savedMcpServerId = null; viewModel.deleteMcpServer(target.server) }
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
        modifier = Modifier.padding(top = NolaSpacing.sm),
        onSelect = onSelect,
    )
}

/** What Nola knows of one kind: the entries, then the row that adds another. */
private fun LazyListScope.memoryEntries(
    kind: IntelligenceEntryKind, entries: List<String>, onAdd: () -> Unit,
    onEdit: (IntelligenceEntryKind, Int, String) -> Unit, onDelete: (IntelligenceEntryKind, Int, String) -> Unit,
) {
    val preference = kind == IntelligenceEntryKind.Preference
    item(key = "$kind.title") {
        Text(
            stringResource(if (preference) R.string.intelligence_preferences_title else R.string.intelligence_memories_title),
            Modifier.padding(start = NolaSpacing.xs, top = 20.dp, bottom = 6.dp).semantics { heading() },
            style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    val keyedEntries = buildList(entries.size) {
        val seen = HashMap<String, Int>()
        entries.forEachIndexed { idx, value ->
            val occ = seen.merge(value, 1, Int::plus) ?: 1
            add(Triple("$kind:$value#$occ", idx, value))
        }
    }
    items(keyedEntries, key = { it.first }) { (_, index, value) ->
        Column(Modifier.nolaGroupItem(first = index == 0, last = false)) {
            IntelligenceEntryRow(value, { onEdit(kind, index, value) }, { onDelete(kind, index, value) })
            NolaGroupDivider()
        }
    }
    item(key = "$kind.add") {
        Column(Modifier.nolaGroupItem(first = entries.isEmpty(), last = true)) {
            if (entries.isEmpty()) {
                Text(
                    stringResource(if (preference) R.string.intelligence_preferences_empty else R.string.intelligence_memories_empty),
                    Modifier.padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                NolaGroupDivider()
            }
            Row(
                Modifier.fillMaxWidth().testTag("memory.add.${kind.name}").clickable(role = Role.Button, onClick = onAdd)
                    .heightIn(min = 48.dp).padding(horizontal = NolaSpacing.lg),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
            ) {
                Icon(NolaIcons.Plus, null, Modifier.size(18.dp))
                Text(stringResource(if (preference) R.string.intelligence_add_preference else R.string.intelligence_add_memory), style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}

@Composable
private fun IntelligenceEntryRow(text: String, onEdit: () -> Unit, onDelete: () -> Unit) {
    var menuExpanded by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.intelligence_edit), role = Role.Button, onClick = onEdit)
            .padding(start = NolaSpacing.lg, end = NolaSpacing.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, Modifier.weight(1f).padding(vertical = NolaSpacing.md), style = MaterialTheme.typography.bodyMedium)
        Box {
            IconButton({ menuExpanded = true }, Modifier.size(48.dp)) {
                Icon(NolaIcons.More, stringResource(R.string.intelligence_more), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            NolaMenu(menuExpanded, { menuExpanded = false }) {
                DropdownMenuItem({ Text(stringResource(R.string.intelligence_edit)) }, { menuExpanded = false; onEdit() }, leadingIcon = { Icon(NolaIcons.Edit, null) })
                DropdownMenuItem({ Text(stringResource(R.string.intelligence_delete), color = MaterialTheme.colorScheme.error) }, { menuExpanded = false; onDelete() },
                    leadingIcon = { Icon(NolaIcons.Trash, null, tint = MaterialTheme.colorScheme.error) })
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
    kinds: List<SkillKind> = emptyList(),
    kindOf: (T) -> String? = { null },
    language: String = "",
    status: @Composable (T) -> Unit = {},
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
                if (skills) NolaConcepts.Capabilities else NolaConcepts.Mcp,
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
        NolaListSearch(
            query, stringResource(R.string.intelligence_capability_search), onQuery,
            onSearch = { focus.clearFocus() }, onClear = { onQuery("") },
            modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp).testTag("intelligence.capabilities.search"),
        )
    }
    val term = query.trim()
    val matches = if (term.isEmpty()) visible else visible.filter {
        name(it.item).contains(term, ignoreCase = true) ||
            (it.access.canReadContent && detail(it.item).contains(term, ignoreCase = true))
    }
    if (matches.isEmpty()) {
        item(key = "$kind.noMatches") {
            NolaEmptyState(NolaIcons.Search, stringResource(R.string.intelligence_capability_no_match)) {
                NolaEmptyAction(stringResource(R.string.notifications_clear_search), painterResource(R.drawable.nola_close),
                    { onQuery("") }, Modifier.testTag("intelligence.capabilities.clear"))
            }
        }
        return
    }
    // Compose only rows in the viewport. Retain the original index for the
    // permission projection, even after searching or changing column count.
    for (kind in if (skills) kinds else listOf(null)) {
        val rows = matches.filter { kind == null || kindOf(it.item) == kind.id }.chunked(columns)
        if (rows.isEmpty()) continue
        if (kind != null) item(key = "kind.${kind.id}") {
            Text(
                kind.title(language), Modifier.padding(start = NolaSpacing.xs, top = NolaSpacing.md, bottom = 6.dp).semantics { heading() },
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        itemsIndexed(rows, key = { _, row -> row.first().key }, contentType = { _, _ -> "capability" }) { position, row ->
            if (columns == 1 && position > 0) Box(Modifier.background(MaterialTheme.colorScheme.surface)) { NolaGroupDivider(inset = 48.dp) }
            Row(Modifier.fillMaxWidth().padding(bottom = if (columns > 1) NolaSpacing.md else 0.dp), horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.Top) {
                for ((id, index, entry, permission) in row) key(id) {
                    val description = if (permission.canReadContent) remember(entry) { detail(entry) }
                        else stringResource(R.string.intelligence_resource_content_locked)
                    CapabilityTile(
                        title = name(entry).ifBlank { stringResource(if (skills) R.string.chat_untitled_skill else R.string.chat_new_mcp_server) },
                        detail = description, icon = kind?.let { NolaIcons.named(it.icon) } ?: if (skills) NolaConcepts.Capabilities else NolaConcepts.Mcp,
                        enabled = enabled(entry), canReadContent = permission.canReadContent,
                        canEdit = permission.canEditContent && !busy, busy = busy,
                        modifier = Modifier.weight(1f).nolaGroupItem(columns > 1 || position == 0, columns > 1 || position == rows.lastIndex)
                            .testTag("intelligence.capabilities.row.$id"),
                        onToggle = { onToggle(entry, it) }, onEdit = { onEdit(index, entry) }, status = { status(entry) },
                    )
                }
                repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
            }
        }
    }
}

@Composable
private fun AddSkillMenu(enabled: Boolean, onAdd: () -> Unit, onInstallFromGitHub: () -> Unit) {
    val focus = LocalFocusManager.current
    var expanded by remember { mutableStateOf(false) }
    Box {
        val label = stringResource(R.string.chat_new_skill)
        NolaIconButton(label, { focus.clearFocus(); expanded = true }, Modifier.testTag("intelligence.skills.actions"), enabled) {
            Icon(NolaIcons.Plus, label, Modifier.size(20.dp))
        }
        NolaMenu(expanded, { expanded = false }) {
            DropdownMenuItem(
                text = { Text(label) }, onClick = { expanded = false; onAdd() },
                leadingIcon = { Icon(NolaIcons.Plus, null) }, modifier = Modifier.testTag("intelligence.capabilities.add"),
            )
            DropdownMenuItem(
                text = { Text(stringResource(R.string.skill_github_install_button)) }, onClick = { expanded = false; onInstallFromGitHub() },
                leadingIcon = { Icon(painterResource(R.drawable.nola_link), null) }, modifier = Modifier.testTag("intelligence.skills.github.open"),
            )
        }
    }
}

@Composable
private fun CapabilityTile(
    title: String, detail: String, icon: ImageVector, enabled: Boolean,
    canReadContent: Boolean, canEdit: Boolean, busy: Boolean,
    modifier: Modifier = Modifier, onToggle: (Boolean) -> Unit, onEdit: () -> Unit, status: @Composable () -> Unit = {},
) {
    Row(modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).clickable(
                enabled = canReadContent && !busy, onClick = onEdit,
                onClickLabel = stringResource(if (canEdit) R.string.intelligence_edit else R.string.intelligence_view),
            ).padding(start = NolaSpacing.lg, end = NolaSpacing.md, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (detail.isNotBlank()) Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                status()
            }
        }
        NolaSwitch(enabled, onToggle, Modifier.padding(end = NolaSpacing.lg).semantics { contentDescription = title }, enabled = canEdit)
    }
}

private fun skillGalleryPreview(content: String): String = content.take(4096).lineSequence().map(String::trim)
    .filter { it.isNotBlank() && it != "---" && !it.startsWith("#") && !it.startsWith("name:", true) && !it.startsWith("description:", true) }
    .take(3).joinToString(" ").replace(Regex("\\s+"), " ").trim()

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GuardedLibraryEditorSheet(
    editorKey: String, title: String, isEditable: Boolean, isSaving: Boolean, dirty: Boolean,
    canSave: Boolean, fullHeight: Boolean, onDismiss: () -> Unit, onSave: () -> Unit, onDelete: (() -> Unit)? = null,
    fields: @Composable ColumnScope.() -> Unit,
) {
    var discard by rememberSaveable(editorKey) { mutableStateOf(false) }
    val requestDismiss = { if (!isSaving) { if (dirty) discard = true else onDismiss() } }
    if (discard) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { discard = false })
    val sheetState = rememberGuardedEditorSheetState(isSaving, dirty) { discard = true }
    NolaModalBottomSheet(onDismissRequest = requestDismiss, sheetState = sheetState) {
        val actions: @Composable () -> Unit = {
            Row(Modifier.fillMaxWidth().padding(vertical = if (fullHeight) 12.dp else 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                if (onDelete != null) {
                    TextButton(onDelete, Modifier.testTag("capability.editor.delete"), enabled = !isSaving) { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) }
                    Spacer(Modifier.weight(1f))
                }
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
internal fun SkillEditorDialog(
    editor: SkillEditor, isSaving: Boolean, errorMessage: String?, language: String, onDismiss: () -> Unit,
    onDelete: (() -> Unit)?, onReset: (() -> Unit)?, onSave: (String, String, String) -> Unit,
) {
    // Nola names and describes its own Skills. The person changes what they do.
    val builtIn = editor.skill.isBuiltInSkill
    val words = rememberSkillWords()
    var asksToReset by rememberSaveable { mutableStateOf(false) }
    if (asksToReset) NolaConfirmDialog(
        title = words("resetTitle"), message = words("resetBody"), confirmLabel = words("reset"),
        onDismiss = { asksToReset = false }, onConfirm = { asksToReset = false; onReset?.invoke() },
    )
    val editorKey = editor.skill.resourceId ?: editor.index?.toString() ?: editor.skill.name
    var name by rememberSaveable(editorKey) { mutableStateOf(editor.skill.name) }
    var description by rememberSaveable(editorKey) { mutableStateOf(editor.skill.description) }
    var content by rememberSaveable(editorKey) { mutableStateOf(editor.skill.content) }
    GuardedLibraryEditorSheet(
        editorKey, if (builtIn) editor.skill.shownName(language)
            else stringResource(when { !editor.isEditable -> R.string.intelligence_view; editor.index == null -> R.string.chat_new_skill; else -> R.string.intelligence_edit }),
        editor.isEditable, isSaving, editor.isEditable && (name != editor.skill.name || description != editor.skill.description || content != editor.skill.content),
        name.isNotBlank() && content.isNotBlank(), fullHeight = true, onDismiss = onDismiss, onSave = { onSave(name, description, content) }, onDelete = onDelete,
    ) {
        if (isSaving) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (errorMessage != null) Text(errorMessage.ifBlank { stringResource(R.string.intelligence_editor_save_failed) }, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        GithubSkillSourceLink(editor.skill)
        if (builtIn) Text(editor.skill.shownDescription(language), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        else {
            NolaTextField(name, { name = it }, Modifier.fillMaxWidth().testTag("skill.editor.name"), label = { Text(stringResource(R.string.chat_skill_name)) }, singleLine = true, enabled = editor.isEditable && !isSaving)
            NolaTextField(description, { description = it }, Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.chat_skill_description)) }, maxLines = 3, enabled = editor.isEditable && !isSaving)
        }
        NolaTextField(content, { content = it }, Modifier.fillMaxWidth().testTag("skill.editor.content"), label = { Text(stringResource(R.string.chat_skill_content)) },
            supportingText = { Text(stringResource(R.string.intelligence_skill_characters, content.length)) }, minLines = 6, maxLines = 14, enabled = editor.isEditable && !isSaving)
        if (editor.skill.isRewrittenSkill && onReset != null) TextButton({ asksToReset = true }, Modifier.testTag("skill.editor.reset"), enabled = !isSaving) { Text(words("reset")) }
    }
}

@Composable
internal fun McpEditorDialog(
    editor: McpEditor, revisionChanged: Boolean, isSaving: Boolean, errorMessage: String?, onDismiss: () -> Unit, onSave: (String, String) -> Unit,
    connection: (@Composable () -> Unit)? = null, onDelete: (() -> Unit)? = null,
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
        !revisionChanged && name.isNotBlank() && isValidUrl, fullHeight = false, onDismiss = onDismiss, onSave = { onSave(name, normalizedUrl) }, onDelete = onDelete,
    ) {
        connection?.invoke()
        NolaTextField(name, { name = it }, Modifier.fillMaxWidth().testTag("mcp.editor.name"), label = { Text(stringResource(R.string.scheduled_name)) }, singleLine = true, enabled = editor.isEditable && !isSaving)
        NolaTextField(url, { url = it }, Modifier.fillMaxWidth().testTag("mcp.editor.endpoint"), label = { Text(stringResource(R.string.chat_endpoint_url)) },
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
                NolaTextField(value, { value = it }, Modifier.fillMaxWidth(), placeholder = { Text(stringResource(R.string.intelligence_editor_placeholder)) }, minLines = 2, maxLines = 5, enabled = !isSaving)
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
                    Surface(shape = RoundedCornerShape(NolaRadius.card), color = container, border = BorderStroke(1.dp, border), modifier = Modifier.fillMaxWidth().testTag(tag)) {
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
                    NolaTextField(
                        searchQuery, { searchQuery = it }, Modifier.weight(1f).testTag("skill.github.search.input"),
                        placeholder = { Text(stringResource(R.string.skill_github_search_placeholder)) }, leadingIcon = { Icon(NolaIcons.Search, null) },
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
                            Surface(shape = RoundedCornerShape(NolaRadius.panel), color = MaterialTheme.colorScheme.surface, modifier = Modifier.fillMaxWidth()) {
                                Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                            Text(item.repo, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, false))
                                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                                                Icon(NolaIcons.Star, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
                                                Text(item.stars.toString(), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                            }
                                        }
                                        item.description?.takeIf { it.isNotBlank() }?.let {
                                            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                        }
                                    }
                                    OutlinedButton({ onInstall(item.repo, null) }, enabled = !state.isInstalling, shape = NolaDialogTokens.buttonShape, modifier = Modifier.heightIn(min = 40.dp)) {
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
                NolaTextField(directSource, { directSource = it }, Modifier.fillMaxWidth().testTag("skill.github.direct.source"),
                    label = { Text(stringResource(R.string.skill_github_source_label)) }, placeholder = { Text(stringResource(R.string.skill_github_source_placeholder)) }, singleLine = true, enabled = !state.isInstalling)
                NolaTextField(directSkillPath, { directSkillPath = it }, Modifier.fillMaxWidth().testTag("skill.github.direct.path"),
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
