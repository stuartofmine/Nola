package com.nola.ui.screen.notifications

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.core.NolaJson
import com.nola.data.local.AndroidApplicationRuntime
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.CancellationException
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
    val hasLoaded: Boolean = false,
    val isSaving: Boolean = false,
    val hasError: Boolean = false,
)

internal object NotificationCenterSwrCache {
    @Volatile
    var snapshot: NotificationCenterUiState? = null

    fun store(state: NotificationCenterUiState) {
        snapshot = state.copy(
            isLoading = false,
            hasLoaded = true,
            isSaving = false,
            hasError = false,
        )
    }
}

@HiltViewModel
class NotificationCenterViewModel @Inject constructor(
    private val runtime: AndroidApplicationRuntime,
) : ViewModel() {

    private val json = NolaJson.Default
    private val _uiState = MutableStateFlow(NotificationCenterSwrCache.snapshot ?: NotificationCenterUiState())
    val uiState: StateFlow<NotificationCenterUiState> = _uiState.asStateFlow()
    private var patchGeneration = 0L

    init {
        loadPreferences()
    }

    /** A save in progress already returns the latest preferences. */
    fun follow() { if (!_uiState.value.isSaving) loadPreferences() }

    fun loadPreferences() {
        val generation = patchGeneration
        viewModelScope.launch {
            _uiState.update { it.copy(isLoading = !it.hasLoaded, hasError = it.hasError && it.hasLoaded) }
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
                // A save that began since then brings a newer answer.
                if (generation != patchGeneration) return@launch
                _uiState.update { it.copy(prefs = decoded, isLoading = false, hasLoaded = true) }
                NotificationCenterSwrCache.store(_uiState.value)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                // What was read before is still right. The next change reads again.
                _uiState.update { it.copy(isLoading = false, hasError = it.hasError || !it.hasLoaded) }
            }
        }
    }

    fun patchPreferences(patch: JsonObject) {
        val generation = ++patchGeneration
        viewModelScope.launch {
            _uiState.update { it.copy(isSaving = true, hasError = false) }
            try {
                val res = withContext(Dispatchers.IO) {
                    runtime.execute(
                        buildJsonObject {
                            put("type", "notifications_preferences_patch")
                            put("patch", patch)
                        }
                    )
                }
                if (generation != patchGeneration) return@launch
                val prefsEl = res.jsonObject["preferences"]
                val decoded = if (prefsEl != null) {
                    json.decodeFromJsonElement<CoreNotificationPrefs>(prefsEl)
                } else {
                    _uiState.value.prefs
                }
                _uiState.update { it.copy(prefs = decoded, isSaving = false, hasLoaded = true, hasError = false) }
                NotificationCenterSwrCache.store(_uiState.value)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                if (generation == patchGeneration) {
                    _uiState.update { it.copy(isSaving = false, hasError = true) }
                }
            }
        }
    }
}
