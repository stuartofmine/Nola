package com.nola.ui.screen.intelligence

import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.FileDownload
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.core.NolaJson
import com.nola.data.local.CustomToolDef
import com.nola.data.local.CustomToolDriver
import com.nola.data.local.CustomToolTestResult
import com.nola.data.local.ToolsetDef
import com.nola.data.local.defaultCustomToolParametersSchema
import com.nola.ui.components.NolaAlertDialog
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaDialogTokens
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaSwitch
import com.nola.ui.components.nolaChoiceChipBorder
import com.nola.ui.components.nolaChoiceChipColors
import com.nola.ui.components.nolaDestructiveButtonBorder
import com.nola.ui.components.nolaDestructiveButtonColors
import com.nola.ui.components.nolaFlatButtonElevation
import com.nola.ui.components.nolaPrimaryButtonBorder
import com.nola.ui.components.nolaPrimaryButtonColors

private enum class CustomToolsSubTab { TOOLSETS, CUSTOM_TOOLS }

private enum class DriverKindOption(val wire: String, @StringRes val labelRes: Int) {
    HTTP("http", R.string.custom_tools_driver_http),
    SHELL("shell", R.string.custom_tools_driver_shell),
    QUICK_JS("quick_js", R.string.custom_tools_driver_quickjs),
    SQLITE("sqlite", R.string.custom_tools_driver_sqlite),
}

private val HTTP_METHODS = listOf("GET", "POST", "PUT", "PATCH", "DELETE")

@Composable
fun CustomToolsAndToolsetsPanel(
    viewModel: CustomToolsViewModel = hiltViewModel(),
    onShowMessage: (String) -> Unit = {},
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val clipboard = LocalClipboardManager.current

    var subTab by rememberSaveable { mutableStateOf(CustomToolsSubTab.TOOLSETS) }
    var original by remember { mutableStateOf<ToolsetDef?>(null) }
    var showCreateToolsetDialog by remember { mutableStateOf(false) }
    var showImportDialog by rememberSaveable { mutableStateOf(false) }
    var showCreateToolDialog by rememberSaveable { mutableStateOf(false) }
    var testingTool by remember { mutableStateOf<CustomToolDef?>(null) }
    var pendingDeleteToolset by remember { mutableStateOf<ToolsetDef?>(null) }
    var pendingDeleteTool by remember { mutableStateOf<CustomToolDef?>(null) }

    LaunchedEffect(state.statusMessage) {
        val msg = state.statusMessage ?: return@LaunchedEffect
        onShowMessage(msg)
        viewModel.clearStatus()
    }

    Column(
        modifier = Modifier.fillMaxWidth().testTag("intelligence.capabilities.tools.panel"),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ScrollableRow {
            ChoiceChip(
                selected = subTab == CustomToolsSubTab.TOOLSETS,
                label = stringResource(R.string.custom_tools_tab_toolsets_count, state.toolsets.size),
                onClick = { subTab = CustomToolsSubTab.TOOLSETS },
            )
            ChoiceChip(
                selected = subTab == CustomToolsSubTab.CUSTOM_TOOLS,
                label = stringResource(R.string.custom_tools_tab_tools_count, state.customTools.size),
                onClick = { subTab = CustomToolsSubTab.CUSTOM_TOOLS },
            )
            Spacer(Modifier.width(4.dp))
            IconButton(onClick = { viewModel.refresh() }, enabled = !state.isLoading && !state.isBusy) {
                if (state.isLoading || state.isBusy) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                } else {
                    Icon(Icons.Filled.Refresh, contentDescription = stringResource(R.string.common_retry))
                }
            }
        }

        state.errorMessage?.let { error ->
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.errorContainer,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.35f)),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.weight(1f))
                    TextButton(onClick = viewModel::clearError) { Text(stringResource(R.string.common_ok)) }
                }
            }
        }

        when (subTab) {
            CustomToolsSubTab.TOOLSETS -> ToolsetsSection(
                toolsets = state.toolsets,
                isBusy = state.isBusy,
                onCreate = { original = null; showCreateToolsetDialog = true },
                onEdit = { original = it; showCreateToolsetDialog = true },
                onImport = { showImportDialog = true },
                onExport = { toolset -> viewModel.exportToolset(toolset.id) { clipboard.setText(AnnotatedString(it)) } },
                onDelete = { pendingDeleteToolset = it },
            )
            CustomToolsSubTab.CUSTOM_TOOLS -> CustomToolsSection(
                tools = state.customTools,
                isBusy = state.isBusy,
                onCreate = { showCreateToolDialog = true },
                onToggleEnabled = viewModel::toggleCustomToolEnabled,
                onTest = { tool -> viewModel.clearTestResult(); testingTool = tool },
                onDelete = { pendingDeleteTool = it },
            )
        }
    }

    if (showCreateToolsetDialog) {
        CreateToolsetDialog(
            original = original, builtinOptions = state.builtins, serverOptions = state.servers,
            availableCustomTools = state.customTools, isBusy = state.isBusy,
            onDismiss = { showCreateToolsetDialog = false },
            onCreate = { def -> viewModel.createToolset(def) { showCreateToolsetDialog = false } },
        )
    }
    if (showImportDialog) {
        ImportToolsetDialog(
            isBusy = state.isBusy,
            onDismiss = { showImportDialog = false },
            onImport = { json -> viewModel.importToolset(json) { showImportDialog = false } },
        )
    }
    if (showCreateToolDialog) {
        CreateCustomToolDialog(
            isBusy = state.isBusy,
            onDismiss = { showCreateToolDialog = false },
            onCreate = { def, secret -> viewModel.createCustomTool(def, secret) { showCreateToolDialog = false } },
        )
    }
    testingTool?.let { tool ->
        TestCustomToolDialog(
            tool = tool, isTesting = state.isTesting, result = state.testResult,
            onDismiss = { testingTool = null; viewModel.clearTestResult() },
            onRunTest = { argsJson -> viewModel.testCustomTool(tool.id, argsJson) },
        )
    }
    pendingDeleteToolset?.let { target ->
        DeleteConfirmDialog(
            titleRes = R.string.custom_tools_delete_toolset_title,
            targetName = target.name,
            onDismiss = { pendingDeleteToolset = null },
            onConfirm = { viewModel.deleteToolset(target.id); pendingDeleteToolset = null },
        )
    }
    pendingDeleteTool?.let { target ->
        DeleteConfirmDialog(
            titleRes = R.string.custom_tools_delete_tool_title,
            targetName = target.displayName.ifBlank { target.name },
            onDismiss = { pendingDeleteTool = null },
            onConfirm = { viewModel.deleteCustomTool(target.id); pendingDeleteTool = null },
        )
    }
}

@Composable
private fun ToolsetsSection(
    toolsets: List<ToolsetDef>,
    isBusy: Boolean,
    onCreate: () -> Unit,
    onImport: () -> Unit,
    onEdit: (ToolsetDef) -> Unit,
    onExport: (ToolsetDef) -> Unit,
    onDelete: (ToolsetDef) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        SectionHeader(R.string.custom_tools_toolsets_title, R.string.custom_tools_toolsets_subtitle)
        ScrollableRow {
            PrimaryPillButton(R.string.custom_tools_new_toolset, !isBusy, onCreate)
            OutlinedButton(
                onClick = onImport,
                enabled = !isBusy,
                shape = CircleShape,
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
            ) {
                Icon(Icons.Filled.FileDownload, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.custom_tools_import_json))
            }
        }
        if (toolsets.isEmpty()) {
            NolaEmptyState(
                icon = Icons.Filled.Build,
                title = stringResource(R.string.custom_tools_toolsets_empty_title),
                message = stringResource(R.string.custom_tools_toolsets_empty_message),
            )
        } else {
            Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                toolsets.forEach { toolset ->
                    ToolsetCard(toolset, isBusy, onEdit, { onExport(toolset) }, { onDelete(toolset) })
                }
            }
        }
    }
}

@Composable
private fun ToolsetCard(
    toolset: ToolsetDef,
    isBusy: Boolean,
    onEdit: (ToolsetDef) -> Unit,
    onExport: () -> Unit,
    onDelete: () -> Unit,
) {
    PanelCard {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = toolset.localizedTitle(),
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (toolset.builtinPreset) StatusPill(stringResource(R.string.custom_tools_badge_preset))
        }
        ScrollableRow(spacing = 6.dp) {
            StatusPill(stringResource(if (toolset.activationMode == "always_active") R.string.custom_tools_mode_always_active else R.string.custom_tools_mode_on_demand))
            if (toolset.readOnlyOnly) StatusPill(stringResource(R.string.custom_tools_badge_read_only))
        }
        val displayDesc = if (toolset.builtinPreset) {
            when (toolset.id) {
                "preset_readonly_code_audit" -> stringResource(R.string.custom_tools_preset_preset_readonly_code_audit_desc)
                "preset_fullstack_dev" -> stringResource(R.string.custom_tools_preset_preset_fullstack_dev_desc)
                "preset_research_web" -> stringResource(R.string.custom_tools_preset_preset_research_web_desc)
                else -> toolset.description
            }
        } else toolset.description
        if (displayDesc.isNotBlank()) {
            Text(displayDesc, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(
            stringResource(R.string.custom_tools_toolset_counts, toolset.builtinTools.size, toolset.customToolIds.size, toolset.mcpServers.size),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        @OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
        androidx.compose.foundation.layout.FlowRow(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            if (!toolset.builtinPreset) {
                TextButton(onClick = { onEdit(toolset) }, enabled = !isBusy) { Text(stringResource(R.string.toolset_ui_edit)) }
            }
            val copyName = toolset.localizedTitle() + " · " + stringResource(R.string.toolset_ui_duplicate)
            TextButton(
                onClick = { onEdit(toolset.copy(id = "", name = copyName, description = displayDesc, builtinPreset = false, createdAtMs = 0, updatedAtMs = 0)) },
                enabled = !isBusy,
            ) { Text(stringResource(R.string.toolset_ui_duplicate)) }
            TextButton(onClick = onExport, enabled = !isBusy, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                Icon(Icons.Filled.ContentCopy, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text(stringResource(R.string.custom_tools_export_json))
            }
            if (!toolset.builtinPreset) {
                IconButton(onClick = onDelete, enabled = !isBusy) {
                    Icon(Icons.Filled.Delete, contentDescription = stringResource(R.string.common_delete), modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.error)
                }
            }
        }
    }
}

@Composable
private fun CustomToolsSection(
    tools: List<CustomToolDef>,
    isBusy: Boolean,
    onCreate: () -> Unit,
    onToggleEnabled: (CustomToolDef, Boolean) -> Unit,
    onTest: (CustomToolDef) -> Unit,
    onDelete: (CustomToolDef) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        SectionHeader(R.string.custom_tools_section_title, R.string.custom_tools_section_subtitle)
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            PrimaryPillButton(R.string.custom_tools_new_tool, !isBusy, onCreate)
        }
        if (tools.isEmpty()) {
            NolaEmptyState(
                icon = Icons.Filled.Build,
                title = stringResource(R.string.custom_tools_empty_title),
                message = stringResource(R.string.custom_tools_empty_message),
            )
        } else {
            Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                tools.forEach { tool ->
                    CustomToolCard(tool, isBusy, { onToggleEnabled(tool, it) }, { onTest(tool) }, { onDelete(tool) })
                }
            }
        }
    }
}

@Composable
private fun CustomToolCard(
    tool: CustomToolDef,
    isBusy: Boolean,
    onToggleEnabled: (Boolean) -> Unit,
    onTest: () -> Unit,
    onDelete: () -> Unit,
) {
    val title = tool.displayName.ifBlank { tool.name }
    val driverLabel = stringResource(
        when (tool.driver) {
            is CustomToolDriver.Http -> R.string.custom_tools_driver_http
            is CustomToolDriver.Shell -> R.string.custom_tools_driver_shell
            is CustomToolDriver.QuickJs -> R.string.custom_tools_driver_quickjs
            is CustomToolDriver.Sqlite -> R.string.custom_tools_driver_sqlite
        }
    )
    PanelCard {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(tool.name, style = MaterialTheme.typography.labelSmall, fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            NolaSwitch(checked = tool.enabled, onCheckedChange = onToggleEnabled, enabled = !isBusy, modifier = Modifier.semantics { contentDescription = title })
        }
        ScrollableRow(spacing = 6.dp) {
            StatusPill(driverLabel)
            if (tool.readOnly) StatusPill(stringResource(R.string.custom_tools_badge_read_only))
            if (tool.hasSecret) StatusPill(stringResource(R.string.custom_tools_badge_secret))
        }
        if (tool.description.isNotBlank()) {
            Text(tool.description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        ScrollableRow {
            TextButton(onClick = onTest, enabled = !isBusy, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                Icon(Icons.Filled.PlayArrow, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text(stringResource(R.string.custom_tools_test_action))
            }
            TextButton(onClick = onDelete, enabled = !isBusy, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                Icon(Icons.Filled.Delete, contentDescription = null, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.error)
                Spacer(Modifier.width(4.dp))
                Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error)
            }
        }
    }
}

@Composable
internal fun ToolsetDef.localizedTitle(): String = when (id) {
    "preset_readonly_code_audit" -> stringResource(R.string.custom_tools_preset_preset_readonly_code_audit_name)
    "preset_fullstack_dev" -> stringResource(R.string.custom_tools_preset_preset_fullstack_dev_name)
    "preset_research_web" -> stringResource(R.string.custom_tools_preset_preset_research_web_name)
    else -> name
}

@Composable
private fun CreateToolsetDialog(
    original: ToolsetDef?, builtinOptions: List<String>, serverOptions: List<String>,
    availableCustomTools: List<CustomToolDef>, isBusy: Boolean, onDismiss: () -> Unit, onCreate: (ToolsetDef) -> Unit,
) {
    val base = original ?: ToolsetDef(name = "")
    var name by remember { mutableStateOf(base.name) }
    var description by remember { mutableStateOf(base.description) }
    var activationMode by remember { mutableStateOf(base.activationMode) }
    var readOnlyOnly by remember { mutableStateOf(base.readOnlyOnly) }
    var builtins by remember { mutableStateOf(base.builtinTools) }
    var mcps by remember { mutableStateOf(base.mcpServers) }
    var excluded by remember { mutableStateOf(base.excludedTools.joinToString(",")) }
    var search by remember { mutableStateOf("") }
    var expanded by remember { mutableStateOf(false) }
    var selectedCustomToolIds by remember { mutableStateOf(base.customToolIds.toSet()) }

    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(if (base.id.isEmpty()) R.string.custom_tools_new_toolset else R.string.toolset_ui_edit)) },
        text = {
            Column(modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                FormField(name, { name = it }, R.string.custom_tools_field_name, singleLine = true)
                FormField(description, { description = it }, R.string.custom_tools_field_description, maxLines = 3)
                FieldLabel(R.string.custom_tools_field_activation_mode)
                ScrollableRow {
                    ChoiceChip(activationMode == "on_demand", stringResource(R.string.custom_tools_mode_on_demand)) { activationMode = "on_demand" }
                    ChoiceChip(activationMode == "always_active", stringResource(R.string.custom_tools_mode_always_active)) { activationMode = "always_active" }
                }
                SwitchRow(R.string.custom_tools_field_read_only_only, readOnlyOnly) { readOnlyOnly = it }
                TextButton(onClick = { expanded = !expanded }) {
                    Text(stringResource(R.string.custom_tools_toolset_counts, builtins.size, selectedCustomToolIds.size, mcps.size) + if (expanded) "  ▴" else "  ▾")
                }
                if (expanded) {
                    FormField(search, { search = it }, R.string.toolset_ui_search, singleLine = true)
                    val locale = androidx.compose.ui.platform.LocalConfiguration.current.locales[0]
                    listOf(false, true).forEach { server ->
                        val selected = if (server) mcps else builtins
                        ((if (server) serverOptions else builtinOptions) + selected).distinct().sorted().forEach { id ->
                            val label = if (server) "MCP · $id" else com.nola.ui.components.BuiltinToolNames.label(id, null, locale) ?: id
                            if (id.contains(search, true) || label.contains(search, true)) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Checkbox(id in selected, { checked ->
                                        val updated = if (checked) selected + id else selected - id
                                        if (server) mcps = updated else builtins = updated
                                    })
                                    Text(label)
                                }
                            }
                        }
                    }
                    FormField(excluded, { excluded = it }, R.string.toolset_ui_excluded)
                }
                if (availableCustomTools.isNotEmpty()) {
                    FieldLabel(R.string.custom_tools_section_title)
                    ScrollableRow {
                        availableCustomTools.forEach { tool ->
                            val selected = tool.id in selectedCustomToolIds
                            ChoiceChip(selected, tool.displayName.ifBlank { tool.name }) {
                                selectedCustomToolIds = if (selected) selectedCustomToolIds - tool.id else selectedCustomToolIds + tool.id
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            DialogPrimaryButton(R.string.common_save, enabled = !isBusy && name.trim().isNotEmpty()) {
                onCreate(
                    base.copy(
                        excludedTools = excluded.split(",").map { it.trim() }.filter { it.isNotEmpty() }.distinct(),
                        name = name.trim(), description = description.trim(), builtinPreset = false,
                        builtinTools = builtins, mcpServers = mcps, customToolIds = selectedCustomToolIds.toList(),
                        activationMode = activationMode, readOnlyOnly = readOnlyOnly,
                    )
                )
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun ImportToolsetDialog(isBusy: Boolean, onDismiss: () -> Unit, onImport: (String) -> Unit) {
    var bundleJson by rememberSaveable { mutableStateOf("") }
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.custom_tools_import_json)) },
        text = {
            Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(stringResource(R.string.custom_tools_import_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                FormField(bundleJson, { bundleJson = it }, R.string.custom_tools_field_bundle_json, minLines = 5, maxLines = 10)
            }
        },
        confirmButton = {
            DialogPrimaryButton(R.string.custom_tools_import_action, enabled = !isBusy && bundleJson.trim().isNotEmpty()) { onImport(bundleJson) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun CreateCustomToolDialog(isBusy: Boolean, onDismiss: () -> Unit, onCreate: (CustomToolDef, String?) -> Unit) {
    var toolName by rememberSaveable { mutableStateOf("") }
    var displayName by rememberSaveable { mutableStateOf("") }
    var description by rememberSaveable { mutableStateOf("") }
    var driverKind by rememberSaveable { mutableStateOf(DriverKindOption.HTTP) }
    var readOnly by rememberSaveable { mutableStateOf(true) }
    var paramsSchemaText by rememberSaveable { mutableStateOf("""{"type":"object","properties":{},"required":[]}""") }
    var secret by rememberSaveable { mutableStateOf("") }
    var httpMethod by rememberSaveable { mutableStateOf("GET") }
    var httpUrlTemplate by rememberSaveable { mutableStateOf("") }
    var httpBodyTemplate by rememberSaveable { mutableStateOf("") }
    var httpAuthHeader by rememberSaveable { mutableStateOf("") }
    var httpAuthPrefix by rememberSaveable { mutableStateOf("Bearer ") }
    var shellCommandTemplate by rememberSaveable { mutableStateOf("") }
    var quickJsScript by rememberSaveable { mutableStateOf("") }
    var sqliteDbPath by rememberSaveable { mutableStateOf("") }
    var sqliteQueryTemplate by rememberSaveable { mutableStateOf("") }
    var sqliteParamOrderCsv by rememberSaveable { mutableStateOf("") }
    var localError by remember { mutableStateOf<String?>(null) }

    val canSubmit = !isBusy && toolName.trim().isNotEmpty() && when (driverKind) {
        DriverKindOption.HTTP -> httpUrlTemplate.trim().isNotEmpty()
        DriverKindOption.SHELL -> shellCommandTemplate.trim().isNotEmpty()
        DriverKindOption.QUICK_JS -> quickJsScript.trim().isNotEmpty()
        DriverKindOption.SQLITE -> sqliteDbPath.trim().isNotEmpty() && sqliteQueryTemplate.trim().isNotEmpty()
    }

    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.custom_tools_new_tool)) },
        text = {
            Column(modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                FormField(toolName, { toolName = it; localError = null }, R.string.custom_tools_field_tool_id, placeholder = "weather_lookup", singleLine = true)
                FormField(displayName, { displayName = it }, R.string.custom_tools_field_display_name, singleLine = true)
                FormField(description, { description = it }, R.string.custom_tools_field_description, maxLines = 3)
                FieldLabel(R.string.custom_tools_field_driver)
                ScrollableRow {
                    DriverKindOption.entries.forEach { option ->
                        ChoiceChip(driverKind == option, stringResource(option.labelRes)) { driverKind = option }
                    }
                }
                when (driverKind) {
                    DriverKindOption.HTTP -> {
                        ScrollableRow(spacing = 6.dp) {
                            HTTP_METHODS.forEach { method -> ChoiceChip(httpMethod == method, method) { httpMethod = method } }
                        }
                        FormField(httpUrlTemplate, { httpUrlTemplate = it }, R.string.custom_tools_field_url_template, placeholder = "https://api.example.com/items/{{id}}", singleLine = true)
                        FormField(httpBodyTemplate, { httpBodyTemplate = it }, R.string.custom_tools_field_body_template, maxLines = 4)
                        FormField(httpAuthHeader, { httpAuthHeader = it }, R.string.custom_tools_field_auth_header, placeholder = "Authorization", singleLine = true)
                        FormField(httpAuthPrefix, { httpAuthPrefix = it }, R.string.custom_tools_field_auth_prefix, singleLine = true)
                    }
                    DriverKindOption.SHELL -> FormField(shellCommandTemplate, { shellCommandTemplate = it }, R.string.custom_tools_field_command_template, placeholder = "echo {{message}}", minLines = 2, maxLines = 5)
                    DriverKindOption.QUICK_JS -> FormField(quickJsScript, { quickJsScript = it }, R.string.custom_tools_field_script, placeholder = "({ sum: (args.a || 0) + (args.b || 0) })", minLines = 3, maxLines = 8)
                    DriverKindOption.SQLITE -> {
                        FormField(sqliteDbPath, { sqliteDbPath = it }, R.string.custom_tools_field_db_path, singleLine = true)
                        FormField(sqliteQueryTemplate, { sqliteQueryTemplate = it }, R.string.custom_tools_field_query_template, placeholder = "SELECT * FROM items WHERE id = ?", minLines = 2, maxLines = 5)
                        FormField(sqliteParamOrderCsv, { sqliteParamOrderCsv = it }, R.string.custom_tools_field_param_order, placeholder = "id", singleLine = true)
                    }
                }
                FormField(paramsSchemaText, { paramsSchemaText = it; localError = null }, R.string.custom_tools_field_parameters_schema, minLines = 2, maxLines = 5)
                FormField(secret, { secret = it }, R.string.custom_tools_field_vault_secret, singleLine = true, visualTransformation = PasswordVisualTransformation())
                SwitchRow(R.string.custom_tools_badge_read_only, readOnly) { readOnly = it }
                localError?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            val invalidJsonSchemaMessage = stringResource(R.string.custom_tools_invalid_json_schema)
            DialogPrimaryButton(R.string.common_save, enabled = canSubmit) {
                val schema = if (paramsSchemaText.isBlank()) defaultCustomToolParametersSchema() else {
                    runCatching { NolaJson.Lenient.parseToJsonElement(paramsSchemaText.trim()) }.getOrElse { err ->
                        localError = err.localizedMessage ?: invalidJsonSchemaMessage
                        return@DialogPrimaryButton
                    }
                }
                val driver: CustomToolDriver = when (driverKind) {
                    DriverKindOption.HTTP -> CustomToolDriver.Http(
                        method = httpMethod, urlTemplate = httpUrlTemplate.trim(),
                        bodyTemplate = httpBodyTemplate.trim().takeIf { it.isNotEmpty() },
                        authHeader = httpAuthHeader.trim().takeIf { it.isNotEmpty() },
                        authPrefix = httpAuthPrefix,
                    )
                    DriverKindOption.SHELL -> CustomToolDriver.Shell(shellCommandTemplate.trim())
                    DriverKindOption.QUICK_JS -> CustomToolDriver.QuickJs(quickJsScript)
                    DriverKindOption.SQLITE -> CustomToolDriver.Sqlite(
                        dbPath = sqliteDbPath.trim(), queryTemplate = sqliteQueryTemplate.trim(),
                        paramOrder = sqliteParamOrderCsv.split(",").map { it.trim() }.filter { it.isNotEmpty() },
                    )
                }
                onCreate(
                    CustomToolDef(toolName.trim(), displayName.trim(), description.trim(), parametersSchema = schema, driver = driver, readOnly = readOnly),
                    secret.takeIf { it.isNotBlank() },
                )
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun TestCustomToolDialog(
    tool: CustomToolDef, isTesting: Boolean, result: CustomToolTestResult?, onDismiss: () -> Unit, onRunTest: (String) -> Unit,
) {
    var argsJson by rememberSaveable(tool.id) { mutableStateOf("{}") }
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.custom_tools_test_dialog_title, tool.displayName.ifBlank { tool.name })) },
        text = {
            Column(modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                FormField(argsJson, { argsJson = it }, R.string.custom_tools_test_args_label, minLines = 3, maxLines = 6)
                if (isTesting) {
                    Box(modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(modifier = Modifier.size(22.dp), strokeWidth = 2.dp)
                    }
                }
                result?.let { res ->
                    val ok = res.ok && !res.isError
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(14.dp),
                        color = if (ok) MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f) else MaterialTheme.colorScheme.errorContainer,
                        border = BorderStroke(1.dp, NolaColors.glassBorder),
                    ) {
                        Column(modifier = Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(
                                stringResource(if (ok) R.string.custom_tools_test_status_ok else R.string.custom_tools_test_status_error),
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = if (ok) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
                            )
                            if (res.display.isNotBlank()) Text(res.display, style = MaterialTheme.typography.bodySmall)
                            if (res.formattedOutput.isNotBlank()) Text(res.formattedOutput, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace)
                        }
                    }
                }
            }
        },
        confirmButton = { DialogPrimaryButton(R.string.custom_tools_run_test, enabled = !isTesting) { onRunTest(argsJson) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_done)) } },
    )
}

@Composable
private fun ScrollableRow(spacing: Dp = 8.dp, content: @Composable RowScope.() -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(spacing),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

@Composable
private fun ChoiceChip(selected: Boolean, label: String, onClick: () -> Unit) {
    FilterChip(
        selected = selected, onClick = onClick, shape = CircleShape,
        colors = nolaChoiceChipColors(), border = nolaChoiceChipBorder(selected = selected),
        label = { Text(label) },
    )
}

@Composable
private fun SectionHeader(@StringRes titleRes: Int, @StringRes subtitleRes: Int) {
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(titleRes), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        Text(stringResource(subtitleRes), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun PanelCard(content: @Composable ColumnScope.() -> Unit) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surface,
        tonalElevation = 0.dp,
        border = BorderStroke(1.dp, NolaColors.glassBorder),
    ) {
        Column(modifier = Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }
}

@Composable
private fun PrimaryPillButton(@StringRes labelRes: Int, enabled: Boolean, onClick: () -> Unit) {
    Button(
        onClick = onClick, enabled = enabled, shape = CircleShape,
        colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(), elevation = nolaFlatButtonElevation(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Icon(Icons.Filled.Add, contentDescription = null, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(6.dp))
        Text(stringResource(labelRes))
    }
}

@Composable
private fun DialogPrimaryButton(@StringRes labelRes: Int, enabled: Boolean, onClick: () -> Unit) {
    Button(
        enabled = enabled, shape = NolaDialogTokens.buttonShape,
        colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(), elevation = nolaFlatButtonElevation(),
        onClick = onClick,
    ) { Text(stringResource(labelRes)) }
}

@Composable
private fun DeleteConfirmDialog(@StringRes titleRes: Int, targetName: String, onDismiss: () -> Unit, onConfirm: () -> Unit) {
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(titleRes)) },
        text = { Text(stringResource(R.string.custom_tools_delete_confirm_message, targetName)) },
        confirmButton = {
            Button(
                shape = NolaDialogTokens.buttonShape, colors = nolaDestructiveButtonColors(),
                border = nolaDestructiveButtonBorder(), elevation = nolaFlatButtonElevation(),
                modifier = Modifier.heightIn(min = 44.dp), onClick = onConfirm,
            ) { Text(stringResource(R.string.common_delete)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun FieldLabel(@StringRes labelRes: Int) {
    Text(stringResource(labelRes), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun FormField(
    value: String,
    onValueChange: (String) -> Unit,
    @StringRes labelRes: Int,
    placeholder: String? = null,
    singleLine: Boolean = false,
    minLines: Int = 1,
    maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE,
    visualTransformation: VisualTransformation = VisualTransformation.None,
) {
    OutlinedTextField(
        value = value, onValueChange = onValueChange,
        label = { Text(stringResource(labelRes)) },
        placeholder = placeholder?.let { p -> { Text(p) } },
        singleLine = singleLine, minLines = minLines, maxLines = maxLines,
        visualTransformation = visualTransformation,
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun SwitchRow(@StringRes labelRes: Int, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
        Text(stringResource(labelRes), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        NolaSwitch(checked = checked, onCheckedChange = onCheckedChange)
    }
}

@Composable
private fun StatusPill(text: String) {
    Surface(shape = CircleShape, color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Text(text, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp), maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}
