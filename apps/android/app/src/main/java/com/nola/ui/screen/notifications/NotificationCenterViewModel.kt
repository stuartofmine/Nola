package com.nola.ui.screen.notifications

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.core.NolaJson
import com.nola.data.local.AndroidApplicationRuntime
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import javax.inject.Inject

@Serializable
data class CoreTierPrefs(
    val critical: Boolean = true,
    val actionable: Boolean = true,
    val digest: Boolean = false,
)

@Serializable
data class CoreQuietHoursPrefs(
    val enabled: Boolean = false,
    val start_hour: Int = 22,
    val end_hour: Int = 8,
    val allow_critical: Boolean = true,
)

@Serializable
data class CoreNotificationPrefs(
    val enabled: Boolean = true,
    val tiers: CoreTierPrefs = CoreTierPrefs(),
    val sound_for_critical: Boolean = true,
    val long_task_threshold_secs: Int = 15,
    val cooldown_secs: Int = 60,
    val max_alerts_per_minute: Int = 2,
    val quiet_hours: CoreQuietHoursPrefs = CoreQuietHoursPrefs(),
)

data class NotificationCenterUiState(
    val prefs: CoreNotificationPrefs = CoreNotificationPrefs(),
    val isLoading: Boolean = true,
    val isSaving: Boolean = false,
    val hasError: Boolean = false,
)

@HiltViewModel
class NotificationCenterViewModel @Inject constructor(
    private val runtime: AndroidApplicationRuntime,
) : ViewModel() {

    private val json = NolaJson.Default
    private val _uiState = MutableStateFlow(NotificationCenterUiState())
    val uiState: StateFlow<NotificationCenterUiState> = _uiState.asStateFlow()

    init {
        loadPreferences()
    }

    fun loadPreferences() {
        viewModelScope.launch {
            _uiState.update { it.copy(isLoading = true, hasError = false) }
            try {
                val res = withContext(Dispatchers.IO) {
                    runtime.executeQuery(buildJsonObject { put("type", "notifications_preferences_get") })
                }
                val prefsEl = res.jsonObject["preferences"]
                val decoded = if (prefsEl != null) {
                    json.decodeFromJsonElement<CoreNotificationPrefs>(prefsEl)
                } else {
                    CoreNotificationPrefs()
                }
                _uiState.update { it.copy(prefs = decoded, isLoading = false, hasError = false) }
            } catch (_: Exception) {
                _uiState.update { it.copy(isLoading = false, hasError = true) }
            }
        }
    }

    fun patchPreferences(patch: JsonObject) {
        viewModelScope.launch {
            _uiState.update { it.copy(isSaving = true, hasError = false) }
            try {
                val res = withContext(Dispatchers.IO) {
                    runtime.executeQuery(
                        buildJsonObject {
                            put("type", "notifications_preferences_patch")
                            put("patch", patch)
                        }
                    )
                }
                val prefsEl = res.jsonObject["preferences"]
                val decoded = if (prefsEl != null) {
                    json.decodeFromJsonElement<CoreNotificationPrefs>(prefsEl)
                } else {
                    _uiState.value.prefs
                }
                _uiState.update { it.copy(prefs = decoded, isSaving = false, hasError = false) }
            } catch (_: Exception) {
                _uiState.update { it.copy(isSaving = false, hasError = true) }
            }
        }
    }
}
