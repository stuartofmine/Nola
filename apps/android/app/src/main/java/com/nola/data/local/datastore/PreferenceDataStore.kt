package com.nola.data.local.datastore

import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import com.nola.data.remote.api.normalizeWebHostBaseUrl
import com.nola.data.remote.api.normalizeCertificateSha256
import com.nola.data.remote.api.isAllowedWebHostTransport
import com.nola.data.local.security.SecureTokenStore
import com.nola.core.AndroidAgentPermissionMode
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import javax.inject.Inject
import javax.inject.Singleton

enum class AppearancePreference(val wireValue: String) { System("system"), Light("light"), Dark("dark") }
enum class ReadingFontPreference(val wireValue: String) { System("system"), Serif("serif"), Mono("mono") }
enum class FontScalePreference(val raw: String, val multiplier: Float) {
    Small("small", 0.90f),
    Standard("standard", 1.00f),
    Large("large", 1.12f),
    ExtraLarge("xlarge", 1.25f),
}

internal val Context.preferenceDataStore: DataStore<Preferences> by preferencesDataStore(
    name = "nola_preferences"
)

@Singleton
class PreferenceDataStore @Inject constructor(
    @ApplicationContext private val context: Context,
    private val secureTokenStore: SecureTokenStore
) {
    companion object {
        private val hostConfigurationMutex = Mutex()
        private val KEY_APPEARANCE = stringPreferencesKey("appearance")
        private val KEY_READING_FONT = stringPreferencesKey("nola_reading_font")
        private val KEY_UI_FONT = stringPreferencesKey("nola_ui_font")
        private val KEY_FONT_SCALE = stringPreferencesKey("nola_font_scale")
        private val KEY_HAS_COMPLETED_ONBOARDING = booleanPreferencesKey("has_completed_onboarding")
        private val KEY_ONBOARDING_RUNTIME_CHOICE = stringPreferencesKey("onboarding_runtime_choice")
        private val KEY_ONBOARDING_PLANNED_SOURCES = stringPreferencesKey("onboarding_planned_sources")
        private val KEY_BACKEND_BASE_URL = stringPreferencesKey("backend_base_url")
        private val KEY_WEB_HOST_BASE_URL = stringPreferencesKey("web_host_base_url")
        private val KEY_WEB_HOST_ID = stringPreferencesKey("web_host_id")
        private val KEY_WEB_HOST_CERTIFICATE_SHA256 = stringPreferencesKey("web_host_certificate_sha256")
        private val KEY_WEB_HOST_ROSTER = stringPreferencesKey("web_host_roster")
        private val KEY_ACTIVE_WEB_HOST_ID = stringPreferencesKey("active_web_host_id")
        private val KEY_DEFAULT_MODEL_SELECTION = stringPreferencesKey("default_model_selection")
        private val KEY_CLIENT_UUID = stringPreferencesKey("client_uuid")
        private val KEY_AGENT_MODE_ENABLED = booleanPreferencesKey("agent_mode_enabled")
        private val KEY_AGENT_PERMISSION_PROFILE = stringPreferencesKey("agent_permission_profile")
        private val KEY_HYBRID_DEVICE_TOOLS_ENABLED = booleanPreferencesKey("hybrid_device_tools_enabled")
        private val KEY_HYBRID_DEVICE_CAPABILITIES = stringSetPreferencesKey("hybrid_device_capabilities")

        private val KEY_ARCHIVED_CONVERSATION_IDS = stringSetPreferencesKey("archived_conversation_ids")
    }

    val appearance: Flow<AppearancePreference> = context.preferenceDataStore.data.map { preferences ->
        AppearancePreference.entries.firstOrNull { it.wireValue == preferences[KEY_APPEARANCE] } ?: AppearancePreference.System
    }

    suspend fun setAppearance(value: AppearancePreference) {
        context.preferenceDataStore.edit { it[KEY_APPEARANCE] = value.wireValue }
    }

    val readingFont: Flow<ReadingFontPreference> = context.preferenceDataStore.data.map { preferences ->
        ReadingFontPreference.entries.firstOrNull { it.wireValue == preferences[KEY_READING_FONT] } ?: ReadingFontPreference.System
    }

    suspend fun setReadingFont(value: ReadingFontPreference) {
        context.preferenceDataStore.edit { it[KEY_READING_FONT] = value.wireValue }
    }

    val uiFont: Flow<ReadingFontPreference> = context.preferenceDataStore.data.map { preferences ->
        ReadingFontPreference.entries.firstOrNull { it.wireValue == preferences[KEY_UI_FONT] } ?: ReadingFontPreference.System
    }

    suspend fun setUiFont(value: ReadingFontPreference) {
        context.preferenceDataStore.edit { it[KEY_UI_FONT] = value.wireValue }
    }

    val fontScale: Flow<FontScalePreference> = context.preferenceDataStore.data.map { preferences ->
        FontScalePreference.entries.firstOrNull { it.raw == preferences[KEY_FONT_SCALE] } ?: FontScalePreference.Standard
    }

    suspend fun setFontScale(value: FontScalePreference) {
        context.preferenceDataStore.edit { it[KEY_FONT_SCALE] = value.raw }
    }

    suspend fun saveDefaultModelSelection(model: com.nola.domain.model.ModelInfo) {
        context.preferenceDataStore.edit { preferences ->
            val value = kotlinx.serialization.json.buildJsonObject {
                put("source", kotlinx.serialization.json.JsonPrimitive(model.source.name))
                put("selection_id", kotlinx.serialization.json.JsonPrimitive(model.selectionId))
                if (model.source == com.nola.domain.model.ModelInfo.ModelSource.WebHost) {
                    val id = requireNotNull(preferences[KEY_WEB_HOST_ID]?.takeIf { it.isNotBlank() })
                    val url = requireNotNull(preferences[KEY_WEB_HOST_BASE_URL]?.takeIf { it.isNotBlank() })
                    put("host_id", kotlinx.serialization.json.JsonPrimitive(id))
                    put("url", kotlinx.serialization.json.JsonPrimitive(url))
                    put("pin", kotlinx.serialization.json.JsonPrimitive(preferences[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty()))
                }
            }
            preferences[KEY_DEFAULT_MODEL_SELECTION] = value.toString()
        }
    }

    suspend fun clearDefaultModelSelection() {
        context.preferenceDataStore.edit { it.remove(KEY_DEFAULT_MODEL_SELECTION) }
    }

    suspend fun defaultModelSelection(models: List<com.nola.domain.model.ModelInfo>): com.nola.domain.model.ModelInfo? {
        val snapshot = context.preferenceDataStore.data.first()
        val raw = snapshot[KEY_DEFAULT_MODEL_SELECTION] ?: return null
        val value = runCatching {
            kotlinx.serialization.json.Json.parseToJsonElement(raw) as? kotlinx.serialization.json.JsonObject
        }.getOrNull() ?: return null
        fun text(key: String) = (value[key] as? kotlinx.serialization.json.JsonPrimitive)
            ?.takeUnless { it is kotlinx.serialization.json.JsonNull }
            ?.content
        val model = models.singleOrNull { it.source.name == text("source") && it.selectionId == text("selection_id") } ?: return null
        if (model.source == com.nola.domain.model.ModelInfo.ModelSource.WebHost &&
            (text("host_id").isNullOrBlank() || text("host_id") != snapshot[KEY_WEB_HOST_ID] ||
                text("url") != snapshot[KEY_WEB_HOST_BASE_URL] || text("pin") != snapshot[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty())) return null
        return model
    }

    val hasCompletedOnboarding: Flow<Boolean> = context.preferenceDataStore.data.map {
        it[KEY_HAS_COMPLETED_ONBOARDING] ?: false
    }

    val backendBaseUrl: Flow<String> = context.preferenceDataStore.data.map {
        it[KEY_BACKEND_BASE_URL] ?: ""
    }

    val backendAccessToken: Flow<String> = context.preferenceDataStore.data.map {
        secureTokenStore.readBackendAccessToken() ?: ""
    }

    val webHostBaseUrl: Flow<String> = context.preferenceDataStore.data.map {
        it[KEY_WEB_HOST_BASE_URL] ?: ""
    }

    val webHostToken: Flow<String> = context.preferenceDataStore.data.map {
        secureTokenStore.readWebHostToken() ?: ""
    }

    val webHostIdentity: Flow<String> = context.preferenceDataStore.data.map {
        it[KEY_WEB_HOST_ID] ?: ""
    }

    val webHostCertificateSha256: Flow<String> = context.preferenceDataStore.data.map {
        it[KEY_WEB_HOST_CERTIFICATE_SHA256] ?: ""
    }

    val clientUuid: Flow<String> = context.preferenceDataStore.data.map {
        it[KEY_CLIENT_UUID] ?: ""
    }

    val isAgentModeEnabled: Flow<Boolean> = context.preferenceDataStore.data.map {
        it[KEY_AGENT_MODE_ENABLED] ?: false
    }

    val agentPermissionMode: Flow<AndroidAgentPermissionMode> = context.preferenceDataStore.data.map {
        AndroidAgentPermissionMode.fromWireValue(it[KEY_AGENT_PERMISSION_PROFILE])
    }

    internal data class HostDeviceGrants(val identity: String, val enabled: Boolean, val capabilities: Set<String>)

    internal val hostDeviceGrants: Flow<HostDeviceGrants> = context.preferenceDataStore.data.map { preferences ->
        HostDeviceGrants(preferences[KEY_WEB_HOST_ID].orEmpty(), preferences[KEY_HYBRID_DEVICE_TOOLS_ENABLED] ?: false,
            preferences[KEY_HYBRID_DEVICE_CAPABILITIES].orEmpty())
    }.distinctUntilChanged()

    val hybridDeviceToolsEnabled: Flow<Boolean> = context.preferenceDataStore.data.map {
        it[KEY_HYBRID_DEVICE_TOOLS_ENABLED] ?: false
    }

    val hybridDeviceCapabilities: Flow<Set<String>> = context.preferenceDataStore.data.map {
        it[KEY_HYBRID_DEVICE_CAPABILITIES] ?: emptySet()
    }

    val archivedConversationIds: Flow<Set<String>> = context.preferenceDataStore.data.map {
        it[KEY_ARCHIVED_CONVERSATION_IDS] ?: emptySet()
    }.distinctUntilChanged()

    suspend fun setOnboardingCompleted() {
        context.preferenceDataStore.edit { it[KEY_HAS_COMPLETED_ONBOARDING] = true }
    }

    suspend fun completeOnboarding(runtimeChoice: String, selectedSources: Set<String>) {
        context.preferenceDataStore.edit {
            it[KEY_ONBOARDING_RUNTIME_CHOICE] = runtimeChoice
            it[KEY_ONBOARDING_PLANNED_SOURCES] = selectedSources.sorted().joinToString(",")
            it[KEY_HAS_COMPLETED_ONBOARDING] = true
        }
    }

    internal class WebHostConfiguration(val address: String, val identity: String, val pin: String, val token: String)
    internal suspend fun pairedWebHost(): WebHostConfiguration? = webHostConfiguration()?.takeIf { it.identity.isNotBlank() }

    private suspend fun readAndMigrateRosterLocked(): WebHostRosterState {
        val snapshot = context.preferenceDataStore.data.first()
        val rawRoster = snapshot[KEY_WEB_HOST_ROSTER]
        val existingHosts = decodeWebHostRoster(rawRoster)
        val activeId = snapshot[KEY_ACTIVE_WEB_HOST_ID]?.takeIf { it.isNotBlank() }
        if (rawRoster != null) {
            return WebHostRosterState(hosts = existingHosts, activeHostId = activeId)
        }
        val legacyAddress = snapshot[KEY_WEB_HOST_BASE_URL].orEmpty()
        val legacyIdentity = snapshot[KEY_WEB_HOST_ID].orEmpty()
        val legacyPin = snapshot[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty()
        val legacyToken = secureTokenStore.readWebHostToken().orEmpty()
        val migrated = if (legacyAddress.isNotBlank() && legacyToken.isNotBlank()) {
            migrateLegacyWebHostProfile(
                address = legacyAddress,
                identity = legacyIdentity,
                pin = legacyPin,
            )
        } else null
        if (migrated == null) {
            return WebHostRosterState(hosts = emptyList(), activeHostId = null)
        }
        secureTokenStore.saveWebHostTokenForHost(migrated.id, legacyToken)
        val state = WebHostRosterState(hosts = listOf(migrated), activeHostId = migrated.id)
        context.preferenceDataStore.edit {
            it[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(state.hosts)
            it[KEY_ACTIVE_WEB_HOST_ID] = migrated.id
        }
        return state
    }

    private fun applyActiveHostToLegacyKeys(
        preferences: androidx.datastore.preferences.core.MutablePreferences,
        host: SavedWebHostProfile?,
    ) {
        if (host == null) {
            preferences.remove(KEY_ACTIVE_WEB_HOST_ID)
            preferences.remove(KEY_WEB_HOST_BASE_URL)
            preferences.remove(KEY_WEB_HOST_ID)
            preferences.remove(KEY_WEB_HOST_CERTIFICATE_SHA256)
            return
        }
        preferences[KEY_ACTIVE_WEB_HOST_ID] = host.id
        preferences[KEY_WEB_HOST_BASE_URL] = host.address
        if (host.identity.isNotBlank()) {
            preferences[KEY_WEB_HOST_ID] = host.identity
        } else {
            preferences.remove(KEY_WEB_HOST_ID)
        }
        if (host.pin.isNotBlank()) {
            preferences[KEY_WEB_HOST_CERTIFICATE_SHA256] = host.pin
        } else {
            preferences.remove(KEY_WEB_HOST_CERTIFICATE_SHA256)
        }
    }

    internal suspend fun webHostConfiguration(): WebHostConfiguration? = hostConfigurationMutex.withLock {
        val state = readAndMigrateRosterLocked()
        val active = state.activeHost
        if (active != null) {
            val token = secureTokenStore.readWebHostTokenForHost(active.id)
                ?: secureTokenStore.readWebHostToken()
                ?: ""
            if (active.address.isNotBlank() && token.isNotBlank()) {
                return@withLock WebHostConfiguration(active.address, active.identity, active.pin, token)
            }
        }
        val snapshot = context.preferenceDataStore.data.first()
        val address = snapshot[KEY_WEB_HOST_BASE_URL].orEmpty()
        val identity = snapshot[KEY_WEB_HOST_ID].orEmpty()
        val token = secureTokenStore.readWebHostToken().orEmpty()
        if (address.isBlank() || token.isBlank()) null
        else WebHostConfiguration(address, identity, snapshot[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty(), token)
    }

    suspend fun listSavedWebHosts(): List<SavedWebHostProfile> = hostConfigurationMutex.withLock {
        readAndMigrateRosterLocked().hosts
    }

    suspend fun activeWebHostProfileId(): String? = hostConfigurationMutex.withLock {
        readAndMigrateRosterLocked().activeHostId
    }

    internal suspend fun selectActiveWebHost(id: String): WebHostConfiguration? = hostConfigurationMutex.withLock {
        val current = readAndMigrateRosterLocked()
        val target = current.hosts.firstOrNull { it.id == id } ?: return@withLock null
        val token = secureTokenStore.readWebHostTokenForHost(target.id)
            ?: (if (current.activeHostId == target.id) secureTokenStore.readWebHostToken() else null)
            ?: return@withLock null
        check(secureTokenStore.saveWebHostToken(token)) {
            "Unable to activate Web Host token in Android Keystore"
        }
        val nextState = selectWebHostInRoster(current, target.id)
        context.preferenceDataStore.edit { prefs ->
            prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(nextState.hosts)
            if (prefs[KEY_WEB_HOST_BASE_URL] != target.address || prefs[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty() != target.pin) {
                clearHostGrantsAndDefault(prefs)
            }
            applyActiveHostToLegacyKeys(prefs, nextState.activeHost)
        }
        WebHostConfiguration(target.address, target.identity, target.pin, token)
    }

    suspend fun removeWebHost(id: String) {
        hostConfigurationMutex.withLock {
            val current = readAndMigrateRosterLocked()
            val wasActive = current.activeHostId == id
            val nextState = removeWebHostFromRoster(current, id)
            secureTokenStore.deleteWebHostTokenForHost(id)
            context.preferenceDataStore.edit { prefs ->
                prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(nextState.hosts)
                if (wasActive) {
                    applyActiveHostToLegacyKeys(prefs, null)
                    clearHostGrantsAndDefault(prefs)
                }
            }
            if (wasActive) {
                secureTokenStore.deleteWebHostToken()
            }
        }
    }

    suspend fun renameWebHost(id: String, name: String): SavedWebHostProfile? = hostConfigurationMutex.withLock {
        val current = readAndMigrateRosterLocked()
        val (nextState, renamed) = renameWebHostInRoster(current, id, name)
        if (renamed == null) return@withLock null
        context.preferenceDataStore.edit { prefs ->
            prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(nextState.hosts)
        }
        renamed
    }

    internal suspend fun savedWebHostConfiguration(id: String): WebHostConfiguration? = hostConfigurationMutex.withLock {
        val current = readAndMigrateRosterLocked()
        val target = current.hosts.firstOrNull { it.id == id } ?: return@withLock null
        val token = secureTokenStore.readWebHostTokenForHost(target.id)
            ?: (if (current.activeHostId == target.id) secureTokenStore.readWebHostToken() else null)
            ?: return@withLock null
        WebHostConfiguration(target.address, target.identity, target.pin, token)
    }

    suspend fun updateWebHostMetadata(
        id: String,
        workspaceRoot: String? = null,
        modelNames: List<String>? = null,
        lastConnectedAtMs: Long? = null,
        lastLatencyMs: Int? = null,
        lastTransportTag: String? = null,
    ) {
        hostConfigurationMutex.withLock {
            val current = readAndMigrateRosterLocked()
            var changed = false
            val updated = current.hosts.map { host ->
                if (host.id != id) host
                else {
                    val next = host.copy(
                        lastWorkspaceRoot = workspaceRoot ?: host.lastWorkspaceRoot,
                        lastModelNames = modelNames ?: host.lastModelNames,
                        lastConnectedAtMs = lastConnectedAtMs ?: host.lastConnectedAtMs,
                        lastLatencyMs = lastLatencyMs ?: host.lastLatencyMs,
                        lastTransportTag = lastTransportTag ?: host.lastTransportTag,
                    )
                    if (next != host) changed = true
                    next
                }
            }
            if (!changed) return@withLock
            context.preferenceDataStore.edit { prefs ->
                prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(updated)
            }
        }
    }

    suspend fun saveWebHostConfig(baseUrl: String, token: String, certificateSha256: String = "", verifiedHostId: String? = null) {
        hostConfigurationMutex.withLock {
            val normalized = normalizeWebHostBaseUrl(baseUrl)
            val normalizedToken = token.trim()
            val normalizedCertificate = normalizeCertificateSha256(certificateSha256)
                ?: throw IllegalArgumentException("Invalid SHA-256 certificate fingerprint")
            require(normalizedToken.isNotEmpty()) { "Web Host token is required" }
            require(isAllowedWebHostTransport(normalized)) {
                "Public Web Host addresses require HTTPS"
            }
            require(normalizedCertificate.isEmpty() || normalized.startsWith("https://", ignoreCase = true)) {
                "Certificate pinning requires HTTPS"
            }
            require(verifiedHostId == null || (verifiedHostId.length in 16..128 && verifiedHostId.all { it.isLetterOrDigit() || it == '-' || it == '_' })) {
                "Invalid verified Web Host identity"
            }
            val currentRoster = readAndMigrateRosterLocked()
            var previousToken: String? = null
            var tokenWritten = false
            var savedHostId: String? = null
            try { context.preferenceDataStore.edit {
                if (verifiedHostId != null && it[KEY_WEB_HOST_BASE_URL] == normalized) {
                    val existing = it[KEY_WEB_HOST_ID].orEmpty()
                    check(existing.isEmpty() || existing == verifiedHostId) { "Web Host identity changed before saving" }
                }
                previousToken = secureTokenStore.readWebHostToken()
                check(secureTokenStore.saveWebHostToken(normalizedToken)) { "Unable to store Web Host token in Android Keystore" }
                tokenWritten = true
                if (it[KEY_WEB_HOST_BASE_URL] != normalized || it[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty() != normalizedCertificate) {
                    clearHostGrantsAndDefault(it)
                }
                if (it[KEY_WEB_HOST_BASE_URL] != normalized) it.remove(KEY_WEB_HOST_ID)
                it[KEY_WEB_HOST_BASE_URL] = normalized
                if (verifiedHostId != null) it[KEY_WEB_HOST_ID] = verifiedHostId
                if (normalizedCertificate.isEmpty()) {
                    it.remove(KEY_WEB_HOST_CERTIFICATE_SHA256)
                } else {
                    it[KEY_WEB_HOST_CERTIFICATE_SHA256] = normalizedCertificate
                }
                val identity = verifiedHostId ?: it[KEY_WEB_HOST_ID].orEmpty()
                val profile = SavedWebHostProfile(
                    id = canonicalWebHostProfileId(identity, normalized),
                    identity = identity,
                    displayName = defaultWebHostDisplayName(normalized),
                    address = normalized,
                    pin = normalizedCertificate,
                    lastConnectedAtMs = System.currentTimeMillis(),
                )
                val (nextRoster, savedProfile) = upsertWebHostInRoster(currentRoster, profile, makeActive = true)
                savedHostId = savedProfile.id
                it[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(nextRoster.hosts)
                it[KEY_ACTIVE_WEB_HOST_ID] = savedProfile.id
            }
            savedHostId?.let { hostId ->
                secureTokenStore.saveWebHostTokenForHost(hostId, normalizedToken)
            }
            } catch (error: Exception) {
                if (tokenWritten) {
                    val previous = previousToken
                    if (previous == null) secureTokenStore.deleteWebHostToken()
                    else check(secureTokenStore.saveWebHostToken(previous)) { "Unable to restore the previous Web Host credential" }
                }
                throw error
            }
        }
    }

    suspend fun trustWebHostIdentity(baseUrl: String, hostId: String): Boolean {
        val normalizedUrl = normalizeWebHostBaseUrl(baseUrl)
        val identity = hostId.trim()
        if (identity.length !in 16..128 || identity.any { !it.isLetterOrDigit() && it != '-' && it != '_' }) {
            return false
        }
        return hostConfigurationMutex.withLock {
            var trusted = false
            val currentRoster = readAndMigrateRosterLocked()
            context.preferenceDataStore.edit { preferences ->
                if (preferences[KEY_WEB_HOST_BASE_URL] != normalizedUrl) return@edit
                val existing = preferences[KEY_WEB_HOST_ID].orEmpty()
                trusted = existing.isEmpty() || existing == identity
                if (trusted && existing.isEmpty()) {
                    preferences[KEY_WEB_HOST_ID] = identity
                    val updatedHosts = currentRoster.hosts.map { host ->
                        if (host.address.equals(normalizedUrl, ignoreCase = true) && host.identity.isBlank()) {
                            host.copy(identity = identity)
                        } else host
                    }
                    preferences[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(updatedHosts)
                }
            }
            trusted
        }
    }

    private fun clearHostGrantsAndDefault(preferences: androidx.datastore.preferences.core.MutablePreferences) {
        preferences.remove(KEY_HYBRID_DEVICE_TOOLS_ENABLED)
        preferences.remove(KEY_HYBRID_DEVICE_CAPABILITIES)
        val raw = preferences[KEY_DEFAULT_MODEL_SELECTION] ?: return
        val selection = runCatching { kotlinx.serialization.json.Json.parseToJsonElement(raw) }.getOrNull() as? kotlinx.serialization.json.JsonObject
        if ((selection?.get("source") as? kotlinx.serialization.json.JsonPrimitive)?.content ==
            com.nola.domain.model.ModelInfo.ModelSource.WebHost.name) preferences.remove(KEY_DEFAULT_MODEL_SELECTION)
    }

    suspend fun clearWebHostConfig() {
        hostConfigurationMutex.withLock {
            val currentRoster = readAndMigrateRosterLocked()
            val activeId = currentRoster.activeHostId
            val nextRoster = if (activeId != null) removeWebHostFromRoster(currentRoster, activeId) else currentRoster
            if (activeId != null) {
                secureTokenStore.deleteWebHostTokenForHost(activeId)
            }
            context.preferenceDataStore.edit {
                it[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(nextRoster.hosts)
                applyActiveHostToLegacyKeys(it, null)
                clearHostGrantsAndDefault(it)
            }
            secureTokenStore.deleteWebHostToken()
        }
    }

    suspend fun setAgentModeEnabled(enabled: Boolean) {
        context.preferenceDataStore.edit { it[KEY_AGENT_MODE_ENABLED] = enabled }
    }

    suspend fun setAgentPermissionMode(mode: AndroidAgentPermissionMode) {
        context.preferenceDataStore.edit { it[KEY_AGENT_PERMISSION_PROFILE] = mode.wireValue }
    }

    suspend fun setHybridDeviceToolsEnabled(enabled: Boolean) {
        context.preferenceDataStore.edit { it[KEY_HYBRID_DEVICE_TOOLS_ENABLED] = enabled }
    }

    suspend fun setHybridDeviceCapability(capability: String, enabled: Boolean) {
        context.preferenceDataStore.edit { preferences ->
            val capabilities = preferences[KEY_HYBRID_DEVICE_CAPABILITIES]?.toMutableSet() ?: mutableSetOf()
            if (enabled) capabilities += capability else capabilities -= capability
            preferences[KEY_HYBRID_DEVICE_CAPABILITIES] = capabilities
        }
    }

    suspend fun toggleConversationArchived(conversationId: String) {
        context.preferenceDataStore.edit { preferences ->
            val archived = preferences[KEY_ARCHIVED_CONVERSATION_IDS]?.toMutableSet() ?: mutableSetOf()
            if (!archived.remove(conversationId)) archived += conversationId
            preferences[KEY_ARCHIVED_CONVERSATION_IDS] = archived
        }
    }

    suspend fun removeConversationOrganization(conversationId: String) {
        context.preferenceDataStore.edit { preferences ->
            val archived = preferences[KEY_ARCHIVED_CONVERSATION_IDS]?.toMutableSet()
            if (archived != null && archived.remove(conversationId)) {
                preferences[KEY_ARCHIVED_CONVERSATION_IDS] = archived
            }
        }
    }

    suspend fun getOrCreateClientUuid(): String {
        val existing = clientUuid.first()
        if (existing.isNotBlank()) return existing

        val generated = java.util.UUID.randomUUID().toString()
        context.preferenceDataStore.edit { prefs ->
            prefs[KEY_CLIENT_UUID] = prefs[KEY_CLIENT_UUID] ?: generated
        }
        return clientUuid.first().ifBlank { generated }
    }

    suspend fun clearAll() {
        secureTokenStore.clearAll()
        context.preferenceDataStore.edit { it.clear() }
    }
}
