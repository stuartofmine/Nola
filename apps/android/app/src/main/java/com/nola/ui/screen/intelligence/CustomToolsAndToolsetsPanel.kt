package com.nola.ui.screen.intelligence

import androidx.annotation.StringRes
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.core.NolaJson
import com.nola.data.local.*
import com.nola.ui.components.*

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
    var editingTool by remember { mutableStateOf<CustomToolDef?>(null) }
    var showCreateToolDialog by rememberSaveable { mutableStateOf(false) }
    var testingTool by remember { mutableStateOf<CustomToolDef?>(null) }
    var pendingDeleteToolset by remember { mutableStateOf<ToolsetDef?>(null) }
    var pendingDeleteTool by remember { mutableStateOf<CustomToolDef?>(null) }

    LaunchedEffect(state.statusMessage) {
        val msg = state.statusMessage ?: return@LaunchedEffect
        onShowMessage(msg); viewModel.clearStatus()
    }

    Column(Modifier.fillMaxWidth().testTag("intelligence.capabilities.tools.panel"), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        ScrollableRow {
            ChoiceChip(subTab == CustomToolsSubTab.TOOLSETS, stringResource(R.string.custom_tools_tab_toolsets_count, state.toolsets.size)) { subTab = CustomToolsSubTab.TOOLSETS }
            ChoiceChip(subTab == CustomToolsSubTab.CUSTOM_TOOLS, stringResource(R.string.custom_tools_tab_tools_count, state.customTools.size)) { subTab = CustomToolsSubTab.CUSTOM_TOOLS }
            Spacer(Modifier.width(4.dp))
            IconButton(onClick = { viewModel.refresh() }, enabled = !state.isLoading && !state.isBusy) {
                if (state.isLoading || state.isBusy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                else Icon(Icons.Filled.Refresh, stringResource(R.string.common_retry))
            }
        }
        state.errorMessage?.let { error ->
            Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp), color = MaterialTheme.colorScheme.errorContainer,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.35f))) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.weight(1f))
                    TextButton(onClick = viewModel::clearError) { Text(stringResource(R.string.common_ok)) }
                }
            }
        }
        when (subTab) {
            CustomToolsSubTab.TOOLSETS -> ToolsetsSection(
                toolsets = state.toolsets, isBusy = state.isBusy,
                onCreate = { original = null; showCreateToolsetDialog = true },
                onEdit = { original = it; showCreateToolsetDialog = true },
                onImport = { showImportDialog = true },
                onExport = { ts -> viewModel.exportToolset(ts.id) { clipboard.setText(AnnotatedString(it)) } },
                onDelete = { pendingDeleteToolset = it },
            )
            CustomToolsSubTab.CUSTOM_TOOLS -> CustomToolsSection(
                tools = state.customTools, isBusy = state.isBusy,
                onCreate = { editingTool = null; viewModel.clearError(); showCreateToolDialog = true },
                onEdit = { editingTool = it; viewModel.clearError(); showCreateToolDialog = true },
                onToggleEnabled = viewModel::toggleCustomToolEnabled,
                onTest = { viewModel.clearTestResult(); testingTool = it }, onDelete = { pendingDeleteTool = it },
            )
        }
    }

    if (showCreateToolsetDialog) CreateToolsetDialog(
        original, state.builtins, state.servers, state.customTools, state.isBusy, state.errorMessage,
        onDismiss = { showCreateToolsetDialog = false; viewModel.clearError() },
        onCreate = { def -> viewModel.createToolset(def) { showCreateToolsetDialog = false } },
    )
    if (showImportDialog) ImportToolsetDialog(state.isBusy, state.errorMessage, { showImportDialog = false; viewModel.clearError() }) { json ->
        viewModel.importToolset(json) { showImportDialog = false }
    }
    if (showCreateToolDialog) CreateCustomToolDialog(editingTool, state.isBusy, state.errorMessage, { showCreateToolDialog = false; editingTool = null; viewModel.clearError() }) { def, secret ->
        viewModel.createCustomTool(def, secret) { showCreateToolDialog = false; editingTool = null }
    }
    testingTool?.let { tool ->
        TestCustomToolDialog(tool, state.isTesting, state.testResult, { testingTool = null; viewModel.clearTestResult() }) {
            viewModel.testCustomTool(tool.id, it)
        }
    }
    pendingDeleteToolset?.let { t ->
        DeleteConfirmDialog(R.string.custom_tools_delete_toolset_title, t.name, { pendingDeleteToolset = null }) {
            viewModel.deleteToolset(t.id); pendingDeleteToolset = null
        }
    }
    pendingDeleteTool?.let { t ->
        DeleteConfirmDialog(R.string.custom_tools_delete_tool_title, t.displayName.ifBlank { t.name }, { pendingDeleteTool = null }) {
            viewModel.deleteCustomTool(t.id); pendingDeleteTool = null
        }
    }
}

@Composable
private fun ToolsetsSection(
    toolsets: List<ToolsetDef>, isBusy: Boolean, onCreate: () -> Unit, onImport: () -> Unit,
    onEdit: (ToolsetDef) -> Unit, onExport: (ToolsetDef) -> Unit, onDelete: (ToolsetDef) -> Unit,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        SectionHeader(R.string.custom_tools_toolsets_title, R.string.custom_tools_toolsets_subtitle)
        ScrollableRow {
            PrimaryPillButton(R.string.custom_tools_new_toolset, !isBusy, onCreate)
            OutlinedButton(onClick = onImport, enabled = !isBusy, shape = CircleShape, contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp)) {
                Icon(Icons.Filled.FileDownload, null, Modifier.size(16.dp)); Spacer(Modifier.width(6.dp)); Text(stringResource(R.string.custom_tools_import_json))
            }
        }
        if (toolsets.isEmpty()) NolaEmptyState(Icons.Filled.Build, stringResource(R.string.custom_tools_toolsets_empty_title), stringResource(R.string.custom_tools_toolsets_empty_message))
        else Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            toolsets.forEach { ts -> ToolsetCard(ts, isBusy, onEdit, { onExport(ts) }, { onDelete(ts) }) }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ToolsetCard(toolset: ToolsetDef, isBusy: Boolean, onEdit: (ToolsetDef) -> Unit, onExport: () -> Unit, onDelete: () -> Unit) {
    PanelCard {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(toolset.localizedTitle(), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            if (toolset.builtinPreset) StatusPill(stringResource(R.string.custom_tools_badge_preset))
        }
        ScrollableRow(spacing = 6.dp) {
            StatusPill(stringResource(if (toolset.activationMode == "always_active") R.string.custom_tools_mode_always_active else R.string.custom_tools_mode_on_demand))
            if (toolset.readOnlyOnly) StatusPill(stringResource(R.string.custom_tools_badge_read_only))
        }
        val displayDesc = if (toolset.builtinPreset) when (toolset.id) {
            "preset_readonly_code_audit" -> stringResource(R.string.custom_tools_preset_preset_readonly_code_audit_desc)
            "preset_fullstack_dev" -> stringResource(R.string.custom_tools_preset_preset_fullstack_dev_desc)
            "preset_research_web" -> stringResource(R.string.custom_tools_preset_preset_research_web_desc)
            else -> toolset.description
        } else toolset.description
        if (displayDesc.isNotBlank()) Text(displayDesc, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(stringResource(R.string.custom_tools_toolset_counts, toolset.builtinTools.size, toolset.customToolIds.size, toolset.mcpServers.size),
            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            if (!toolset.builtinPreset) TextButton(onClick = { onEdit(toolset) }, enabled = !isBusy) { Text(stringResource(R.string.toolset_ui_edit)) }
            val copyName = toolset.localizedTitle() + " · " + stringResource(R.string.toolset_ui_duplicate)
            TextButton(onClick = { onEdit(toolset.copy(id = "", name = copyName, description = displayDesc, builtinPreset = false, createdAtMs = 0, updatedAtMs = 0)) }, enabled = !isBusy) {
                Text(stringResource(R.string.toolset_ui_duplicate))
            }
            TextButton(onClick = onExport, enabled = !isBusy, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                Icon(Icons.Filled.ContentCopy, null, Modifier.size(16.dp)); Spacer(Modifier.width(4.dp)); Text(stringResource(R.string.custom_tools_export_json))
            }
            if (!toolset.builtinPreset) IconButton(onClick = onDelete, enabled = !isBusy, colors = IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.error)) {
                Icon(Icons.Filled.Delete, stringResource(R.string.common_delete), Modifier.size(18.dp))
            }
        }
    }
}

@Composable
private fun CustomToolsSection(
    tools: List<CustomToolDef>, isBusy: Boolean, onCreate: () -> Unit, onEdit: (CustomToolDef) -> Unit,
    onToggleEnabled: (CustomToolDef, Boolean) -> Unit, onTest: (CustomToolDef) -> Unit, onDelete: (CustomToolDef) -> Unit,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        SectionHeader(R.string.custom_tools_section_title, R.string.custom_tools_section_subtitle)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            PrimaryPillButton(R.string.custom_tools_new_tool, !isBusy, onCreate)
        }
        if (tools.isEmpty()) NolaEmptyState(Icons.Filled.Build, stringResource(R.string.custom_tools_empty_title), stringResource(R.string.custom_tools_empty_message))
        else Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            tools.forEach { t -> CustomToolCard(t, isBusy, { onEdit(t) }, { onToggleEnabled(t, it) }, { onTest(t) }, { onDelete(t) }) }
        }
    }
}

@Composable
private fun CustomToolCard(tool: CustomToolDef, isBusy: Boolean, onEdit: () -> Unit, onToggleEnabled: (Boolean) -> Unit, onTest: () -> Unit, onDelete: () -> Unit) {
    val title = tool.displayName.ifBlank { tool.name }
    val driverLabel = stringResource(when (tool.driver) {
        is CustomToolDriver.Http -> R.string.custom_tools_driver_http
        is CustomToolDriver.Shell -> R.string.custom_tools_driver_shell
        is CustomToolDriver.QuickJs -> R.string.custom_tools_driver_quickjs
        is CustomToolDriver.Sqlite -> R.string.custom_tools_driver_sqlite
    })
    PanelCard {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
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
        if (tool.description.isNotBlank()) Text(tool.description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        ScrollableRow {
            TextButton(onClick = onEdit, enabled = !isBusy, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                Text(stringResource(R.string.toolset_ui_edit))
            }
            TextButton(onClick = onTest, enabled = !isBusy, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                Icon(Icons.Filled.PlayArrow, null, Modifier.size(16.dp)); Spacer(Modifier.width(4.dp)); Text(stringResource(R.string.custom_tools_test_action))
            }
            TextButton(onClick = onDelete, enabled = !isBusy, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) {
                Icon(Icons.Filled.Delete, null, Modifier.size(16.dp)); Spacer(Modifier.width(4.dp)); Text(stringResource(R.string.common_delete))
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
    availableCustomTools: List<CustomToolDef>, isBusy: Boolean, errorMessage: String?, onDismiss: () -> Unit, onCreate: (ToolsetDef) -> Unit,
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
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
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
                    val locale = LocalConfiguration.current.locales[0]
                    listOf(false, true).forEach { server ->
                        val selected = if (server) mcps else builtins
                        ((if (server) serverOptions else builtinOptions) + selected).distinct().sorted().forEach { id ->
                            val label = if (server) "MCP · $id" else BuiltinToolNames.label(id, null, locale) ?: id
                            if (id.contains(search, true) || label.contains(search, true)) {
                                val isChecked = id in selected
                                Row(
                                    modifier = Modifier.fillMaxWidth().clickable {
                                        val updated = if (!isChecked) selected + id else selected - id
                                        if (server) mcps = updated else builtins = updated
                                    },
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Checkbox(isChecked, { checked ->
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
                errorMessage?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            DialogPrimaryButton(R.string.common_save, enabled = !isBusy && name.trim().isNotEmpty()) {
                onCreate(base.copy(
                    excludedTools = excluded.split(",").map(String::trim).filter(String::isNotEmpty).distinct(),
                    name = name.trim(), description = description.trim(), builtinPreset = false,
                    builtinTools = builtins, mcpServers = mcps, customToolIds = selectedCustomToolIds.toList(),
                    activationMode = activationMode, readOnlyOnly = readOnlyOnly,
                ))
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun ImportToolsetDialog(isBusy: Boolean, errorMessage: String?, onDismiss: () -> Unit, onImport: (String) -> Unit) {
    var bundleJson by rememberSaveable { mutableStateOf("") }
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.custom_tools_import_json)) },
        text = {
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(stringResource(R.string.custom_tools_import_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                FormField(bundleJson, { bundleJson = it }, R.string.custom_tools_field_bundle_json, minLines = 5, maxLines = 10)
                errorMessage?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = { DialogPrimaryButton(R.string.custom_tools_import_action, enabled = !isBusy && bundleJson.trim().isNotEmpty()) { onImport(bundleJson) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun CreateCustomToolDialog(original: CustomToolDef?, isBusy: Boolean, errorMessage: String?, onDismiss: () -> Unit, onCreate: (CustomToolDef, String?) -> Unit) {
    val initDriver = original?.driver
    var toolName by remember(original?.id) { mutableStateOf(original?.name ?: "") }
    var displayName by remember(original?.id) { mutableStateOf(original?.displayName ?: "") }
    var description by remember(original?.id) { mutableStateOf(original?.description ?: "") }
    var driverKind by remember(original?.id) {
        mutableStateOf(
            when (initDriver) {
                is CustomToolDriver.Shell -> DriverKindOption.SHELL
                is CustomToolDriver.QuickJs -> DriverKindOption.QUICK_JS
                is CustomToolDriver.Sqlite -> DriverKindOption.SQLITE
                else -> DriverKindOption.HTTP
            }
        )
    }
    var readOnly by remember(original?.id) { mutableStateOf(original?.readOnly ?: true) }
    var paramsSchemaText by remember(original?.id) {
        mutableStateOf(original?.parametersSchema?.toString() ?: """{"type":"object","properties":{},"required":[]}""")
    }
    var secret by remember(original?.id) { mutableStateOf("") }
    var httpMethod by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Http)?.method ?: "GET") }
    var httpUrlTemplate by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Http)?.urlTemplate ?: "") }
    var httpBodyTemplate by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Http)?.bodyTemplate ?: "") }
    var httpAuthHeader by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Http)?.authHeader ?: "") }
    var httpAuthPrefix by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Http)?.authPrefix ?: "Bearer ") }
    var shellCommandTemplate by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Shell)?.commandTemplate ?: "") }
    var quickJsScript by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.QuickJs)?.script ?: "") }
    var sqliteDbPath by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Sqlite)?.dbPath ?: "") }
    var sqliteQueryTemplate by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Sqlite)?.queryTemplate ?: "") }
    var sqliteParamOrderCsv by remember(original?.id) { mutableStateOf((initDriver as? CustomToolDriver.Sqlite)?.paramOrder?.joinToString(", ") ?: "") }
    var localError by remember(original?.id) { mutableStateOf<String?>(null) }

    val canSubmit = !isBusy && toolName.trim().isNotEmpty() && when (driverKind) {
        DriverKindOption.HTTP -> httpUrlTemplate.trim().isNotEmpty()
        DriverKindOption.SHELL -> shellCommandTemplate.trim().isNotEmpty()
        DriverKindOption.QUICK_JS -> quickJsScript.trim().isNotEmpty()
        DriverKindOption.SQLITE -> sqliteDbPath.trim().isNotEmpty() && sqliteQueryTemplate.trim().isNotEmpty()
    }

    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(if (original == null) R.string.custom_tools_new_tool else R.string.toolset_ui_edit)) },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                FormField(toolName, { toolName = it; localError = null }, R.string.custom_tools_field_tool_id, placeholder = "weather_lookup", singleLine = true)
                FormField(displayName, { displayName = it }, R.string.custom_tools_field_display_name, singleLine = true)
                FormField(description, { description = it }, R.string.custom_tools_field_description, maxLines = 3)
                FieldLabel(R.string.custom_tools_field_driver)
                ScrollableRow { DriverKindOption.entries.forEach { opt -> ChoiceChip(driverKind == opt, stringResource(opt.labelRes)) { driverKind = opt } } }
                when (driverKind) {
                    DriverKindOption.HTTP -> {
                        ScrollableRow(spacing = 6.dp) { HTTP_METHODS.forEach { m -> ChoiceChip(httpMethod == m, m) { httpMethod = m } } }
                        FormField(httpUrlTemplate, { httpUrlTemplate = it }, R.string.custom_tools_field_url_template, placeholder = "https://api.example.com/items/{{id}}", singleLine = true)
                        FormField(httpBodyTemplate, { httpBodyTemplate = it }, R.string.custom_tools_field_body_template, maxLines = 4)
                        FormField(httpAuthHeader, { httpAuthHeader = it }, R.string.custom_tools_field_auth_header, placeholder = "Authorization", singleLine = true)
                        FormField(httpAuthPrefix, { httpAuthPrefix = it }, R.string.custom_tools_field_auth_prefix, singleLine = true)
                    }
                    DriverKindOption.SHELL -> FormField(shellCommandTemplate, { shellCommandTemplate = it }, R.string.custom_tools_field_command_template, placeholder = "echo {{message}}", minLines = 2, maxLines = 5)
                    DriverKindOption.QUICK_JS -> FormField(quickJsScript, { quickJsScript = it }, R.string.custom_tools_field_script, placeholder = "({ sum: (ARGS.a || 0) + (ARGS.b || 0) })", minLines = 3, maxLines = 8)
                    DriverKindOption.SQLITE -> {
                        FormField(sqliteDbPath, { sqliteDbPath = it }, R.string.custom_tools_field_db_path, singleLine = true)
                        FormField(sqliteQueryTemplate, { sqliteQueryTemplate = it }, R.string.custom_tools_field_query_template, placeholder = "SELECT * FROM items WHERE id = ?", minLines = 2, maxLines = 5)
                        FormField(sqliteParamOrderCsv, { sqliteParamOrderCsv = it }, R.string.custom_tools_field_param_order, placeholder = "id", singleLine = true)
                    }
                }
                FormField(paramsSchemaText, { paramsSchemaText = it; localError = null }, R.string.custom_tools_field_parameters_schema, minLines = 2, maxLines = 5)
                FormField(secret, { secret = it }, R.string.custom_tools_field_vault_secret, singleLine = true, visualTransformation = PasswordVisualTransformation())
                SwitchRow(R.string.custom_tools_badge_read_only, readOnly) { readOnly = it }
                (localError ?: errorMessage)?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            val invalidJsonSchemaMessage = stringResource(R.string.custom_tools_invalid_json_schema)
            DialogPrimaryButton(R.string.common_save, enabled = canSubmit) {
                val schema = if (paramsSchemaText.isBlank()) defaultCustomToolParametersSchema() else {
                    runCatching { NolaJson.Lenient.parseToJsonElement(paramsSchemaText.trim()) }.getOrElse { err ->
                        localError = err.localizedMessage ?: invalidJsonSchemaMessage; return@DialogPrimaryButton
                    }
                }
                val origHttp = original?.driver as? CustomToolDriver.Http
                val origShell = original?.driver as? CustomToolDriver.Shell
                val origJs = original?.driver as? CustomToolDriver.QuickJs
                val origSqlite = original?.driver as? CustomToolDriver.Sqlite
                val driver: CustomToolDriver = when (driverKind) {
                    DriverKindOption.HTTP -> CustomToolDriver.Http(
                        method = httpMethod, urlTemplate = httpUrlTemplate.trim(),
                        headers = origHttp?.headers ?: emptyMap(),
                        bodyTemplate = httpBodyTemplate.trim().takeIf { it.isNotEmpty() },
                        authHeader = httpAuthHeader.trim().takeIf { it.isNotEmpty() }, authPrefix = httpAuthPrefix,
                        timeoutSecs = origHttp?.timeoutSecs ?: 30L,
                    )
                    DriverKindOption.SHELL -> CustomToolDriver.Shell(
                        commandTemplate = shellCommandTemplate.trim(),
                        timeoutSecs = origShell?.timeoutSecs ?: 30L,
                        expectedDurationSecs = origShell?.expectedDurationSecs,
                    )
                    DriverKindOption.QUICK_JS -> CustomToolDriver.QuickJs(
                        script = quickJsScript,
                        timeoutSecs = origJs?.timeoutSecs ?: 5L,
                    )
                    DriverKindOption.SQLITE -> CustomToolDriver.Sqlite(
                        dbPath = sqliteDbPath.trim(), queryTemplate = sqliteQueryTemplate.trim(),
                        paramOrder = sqliteParamOrderCsv.split(",").map(String::trim).filter(String::isNotEmpty),
                        maxRows = origSqlite?.maxRows ?: 100,
                    )
                }
                val nextTool = original?.copy(
                    name = toolName.trim(),
                    displayName = displayName.trim(),
                    description = description.trim(),
                    parametersSchema = schema,
                    driver = driver,
                    readOnly = readOnly,
                ) ?: CustomToolDef(toolName.trim(), displayName.trim(), description.trim(), parametersSchema = schema, driver = driver, readOnly = readOnly)
                onCreate(nextTool, secret.takeIf { it.isNotBlank() })
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun TestCustomToolDialog(tool: CustomToolDef, isTesting: Boolean, result: CustomToolTestResult?, onDismiss: () -> Unit, onRunTest: (String) -> Unit) {
    var argsJson by rememberSaveable(tool.id) { mutableStateOf("{}") }
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.custom_tools_test_dialog_title, tool.displayName.ifBlank { tool.name })) },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                FormField(argsJson, { argsJson = it }, R.string.custom_tools_test_args_label, minLines = 3, maxLines = 6)
                if (isTesting) Box(Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                }
                result?.let { res ->
                    val ok = res.ok && !res.isError
                    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp),
                        color = if (ok) MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f) else MaterialTheme.colorScheme.errorContainer,
                        border = BorderStroke(1.dp, NolaColors.glassBorder)) {
                        Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(stringResource(if (ok) R.string.custom_tools_test_status_ok else R.string.custom_tools_test_status_error),
                                style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
                                color = if (ok) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error)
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
private fun ScrollableRow(spacing: Dp = 8.dp, content: @Composable RowScope.() -> Unit) =
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), Arrangement.spacedBy(spacing), Alignment.CenterVertically, content)

@Composable
private fun ChoiceChip(selected: Boolean, label: String, onClick: () -> Unit) =
    NolaChoiceFilterChip(selected = selected, onClick = onClick, label = { Text(label) })

@Composable
private fun SectionHeader(@StringRes titleRes: Int, @StringRes subtitleRes: Int) = Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
    Text(stringResource(titleRes), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
    Text(stringResource(subtitleRes), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun PanelCard(content: @Composable ColumnScope.() -> Unit) =
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surface, tonalElevation = 0.dp, border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }

@Composable
private fun PrimaryPillButton(@StringRes labelRes: Int, enabled: Boolean, onClick: () -> Unit) = Button(
    onClick = onClick, enabled = enabled, shape = CircleShape, colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(),
    elevation = nolaFlatButtonElevation(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
) { Icon(Icons.Filled.Add, null, Modifier.size(16.dp)); Spacer(Modifier.width(6.dp)); Text(stringResource(labelRes)) }

@Composable
private fun DialogPrimaryButton(@StringRes labelRes: Int, enabled: Boolean, onClick: () -> Unit) =
    NolaActionButton(onClick = onClick, enabled = enabled) { Text(stringResource(labelRes)) }

@Composable
private fun DeleteConfirmDialog(@StringRes titleRes: Int, targetName: String, onDismiss: () -> Unit, onConfirm: () -> Unit) = NolaAlertDialog(
    onDismissRequest = onDismiss, title = { Text(stringResource(titleRes)) },
    text = { Text(stringResource(R.string.custom_tools_delete_confirm_message, targetName)) },
    confirmButton = { NolaActionButton(onClick = onConfirm, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) { Text(stringResource(R.string.common_delete)) } },
    dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
)

@Composable
private fun FieldLabel(@StringRes labelRes: Int) =
    Text(stringResource(labelRes), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)

@Composable
private fun FormField(
    value: String, onValueChange: (String) -> Unit, @StringRes labelRes: Int, placeholder: String? = null,
    singleLine: Boolean = false, minLines: Int = 1, maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE,
    visualTransformation: VisualTransformation = VisualTransformation.None,
) = OutlinedTextField(
    value = value, onValueChange = onValueChange, label = { Text(stringResource(labelRes)) },
    placeholder = placeholder?.let { p -> { Text(p) } }, singleLine = singleLine, minLines = minLines, maxLines = maxLines,
    visualTransformation = visualTransformation, modifier = Modifier.fillMaxWidth(),
)

@Composable
private fun SwitchRow(@StringRes labelRes: Int, checked: Boolean, onCheckedChange: (Boolean) -> Unit) =
    Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
        Text(stringResource(labelRes), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        NolaSwitch(checked = checked, onCheckedChange = onCheckedChange)
    }

@Composable
private fun StatusPill(text: String) =
    Surface(shape = CircleShape, color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f), border = BorderStroke(1.dp, NolaColors.glassBorder)) {
        Text(text, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp), maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
