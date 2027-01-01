package com.nola.data.local.datastore

import android.content.Context
import com.nola.R
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.*
import androidx.datastore.preferences.preferencesDataStore
import com.nola.core.AndroidAgentPermissionMode
import com.nola.core.NolaJson
import com.nola.core.str
import com.nola.data.local.security.SecureTokenStore
import com.nola.data.remote.api.isAllowedWebHostTransport
import com.nola.data.remote.api.normalizeCertificateSha256
import com.nola.data.remote.api.normalizeWebHostBaseUrl
import com.nola.domain.model.ModelInfo
import dagger.hilt.android.qualifiers.ApplicationContext
import java.util.UUID
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*

enum class AppearancePreference(val wireValue: String) { System("system"), Light("light"), Dark("dark") }
enum class ReadingFontPreference(val wireValue: String) { System("system"), Serif("serif"), Mono("mono") }
enum class FontScalePreference(val raw: String, val multiplier: Float) {
    Small("small", 0.90f), Standard("standard", 1.00f), Large("large", 1.12f), ExtraLarge("xlarge", 1.25f),
}

internal val Context.preferenceDataStore: DataStore<Preferences> by preferencesDataStore(name = "nola_preferences")

@Singleton
class PreferenceDataStore @Inject constructor(
    @ApplicationContext private val context: Context,
    private val secureTokenStore: SecureTokenStore,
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

    private val store get() = context.preferenceDataStore
    private fun <T> prefFlow(key: Preferences.Key<T>, default: T): Flow<T> = store.data.map { it[key] ?: default }
    private suspend fun <T> setPref(key: Preferences.Key<T>, value: T) { store.edit { it[key] = value } }
    private fun isValidHostIdentity(id: String): Boolean = id.length in 16..128 && id.all { it.isLetterOrDigit() || it == '-' || it == '_' }

    val appearance: Flow<AppearancePreference> = store.data.map { p -> AppearancePreference.entries.firstOrNull { it.wireValue == p[KEY_APPEARANCE] } ?: AppearancePreference.System }
    suspend fun setAppearance(value: AppearancePreference) = setPref(KEY_APPEARANCE, value.wireValue)
    val readingFont: Flow<ReadingFontPreference> = store.data.map { p -> ReadingFontPreference.entries.firstOrNull { it.wireValue == p[KEY_READING_FONT] } ?: ReadingFontPreference.System }
    suspend fun setReadingFont(value: ReadingFontPreference) = setPref(KEY_READING_FONT, value.wireValue)
    val uiFont: Flow<ReadingFontPreference> = store.data.map { p -> ReadingFontPreference.entries.firstOrNull { it.wireValue == p[KEY_UI_FONT] } ?: ReadingFontPreference.System }
    suspend fun setUiFont(value: ReadingFontPreference) = setPref(KEY_UI_FONT, value.wireValue)
    val fontScale: Flow<FontScalePreference> = store.data.map { p -> FontScalePreference.entries.firstOrNull { it.raw == p[KEY_FONT_SCALE] } ?: FontScalePreference.Standard }
    suspend fun setFontScale(value: FontScalePreference) = setPref(KEY_FONT_SCALE, value.raw)

    // A paired computer or a model file on this phone as the default for new
    // chats. Every other default belongs to Core; read both with AppDefaultModel.
    suspend fun saveDeviceDefault(model: ModelInfo) {
        store.edit { prefs -> setDefaultModelSelection(prefs, model) }
    }

    private fun setDefaultModelSelection(prefs: MutablePreferences, model: ModelInfo) {
        prefs[KEY_DEFAULT_MODEL_SELECTION] = buildJsonObject {
            put("source", model.source.name); put("selection_id", model.selectionId)
            if (model.source == ModelInfo.ModelSource.WebHost) {
                put("host_id", requireNotNull(prefs[KEY_WEB_HOST_ID]?.takeIf { it.isNotBlank() }))
                put("url", requireNotNull(prefs[KEY_WEB_HOST_BASE_URL]?.takeIf { it.isNotBlank() }))
                put("pin", prefs[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty())
            }
        }.toString()
    }

    suspend fun clearDeviceDefault() { store.edit { it.remove(KEY_DEFAULT_MODEL_SELECTION) } }
    suspend fun hasDeviceDefault(): Boolean = savedDefault(store.data.first()) != null
    suspend fun deviceDefault(models: List<ModelInfo>): ModelInfo? = deviceDefault(store.data.first(), models)

    /** Earlier versions kept a model profile here too. Returns it once. */
    suspend fun takeSavedProfileDefault(): String? {
        fun saved(p: Preferences) = savedDefault(p)?.takeIf { it.str("source") == ModelInfo.ModelSource.Cloud.name }?.str("selection_id")
        if (saved(store.data.first()) == null) return null
        var id: String? = null
        store.edit { p -> id = saved(p); if (id != null) p.remove(KEY_DEFAULT_MODEL_SELECTION) }
        return id
    }

    private fun savedDefault(p: Preferences): JsonObject? =
        p[KEY_DEFAULT_MODEL_SELECTION]?.let { runCatching { NolaJson.Default.parseToJsonElement(it) as? JsonObject }.getOrNull() }

    private fun deviceDefault(snap: Preferences, models: List<ModelInfo>): ModelInfo? {
        val value = savedDefault(snap) ?: return null
        val model = models.singleOrNull { it.source.name == value.str("source") && it.selectionId == value.str("selection_id") } ?: return null
        if (model.source == ModelInfo.ModelSource.WebHost &&
            (value.str("host_id").isNullOrBlank() || value.str("host_id") != snap[KEY_WEB_HOST_ID] ||
                value.str("url") != snap[KEY_WEB_HOST_BASE_URL] || value.str("pin") != snap[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty())
        ) return null
        return model
    }

    val hasCompletedOnboarding: Flow<Boolean> = prefFlow(KEY_HAS_COMPLETED_ONBOARDING, false)
    val backendBaseUrl: Flow<String> = prefFlow(KEY_BACKEND_BASE_URL, "")
    val backendAccessToken: Flow<String> = store.data.map { secureTokenStore.readBackendAccessToken() ?: "" }
    val webHostBaseUrl: Flow<String> = prefFlow(KEY_WEB_HOST_BASE_URL, "")
    val webHostToken: Flow<String> = store.data.map { secureTokenStore.readWebHostToken() ?: "" }
    val webHostIdentity: Flow<String> = prefFlow(KEY_WEB_HOST_ID, "")
    internal data class ComputerPairing(
        val displayName: String?, val defaultForNewChats: Boolean, val namesByHost: Map<String, String>,
    )
    // Pairing survives a model change. A saved pairing alone says nothing
    // about reachability or which model a new chat should use.
    internal val computerPairing: Flow<ComputerPairing> = store.data.map { p ->
        val active = p[KEY_WEB_HOST_ID]?.takeIf(String::isNotBlank)
        val saved = decodeWebHostRoster(p[KEY_WEB_HOST_ROSTER]).filter { it.identity.isNotBlank() }
        val profile = if (active == null) saved.firstOrNull() else saved.firstOrNull { it.identity == active }
        val address = profile?.address ?: p[KEY_WEB_HOST_BASE_URL]?.takeIf { active != null && it.isNotBlank() }
        val name = profile?.computerName ?: address?.let(::defaultWebHostDisplayName)
        val isDefault = active != null && name != null && deviceDefault(
            p, listOf(ModelInfo("web-host", name, ModelInfo.ModelSource.WebHost)),
        ) != null
        val names = saved.associate { it.identity to it.computerName }
        ComputerPairing(name, isDefault, names)
    }.distinctUntilChanged()
    val webHostCertificateSha256: Flow<String> = prefFlow(KEY_WEB_HOST_CERTIFICATE_SHA256, "")
    val clientUuid: Flow<String> = prefFlow(KEY_CLIENT_UUID, "")
    val isAgentModeEnabled: Flow<Boolean> = prefFlow(KEY_AGENT_MODE_ENABLED, false)

    internal data class HostDeviceGrants(val identity: String, val enabled: Boolean, val capabilities: Set<String>)
    internal val hostDeviceGrants: Flow<HostDeviceGrants> = store.data.map { p ->
        HostDeviceGrants(p[KEY_WEB_HOST_ID].orEmpty(), p[KEY_HYBRID_DEVICE_TOOLS_ENABLED] ?: false, p[KEY_HYBRID_DEVICE_CAPABILITIES].orEmpty())
    }.distinctUntilChanged()

    val hybridDeviceToolsEnabled: Flow<Boolean> = prefFlow(KEY_HYBRID_DEVICE_TOOLS_ENABLED, false)
    val hybridDeviceCapabilities: Flow<Set<String>> = prefFlow(KEY_HYBRID_DEVICE_CAPABILITIES, emptySet())

    suspend fun setOnboardingCompleted() = setPref(KEY_HAS_COMPLETED_ONBOARDING, true)
    suspend fun completeOnboarding(runtimeChoice: String, selectedSources: Set<String>) {
        store.edit {
            it[KEY_ONBOARDING_RUNTIME_CHOICE] = runtimeChoice
            it[KEY_ONBOARDING_PLANNED_SOURCES] = selectedSources.sorted().joinToString(",")
            it[KEY_HAS_COMPLETED_ONBOARDING] = true
        }
    }

    internal class WebHostConfiguration(val address: String, val identity: String, val pin: String, val token: String)
    internal suspend fun pairedWebHost(): WebHostConfiguration? = webHostConfiguration()?.takeIf { it.identity.isNotBlank() }

    private suspend fun readAndMigrateRosterLocked(): WebHostRosterState {
        val snap = store.data.first()
        val rawRoster = snap[KEY_WEB_HOST_ROSTER]
        val activeId = snap[KEY_ACTIVE_WEB_HOST_ID]?.takeIf { it.isNotBlank() }
        if (rawRoster != null) return WebHostRosterState(decodeWebHostRoster(rawRoster), activeId)
        val legacyAddr = snap[KEY_WEB_HOST_BASE_URL].orEmpty(); val legacyTok = secureTokenStore.readWebHostToken().orEmpty()
        val migrated = if (legacyAddr.isNotBlank() && legacyTok.isNotBlank()) {
            migrateLegacyWebHostProfile(legacyAddr, snap[KEY_WEB_HOST_ID].orEmpty(), snap[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty())
        } else null
        if (migrated == null) return WebHostRosterState(emptyList(), null)
        secureTokenStore.saveWebHostTokenForHost(migrated.id, legacyTok)
        return WebHostRosterState(listOf(migrated), migrated.id).also { s ->
            store.edit { it[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(s.hosts); it[KEY_ACTIVE_WEB_HOST_ID] = migrated.id }
        }
    }

    private fun applyActiveHostToLegacyKeys(prefs: MutablePreferences, host: SavedWebHostProfile?) {
        if (host?.identity != prefs[KEY_WEB_HOST_ID]) clearHostGrants(prefs)
        if (host == null) {
            prefs.remove(KEY_ACTIVE_WEB_HOST_ID); prefs.remove(KEY_WEB_HOST_BASE_URL); prefs.remove(KEY_WEB_HOST_ID); prefs.remove(KEY_WEB_HOST_CERTIFICATE_SHA256)
            return
        }
        prefs[KEY_ACTIVE_WEB_HOST_ID] = host.id; prefs[KEY_WEB_HOST_BASE_URL] = host.address
        if (host.identity.isNotBlank()) prefs[KEY_WEB_HOST_ID] = host.identity else prefs.remove(KEY_WEB_HOST_ID)
        if (host.pin.isNotBlank()) prefs[KEY_WEB_HOST_CERTIFICATE_SHA256] = host.pin else prefs.remove(KEY_WEB_HOST_CERTIFICATE_SHA256)
    }

    private fun resolveHostToken(state: WebHostRosterState, hostId: String): String? =
        secureTokenStore.readWebHostTokenForHost(hostId) ?: if (state.activeHostId == hostId) secureTokenStore.readWebHostToken() else null

    internal suspend fun webHostConfiguration(): WebHostConfiguration? = webHostSnapshot().second

    // Read the roster and credentials under one lock. This keeps a concurrent
    // switch from pairing one computer's display name with another's probe.
    internal suspend fun webHostSnapshot(): Pair<WebHostRosterState, WebHostConfiguration?> = withContext(Dispatchers.IO) {
        hostConfigurationMutex.withLock {
            val roster = readAndMigrateRosterLocked()
            roster to activeConfigurationLocked(roster)
        }
    }

    private suspend fun activeConfigurationLocked(roster: WebHostRosterState): WebHostConfiguration? {
        roster.activeHost?.let { active ->
            val token = resolveHostToken(roster, active.id)
            if (active.address.isNotBlank() && !token.isNullOrBlank()) {
                return WebHostConfiguration(active.address, active.identity, active.pin, token)
            }
        }
        val snap = store.data.first()
        val addr = snap[KEY_WEB_HOST_BASE_URL].orEmpty()
        val tok = secureTokenStore.readWebHostToken().orEmpty()
        return if (addr.isBlank() || tok.isBlank()) null else WebHostConfiguration(
            addr, snap[KEY_WEB_HOST_ID].orEmpty(), snap[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty(), tok,
        )
    }

    suspend fun listSavedWebHosts(): List<SavedWebHostProfile> = hostConfigurationMutex.withLock { readAndMigrateRosterLocked().hosts }
    suspend fun activeWebHostProfileId(): String? = hostConfigurationMutex.withLock { readAndMigrateRosterLocked().activeHostId }

    internal suspend fun selectActiveWebHost(id: String): WebHostConfiguration? = hostConfigurationMutex.withLock {
        val current = readAndMigrateRosterLocked()
        val target = current.hosts.firstOrNull { it.id == id } ?: return@withLock null
        val token = resolveHostToken(current, target.id) ?: return@withLock null
        check(secureTokenStore.saveWebHostToken(token)) { "Unable to activate Web Host token in Android Keystore" }
        val next = selectWebHostInRoster(current, target.id)
        store.edit { prefs ->
            prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(next.hosts)
            if (prefs[KEY_WEB_HOST_BASE_URL] != target.address || prefs[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty() != target.pin) clearHostGrantsAndDefault(prefs)
            applyActiveHostToLegacyKeys(prefs, next.activeHost)
        }
        WebHostConfiguration(target.address, target.identity, target.pin, token)
    }

    private fun retiredOrigins(current: WebHostRosterState, next: WebHostRosterState): Set<String> {
        val previous = current.hosts.mapTo(mutableSetOf()) { it.address.trim().lowercase() }
        previous += secureTokenStore.savedRelayOrigins()
        return previous - next.hosts.map { it.address.trim().lowercase() }.toSet()
    }

    internal suspend fun removeWebHost(
        confirmed: SavedWebHostProfile, requireActive: Boolean, onRemoved: suspend (String) -> Unit,
    ): Boolean = hostConfigurationMutex.withLock {
        val current = readAndMigrateRosterLocked()
        val host = current.hosts.single { it.id == confirmed.id }
        val wasActive = current.activeHostId == host.id
        check(!requireActive || wasActive)
        check(host.identity == confirmed.identity && host.address == confirmed.address && host.pin == confirmed.pin)
        val next = removeWebHostFromRoster(current, host.id)
        val retired = retiredOrigins(current, next)
        var restoreCredentials: (() -> Unit)? = null
        try {
            store.edit { prefs ->
                prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(next.hosts)
                if (wasActive) { applyActiveHostToLegacyKeys(prefs, null); clearHostGrantsAndDefault(prefs) }
                restoreCredentials = secureTokenStore.removeHostCredentials(host.id, retired, wasActive)
            }
        } catch (error: Exception) {
            restoreCredentials?.invoke()
            throw error
        }
        for (origin in retired) onRemoved(origin)
        wasActive
    }

    suspend fun renameWebHost(id: String, name: String): SavedWebHostProfile? = hostConfigurationMutex.withLock {
        val (next, renamed) = renameWebHostInRoster(readAndMigrateRosterLocked(), id, name)
        if (renamed == null) return@withLock null
        store.edit { it[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(next.hosts) }
        renamed
    }

    internal suspend fun savedWebHostConfiguration(id: String): WebHostConfiguration? = hostConfigurationMutex.withLock {
        val current = readAndMigrateRosterLocked()
        val target = current.hosts.firstOrNull { it.id == id } ?: return@withLock null
        val token = resolveHostToken(current, target.id) ?: return@withLock null
        WebHostConfiguration(target.address, target.identity, target.pin, token)
    }

    suspend fun updateWebHostMetadata(
        id: String, workspaceRoot: String? = null, modelNames: List<String>? = null,
        lastConnectedAtMs: Long? = null, lastLatencyMs: Int? = null, lastTransportTag: String? = null,
        observedIdentity: String? = null, reportedName: String? = null,
    ) = hostConfigurationMutex.withLock {
        val current = readAndMigrateRosterLocked(); var changed = false
        val updated = current.hosts.map { h ->
            if (h.id != id || (observedIdentity != null && observedIdentity != h.identity)) h else h.copy(
                lastReportedName = computerLabel(reportedName)?.takeIf { !observedIdentity.isNullOrBlank() } ?: h.lastReportedName,
                lastWorkspaceRoot = workspaceRoot ?: h.lastWorkspaceRoot, lastModelNames = modelNames ?: h.lastModelNames,
                lastConnectedAtMs = lastConnectedAtMs ?: h.lastConnectedAtMs, lastLatencyMs = lastLatencyMs ?: h.lastLatencyMs,
                lastTransportTag = lastTransportTag ?: h.lastTransportTag,
            ).also { if (it != h) changed = true }
        }
        if (changed) store.edit { it[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(updated) }
    }

    suspend fun saveWebHostConfig(
        baseUrl: String, token: String, certificateSha256: String = "", verifiedHostId: String? = null,
        relayInvitation: String? = null, selectAsDefault: Boolean = false, reportedName: String? = null,
        onCommitted: suspend (Set<String>) -> Unit = {},
    ) = hostConfigurationMutex.withLock {
        val normalized = normalizeWebHostBaseUrl(baseUrl); val normalizedToken = token.trim()
        val normalizedCert = normalizeCertificateSha256(certificateSha256) ?: throw IllegalArgumentException("Invalid SHA-256 certificate fingerprint")
        require(normalizedToken.isNotEmpty()) { "Web Host token is required" }
        require(isAllowedWebHostTransport(normalized)) { "Public Web Host addresses require HTTPS" }
        require(normalizedCert.isEmpty() || normalized.startsWith("https://", ignoreCase = true)) { "Certificate pinning requires HTTPS" }
        require(verifiedHostId == null || isValidHostIdentity(verifiedHostId)) { "Invalid verified Web Host identity" }
        val currentRoster = readAndMigrateRosterLocked()
        var retired: Set<String> = emptySet()
        var restoreCredentials: (() -> Unit)? = null
        try {
            store.edit { prefs ->
                if (verifiedHostId != null && prefs[KEY_WEB_HOST_BASE_URL] == normalized) {
                    val existing = prefs[KEY_WEB_HOST_ID].orEmpty()
                    check(existing.isEmpty() || existing == verifiedHostId) { "Web Host identity changed before saving" }
                }
                if (prefs[KEY_WEB_HOST_BASE_URL] != normalized || prefs[KEY_WEB_HOST_CERTIFICATE_SHA256].orEmpty() != normalizedCert) clearHostGrantsAndDefault(prefs)
                if (prefs[KEY_WEB_HOST_BASE_URL] != normalized) prefs.remove(KEY_WEB_HOST_ID)
                prefs[KEY_WEB_HOST_BASE_URL] = normalized
                if (verifiedHostId != null) {
                    if (verifiedHostId != prefs[KEY_WEB_HOST_ID]) clearHostGrants(prefs)
                    prefs[KEY_WEB_HOST_ID] = verifiedHostId
                }
                if (normalizedCert.isEmpty()) prefs.remove(KEY_WEB_HOST_CERTIFICATE_SHA256) else prefs[KEY_WEB_HOST_CERTIFICATE_SHA256] = normalizedCert
                val identity = verifiedHostId ?: prefs[KEY_WEB_HOST_ID].orEmpty()
                val profile = SavedWebHostProfile(
                    id = canonicalWebHostProfileId(identity, normalized), identity = identity,
                    displayName = defaultWebHostDisplayName(normalized), address = normalized, pin = normalizedCert,
                    lastReportedName = computerLabel(reportedName)?.takeIf { verifiedHostId != null },
                    lastConnectedAtMs = System.currentTimeMillis(),
                )
                val (nextRoster, savedProfile) = upsertWebHostInRoster(currentRoster, profile, makeActive = true)
                retired = retiredOrigins(currentRoster, nextRoster)
                prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(nextRoster.hosts); prefs[KEY_ACTIVE_WEB_HOST_ID] = savedProfile.id
                if (selectAsDefault) {
                    setDefaultModelSelection(prefs, ModelInfo("web-host", savedProfile.computerName, ModelInfo.ModelSource.WebHost))
                }
                restoreCredentials = secureTokenStore.saveHostCredentials(
                    savedProfile.id, normalizedToken, normalized, relayInvitation, retired,
                )
            }
        } catch (error: Exception) {
            restoreCredentials?.invoke()
            throw error
        }
        // Serialize installation and retirement with the roster, only after durable commit.
        onCommitted(retired)
    }

    suspend fun trustWebHostIdentity(baseUrl: String, hostId: String): Boolean {
        val normalizedUrl = normalizeWebHostBaseUrl(baseUrl); val identity = hostId.trim()
        if (!isValidHostIdentity(identity)) return false
        return hostConfigurationMutex.withLock {
            var trusted = false; val currentRoster = readAndMigrateRosterLocked()
            store.edit { prefs ->
                if (prefs[KEY_WEB_HOST_BASE_URL] != normalizedUrl) return@edit
                val existing = prefs[KEY_WEB_HOST_ID].orEmpty()
                trusted = existing.isEmpty() || existing == identity
                if (trusted && existing.isEmpty()) {
                    clearHostGrants(prefs)
                    prefs[KEY_WEB_HOST_ID] = identity
                    prefs[KEY_WEB_HOST_ROSTER] = encodeWebHostRoster(currentRoster.hosts.map { h ->
                        if (h.address.equals(normalizedUrl, ignoreCase = true) && h.identity.isBlank()) h.copy(identity = identity) else h
                    })
                }
            }
            trusted
        }
    }

    private fun clearHostGrants(prefs: MutablePreferences) {
        prefs.remove(KEY_HYBRID_DEVICE_TOOLS_ENABLED)
        prefs.remove(KEY_HYBRID_DEVICE_CAPABILITIES)
    }

    private fun clearHostGrantsAndDefault(prefs: MutablePreferences) {
        clearHostGrants(prefs)
        if (savedDefault(prefs)?.str("source") == ModelInfo.ModelSource.WebHost.name) prefs.remove(KEY_DEFAULT_MODEL_SELECTION)
    }

    suspend fun setAgentModeEnabled(enabled: Boolean) = setPref(KEY_AGENT_MODE_ENABLED, enabled)
    /** Earlier versions kept a second default for new chats here. Returns it once; Core holds the only one now. */
    suspend fun takeSavedPermissionDefault(): AndroidAgentPermissionMode? {
        val saved = store.data.first()[KEY_AGENT_PERMISSION_PROFILE] ?: return null
        store.edit { it.remove(KEY_AGENT_PERMISSION_PROFILE) }
        return AndroidAgentPermissionMode.entries.firstOrNull { it.wireValue == saved }
    }
    suspend fun setHybridDeviceToolsEnabled(hostId: String, enabled: Boolean) {
        store.edit { p ->
            check(hostId.isNotBlank() && p[KEY_WEB_HOST_ID] == hostId) { context.getString(R.string.chat_error_host_identity_changed) }
            p[KEY_HYBRID_DEVICE_TOOLS_ENABLED] = enabled
        }
    }

    suspend fun setHybridDeviceCapability(hostId: String, capability: String, enabled: Boolean) {
        store.edit { p ->
            check(hostId.isNotBlank() && p[KEY_WEB_HOST_ID] == hostId) { context.getString(R.string.chat_error_host_identity_changed) }
            val caps = p[KEY_HYBRID_DEVICE_CAPABILITIES]?.toMutableSet() ?: mutableSetOf()
            if (enabled) caps += capability else caps -= capability
            p[KEY_HYBRID_DEVICE_CAPABILITIES] = caps
        }
    }

    /** Chats that earlier versions archived on this phone only. Core keeps the archive now. */
    suspend fun localArchive(): Set<String> = store.data.first()[KEY_ARCHIVED_CONVERSATION_IDS].orEmpty()
    suspend fun keepLocalArchive(waiting: Set<String>) {
        store.edit { p -> if (waiting.isEmpty()) p.remove(KEY_ARCHIVED_CONVERSATION_IDS) else p[KEY_ARCHIVED_CONVERSATION_IDS] = waiting }
    }

    suspend fun getOrCreateClientUuid(): String {
        val existing = clientUuid.first()
        if (existing.isNotBlank()) return existing
        val generated = UUID.randomUUID().toString()
        store.edit { it[KEY_CLIENT_UUID] = it[KEY_CLIENT_UUID] ?: generated }
        return clientUuid.first().ifBlank { generated }
    }

    suspend fun clearAll() { secureTokenStore.clearAll(); store.edit { it.clear() } }
}
