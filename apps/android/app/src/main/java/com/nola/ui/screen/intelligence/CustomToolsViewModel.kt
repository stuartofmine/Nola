package com.nola.ui.screen.intelligence

import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.core.NolaJson
import com.nola.data.local.CustomToolDef
import com.nola.data.local.CustomToolTestResult
import com.nola.data.local.CustomToolsRepository
import com.nola.data.local.ToolsetDef
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import javax.inject.Inject
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject

data class CustomToolsUiState(
    val builtins: List<String> = emptyList(),
    val servers: List<String> = emptyList(),
    val toolsets: List<ToolsetDef> = emptyList(),
    val customTools: List<CustomToolDef> = emptyList(),
    val isLoading: Boolean = true,
    val hasLoaded: Boolean = false,
    val isBusy: Boolean = false,
    val isTesting: Boolean = false,
    val testResult: CustomToolTestResult? = null,
    val errorMessage: String? = null,
    val statusMessage: String? = null,
)

internal object CustomToolsSwrCache {
    @Volatile
    var snapshot: CustomToolsUiState? = null

    fun store(state: CustomToolsUiState) {
        snapshot = state.copy(
            isLoading = false,
            hasLoaded = true,
            isBusy = false,
            isTesting = false,
            testResult = null,
            errorMessage = null,
            statusMessage = null,
        )
    }
}

@HiltViewModel
class CustomToolsViewModel @Inject constructor(
    private val repository: CustomToolsRepository,
    @ApplicationContext private val context: Context,
) : ViewModel() {
    private val _uiState = MutableStateFlow(CustomToolsSwrCache.snapshot ?: CustomToolsUiState())
    val uiState = _uiState.asStateFlow()

    private var readFailed = false
    private var changedWhileBusy = false

    init {
        refresh()
        viewModelScope.launch {
            uiState.map { it.isBusy }.distinctUntilChanged().collect { busy -> if (!busy && changedWhileBusy) follow() }
        }
    }

    fun refresh() {
        _uiState.update { it.copy(errorMessage = null) }
        load()
    }

    /** Show what Core holds now. What became of the person's last action stays on the page. */
    fun follow() {
        changedWhileBusy = _uiState.value.isBusy
        if (!changedWhileBusy) load()
    }

    private fun load() {
        viewModelScope.launch {
            _uiState.update { it.copy(isLoading = !it.hasLoaded) }
            try {
                val (directory, tools) = withContext(Dispatchers.IO) {
                    repository.directory() to repository.listCustomTools()
                }
                _uiState.update {
                    it.copy(
                        toolsets = directory.sets, builtins = directory.builtins, servers = directory.servers,
                        customTools = tools,
                        isLoading = false,
                        hasLoaded = true,
                        errorMessage = it.errorMessage.takeUnless { readFailed },
                    )
                }
                readFailed = false
                CustomToolsSwrCache.store(_uiState.value)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                readFailed = true
                _uiState.update {
                    it.copy(
                        isLoading = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_load),
                    )
                }
            }
        }
    }

    fun createToolset(toolset: ToolsetDef, onSuccess: () -> Unit) {
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, errorMessage = null) }
            try {
                withContext(Dispatchers.IO) {
                    if (toolset.id.isBlank()) repository.createToolset(toolset) else repository.updateToolset(toolset.id, toolset)
                }
                val toolsets = withContext(Dispatchers.IO) { repository.listToolsets() }
                _uiState.update {
                    it.copy(
                        toolsets = toolsets,
                        isBusy = false,
                        statusMessage = if (toolset.id.isBlank()) context.getString(R.string.custom_tools_toolset_created) else null,
                    )
                }
                onSuccess()
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_save),
                    )
                }
            }
        }
    }

    fun deleteToolset(id: String) {
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, errorMessage = null) }
            try {
                withContext(Dispatchers.IO) {
                    repository.deleteToolset(id)
                }
                val toolsets = withContext(Dispatchers.IO) { repository.listToolsets() }
                _uiState.update {
                    it.copy(
                        toolsets = toolsets,
                        isBusy = false,
                        statusMessage = context.getString(R.string.custom_tools_toolset_deleted),
                    )
                }
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_delete),
                    )
                }
            }
        }
    }

    fun exportToolset(id: String, onExported: (String) -> Unit) {
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, errorMessage = null) }
            try {
                val json = withContext(Dispatchers.IO) {
                    repository.exportToolsetJson(id)
                }
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        statusMessage = context.getString(R.string.custom_tools_export_copied),
                    )
                }
                onExported(json)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_export),
                    )
                }
            }
        }
    }

    fun importToolset(bundleJson: String, onSuccess: () -> Unit) {
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, errorMessage = null) }
            try {
                withContext(Dispatchers.IO) {
                    repository.importToolsetJson(bundleJson)
                }
                val (toolsets, tools) = withContext(Dispatchers.IO) {
                    repository.listToolsets() to repository.listCustomTools()
                }
                _uiState.update {
                    it.copy(
                        toolsets = toolsets,
                        customTools = tools,
                        isBusy = false,
                        statusMessage = context.getString(R.string.custom_tools_import_success),
                    )
                }
                CustomToolsSwrCache.store(_uiState.value)
                onSuccess()
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_import),
                    )
                }
            }
        }
    }

    fun createCustomTool(tool: CustomToolDef, secret: String?, onSuccess: () -> Unit) {
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, errorMessage = null) }
            try {
                withContext(Dispatchers.IO) {
                    if (tool.id.isBlank()) {
                        repository.createCustomTool(tool, secret?.takeIf { it.isNotBlank() })
                    } else {
                        repository.updateCustomTool(tool.id, tool, secret?.takeIf { it.isNotBlank() })
                    }
                }
                val tools = withContext(Dispatchers.IO) { repository.listCustomTools() }
                _uiState.update {
                    it.copy(
                        customTools = tools,
                        isBusy = false,
                        statusMessage = context.getString(R.string.custom_tools_tool_created),
                    )
                }
                CustomToolsSwrCache.store(_uiState.value)
                onSuccess()
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_save),
                    )
                }
            }
        }
    }

    fun toggleCustomToolEnabled(tool: CustomToolDef, enabled: Boolean) {
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, errorMessage = null) }
            try {
                withContext(Dispatchers.IO) {
                    repository.updateCustomTool(tool.id, tool.copy(enabled = enabled))
                }
                val tools = withContext(Dispatchers.IO) { repository.listCustomTools() }
                _uiState.update {
                    it.copy(
                        customTools = tools,
                        isBusy = false,
                    )
                }
                CustomToolsSwrCache.store(_uiState.value)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_save),
                    )
                }
            }
        }
    }

    fun deleteCustomTool(id: String) {
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, errorMessage = null) }
            try {
                withContext(Dispatchers.IO) {
                    repository.deleteCustomTool(id)
                }
                val (toolsets, tools) = withContext(Dispatchers.IO) {
                    repository.listToolsets() to repository.listCustomTools()
                }
                _uiState.update {
                    it.copy(
                        toolsets = toolsets,
                        customTools = tools,
                        isBusy = false,
                        statusMessage = context.getString(R.string.custom_tools_tool_deleted),
                    )
                }
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_delete),
                    )
                }
            }
        }
    }

    fun testCustomTool(id: String, argumentsJson: String) {
        viewModelScope.launch {
            _uiState.update { it.copy(isTesting = true, testResult = null, errorMessage = null) }
            try {
                val parsedArgs: JsonObject = if (argumentsJson.isBlank()) {
                    JsonObject(emptyMap())
                } else {
                    NolaJson.Lenient.parseToJsonElement(argumentsJson.trim()).jsonObject
                }
                val result = withContext(Dispatchers.IO) {
                    repository.testCustomTool(id, parsedArgs)
                }
                _uiState.update {
                    it.copy(
                        isTesting = false,
                        testResult = result,
                    )
                }
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                _uiState.update {
                    it.copy(
                        isTesting = false,
                        errorMessage = error.localizedMessage ?: context.getString(R.string.custom_tools_error_test),
                    )
                }
            }
        }
    }

    fun clearTestResult() {
        _uiState.update { it.copy(testResult = null, isTesting = false) }
    }

    fun clearError() {
        _uiState.update { it.copy(errorMessage = null) }
    }

    fun clearStatus() {
        _uiState.update { it.copy(statusMessage = null) }
    }
}
