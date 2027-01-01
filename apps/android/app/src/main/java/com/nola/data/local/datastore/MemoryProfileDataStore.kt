package com.nola.data.local.datastore

import android.content.Context
import com.nola.core.*
import com.nola.data.local.*
import com.nola.data.local.security.SecureTokenStore
import com.nola.domain.model.*
import dagger.hilt.android.qualifiers.ApplicationContext
import java.io.File
import java.util.UUID
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*

private val PROFILE_OWNER = buildJsonObject { put("kind", "profile"); put("profile_id", "local") }

@Singleton
class MemoryProfileDataStore @Inject constructor(
    @ApplicationContext private val context: Context,
    private val secureTokenStore: SecureTokenStore,
    private val applicationRuntime: AndroidApplicationRuntime,
) {
    private val json = NolaJson.Strict
    private val revision = MutableStateFlow(0L)
    private val modelConfiguration = AndroidModelConfiguration(applicationRuntime)

    private fun bumpRevision() { revision.update { it + 1 } }
    // Other modules write the same records, so follow Core as well as this store.
    private val coreChanges = applicationRuntime.changes.of("memory", "models", "data_sources", "capabilities", "settings")
    private fun <T> revisionFlow(block: () -> T): Flow<T> =
        combine(revision, coreChanges) { own, core -> own to core }.map { block() }.distinctUntilChanged().flowOn(Dispatchers.IO)

    fun recallProfileMemories(query: String, limit: Int): List<StructuredMemoryRecord> = applicationRuntime.recallProfileMemories(query, limit)

    companion object {
        private const val MEMORY_ENABLED_SETTING_KEY = "assistant.memory.enabled"
        private const val UPLOADED_DOCUMENTS_SETTING_KEY = "assistant.uploaded_documents"
        private const val RESOURCE_PRINCIPAL_SETTING_KEY = "assistant.resource_principal_id"
        private const val RESPONSE_STYLE_SETTING_KEY = "assistant.response_style"
        private const val CHAT_PREFERENCES_SETTING_KEY = "chat.preferences"
        private const val CURRENT_SETTING_SCHEMA_VERSION = 1
    }

    val profile: Flow<ChatMemoryProfile> = revisionFlow { readProfile() }
    suspend fun contextProfile(blockedKinds: Set<String>): ChatMemoryProfile = withContext(Dispatchers.IO) { readProfile(blockedKinds, emptySet()) }
    fun dataSources(contentIds: Set<String>) = applicationRuntime.listDataSources(contentIds)
    fun dataSourcePresets() = runCatching { applicationRuntime.listDataSourcePresets() }.getOrDefault(emptyList())

    private fun readProfile(blockedKinds: Set<String> = emptySet(), sourceContentIds: Set<String>? = null): ChatMemoryProfile {
        val snap = if ("user_preference" in blockedKinds && "personal_intelligence" in blockedKinds) null else applicationRuntime.memorySnapshot()
        val records = snap?.records.orEmpty()
        return ChatMemoryProfile(
            canonicalMemorySnapshot = snap?.canonical, longTermMemory = memoryLines(records, "long_term"),
            memoryRecords = records, userPreferences = memoryLines(records, "user_preferences"),
            mcpServers = applicationRuntime.listMcpServers(), uploadedSkills = applicationRuntime.listSkills(),
            uploadedDocuments = if ("document" in blockedKinds) emptyList() else productSetting(UPLOADED_DOCUMENTS_SETTING_KEY, emptyList()),
            customDataSources = applicationRuntime.listDataSources(sourceContentIds),
            dataSourceUsageRecords = applicationRuntime.listDataSourceUsage(),
        )
    }

    val agentLlmEndpoint: Flow<String> = revisionFlow { modelConfiguration.load()?.endpoint.orEmpty() }
    val agentLlmApiKey: Flow<String> = revisionFlow {
        runCatching { configuredApiModelProfiles().let { all -> all.firstOrNull { it.selected } ?: all.firstOrNull() }?.let(::readConfiguredProfileApiKey).orEmpty() }.getOrDefault("")
    }
    val agentLlmModel: Flow<String> = revisionFlow { modelConfiguration.load()?.model.orEmpty() }
    fun agentLlmConfiguration(): AndroidModelConfiguration.Snapshot? = modelConfiguration.load()
    fun configuredApiModelProfiles(): List<CanonicalModelProfile> = modelConfiguration.configuredProfiles()
    fun savedApiModelProfiles(): List<CanonicalModelProfile> = modelConfiguration.savedProfiles()

    internal fun chatGptRoute(profile: CanonicalModelProfile, resolved: JsonObject) =
        modelConfiguration.planRoute(profile, resolved)

    suspend fun updateModelExecutionCapabilities(profileId: String, expectedRevision: Long, capabilities: ModelExecutionCapabilities) = withContext(Dispatchers.IO) {
        modelConfiguration.updateExecutionCapabilities(profileId, expectedRevision, capabilities); bumpRevision()
    }

    fun resolveApiProfile(profile: CanonicalModelProfile, parameters: ModelParameters? = null): Pair<JsonObject, String> {
        val command = buildJsonObject {
            put("type", "resolve_remote_model_profile"); put("profile_id", profile.id); put("expected_revision", profile.revision)
            putJsonObject("request") {
                val pref = parameters?.reasoningPreference
                if (pref != null) when (pref) {
                    "automatic" -> put("reasoning_selection", JsonNull)
                    "concise", "balanced", "detailed" -> put("reasoning_tier", pref)
                    else -> putJsonObject("reasoning_selection") { put("kind", "effort"); put("value", pref) }
                } else parameters?.reasoningTier?.let { put("reasoning_tier", it) }
            }
        }
        val response = try {
            applicationRuntime.execute(command).jsonObject
        } catch (error: AndroidApplicationRuntime.RejectedMutation) {
            if (profile.isChatGptPlan && error.code == "model_unavailable") {
                throw IllegalStateException(context.getString(com.nola.R.string.models_chatgpt_unavailable), error)
            }
            throw error
        }
        val ref = response.str("credential_ref")
        val secret = if (ref != null) secureTokenStore.readModelAccountSecret(ref) ?: error("Model account credential is unavailable; reconnect this account")
        else { check(response.bool("credential_required") == false) { "Model account needs reconnection" }; "" }
        return response.getValue("resolved").jsonObject to secret
    }

    private fun readConfiguredProfileApiKey(profile: CanonicalModelProfile): String {
        runCatching { return resolveApiProfile(profile).second }
        val source = json.parseToJsonElement(profile.sourceJson).jsonObject
        if (source.str("connectionID") != null) return ""
        return source.str("credentialRef")?.let(secureTokenStore::readModelAccountSecret).orEmpty()
    }

    val responseStyle: Flow<String> = revisionFlow { productSetting(RESPONSE_STYLE_SETTING_KEY, "casual") }
    val memoryEnabled: Flow<Boolean> = revisionFlow { productSetting(MEMORY_ENABLED_SETTING_KEY, true) }
    val autoCompactTriggerPercent: Flow<Int> = revisionFlow {
        val setting = applicationRuntime.productSetting(CHAT_PREFERENCES_SETTING_KEY) ?: return@revisionFlow CorePresentationPolicy.autoCompactDefault
        val prefs = json.decodeFromString<ChatPreferences>(setting.valueJson)
        require(prefs.schemaVersion == 1) { "Unsupported chat preferences schema version: ${prefs.schemaVersion}" }
        require(prefs.autoCompactTriggerPercent in CorePresentationPolicy.autoCompactRange) { "Invalid auto-compact trigger percentage: ${prefs.autoCompactTriggerPercent}" }
        prefs.autoCompactTriggerPercent
    }

    suspend fun skillEditor(id: String): AndroidApplicationRuntime.SkillEditorSnapshot = withContext(Dispatchers.IO) {
        requireNotNull(applicationRuntime.skillEditor(id)) { "Skill no longer exists" }
    }

    fun skillEditor(displayed: UploadedContent): AndroidApplicationRuntime.SkillEditorSnapshot {
        val record = requireNotNull(displayed.canonicalSkillRecord) { "Reload the Skill before editing" }
        val rev = requireNotNull(displayed.canonicalRevision) { "Reload the Skill before editing" }
        require(rev > 0 && record["id"] == JsonPrimitive(displayed.resourceId)) { "Skill editor identity or revision is invalid" }
        return AndroidApplicationRuntime.SkillEditorSnapshot(record, rev)
    }

    internal val githubSkillPackages: File get() = applicationRuntime.databaseFile.let { File(it.parentFile, "${it.nameWithoutExtension}.skill-packages") }

    internal suspend fun githubSkillPackage(operation: String, vararg arguments: Pair<String, String>): JsonObject = withContext(Dispatchers.IO) {
        val body = buildJsonObject { put("operation", operation); arguments.forEach { (k, v) -> put(k, v) } }
        val result = requireNotNull(AgentCoreNative.nativeGithubSkillPackage(githubSkillPackages.absolutePath.encodeToByteArray(), body.toString().encodeToByteArray())) {
            "The GitHub Skill package service is unavailable"
        }
        val response = NolaJson.Default.parseToJsonElement(result.decodeToString()).jsonObject
        check(response.str("ok") == "true") { response.str("error") ?: "GitHub Skill package request failed" }
        response.getValue("value").jsonObject
    }

    internal suspend fun registerGithubSkill(prepared: JsonObject) = withContext(Dispatchers.IO) { applicationRuntime.registerGithubSkill(prepared); bumpRevision() }
    val skillCatalog: Flow<List<UploadedContent>> = revisionFlow { applicationRuntime.listSkills() }
    suspend fun skills(): List<UploadedContent> = withContext(Dispatchers.IO) { applicationRuntime.listSkills() }

    data class DocumentEditorSnapshot(val documents: List<UploadedContent>, val revision: Long?)

    suspend fun documentEditor(): DocumentEditorSnapshot = withContext(Dispatchers.IO) {
        val setting = applicationRuntime.productSetting(UPLOADED_DOCUMENTS_SETTING_KEY) ?: return@withContext DocumentEditorSnapshot(emptyList(), null)
        val decoded = json.decodeFromString<Setting<List<UploadedContent>>>(setting.valueJson)
        require(decoded.schemaVersion == CURRENT_SETTING_SCHEMA_VERSION)
        DocumentEditorSnapshot(decoded.value, setting.revision)
    }

    suspend fun saveDocuments(expected: DocumentEditorSnapshot, documents: List<UploadedContent>): DocumentEditorSnapshot = withContext(Dispatchers.IO) {
        val ids = documents.map { requireNotNull(it.resourceId) { "Document identity is required" } }
        require(ids.all(String::isNotBlank) && ids.toSet().size == ids.size) { "Document identities must be unique" }
        val saved = applicationRuntime.submitMutation(buildJsonObject {
            put("type", "put_product_setting_checked"); put("key", UPLOADED_DOCUMENTS_SETTING_KEY)
            put("value_json", json.encodeToString(Setting(1, documents)))
            if (expected.revision == null) put("expected_revision", JsonNull) else put("expected_revision", expected.revision)
            put("updated_at_ms", System.currentTimeMillis())
        }).jsonObject
        bumpRevision()
        DocumentEditorSnapshot(documents, saved.getValue("revision").jsonPrimitive.content.toLong())
    }

    suspend fun saveSkill(original: AndroidApplicationRuntime.SkillEditorSnapshot?, edited: UploadedContent) = withContext(Dispatchers.IO) {
        if (original == null) applicationRuntime.createUserSkill(edited.copy(resourceId = edited.resourceId ?: UUID.randomUUID().toString()))
        else applicationRuntime.configureUserSkill(original, edited.name, edited.content, edited.description)
        bumpRevision()
    }
    suspend fun setSkillEnabled(original: AndroidApplicationRuntime.SkillEditorSnapshot, enabled: Boolean) = withContext(Dispatchers.IO) { applicationRuntime.setSkillEnabled(original, enabled); bumpRevision() }
    suspend fun deleteSkill(original: AndroidApplicationRuntime.SkillEditorSnapshot) = withContext(Dispatchers.IO) { applicationRuntime.deleteUserSkill(original); bumpRevision() }

    suspend fun saveMcpServer(original: McpServerConfig?, edited: McpServerConfig) = withContext(Dispatchers.IO) {
        if (original == null) applicationRuntime.createMcpServer(edited.copy(serverId = UUID.randomUUID().toString()))
        else applicationRuntime.configureMcpServer(AndroidApplicationRuntime.McpEditorSnapshot(original, requireNotNull(original.canonicalRevision) { "Reload the MCP server before editing" }), edited)
        bumpRevision()
    }
    suspend fun checkMcpServer(id: String) = withContext(Dispatchers.IO) { applicationRuntime.checkMcpServer(id) }
    suspend fun signOutMcpServer(id: String) = withContext(Dispatchers.IO) { applicationRuntime.signOutMcpServer(id) }
    /** The address where the person signs in to this server. */
    suspend fun startMcpSignIn(id: String): String {
        var first = true
        while (true) {
            withContext(Dispatchers.IO) { applicationRuntime.mcpSignInAddress(id, first) }?.let { return it }
            first = false
            delay(300)
        }
    }
    suspend fun deleteMcpServer(original: McpServerConfig) = withContext(Dispatchers.IO) {
        applicationRuntime.deleteMcpServer(AndroidApplicationRuntime.McpEditorSnapshot(original, requireNotNull(original.canonicalRevision) { "Reload the MCP server before deleting" }))
        bumpRevision()
    }

    suspend fun saveMemoryText(profile: ChatMemoryProfile): ChatMemoryProfile = withContext(Dispatchers.IO) {
        val committed = applicationRuntime.replaceMemories(requireNotNull(profile.canonicalMemorySnapshot) { "Reload the memory profile before saving" }, reconciledProfileMemories(profile))
        bumpRevision()
        profile.copy(canonicalMemorySnapshot = committed.canonical, memoryRecords = committed.records,
            longTermMemory = memoryLines(committed.records, "long_term"), userPreferences = memoryLines(committed.records, "user_preferences"))
    }

    private val sourceResolver = CanonicalDataSourceOverrides { applicationRuntime.execute(it as JsonObject) }

    internal fun resolveDataSources(conversationId: String, model: String?): List<CanonicalDataSourceSelection> =
        sourceResolver.resolve(conversationId, model)

    internal fun resolveDefaultDataSources(): List<CanonicalDataSourceSelection> = sourceResolver.resolveDefaults()

    fun recordDataSourceUsage(sourceIds: Collection<String>, conversationId: String, model: String?) {
        if (sourceIds.isNotEmpty()) try { sourceIds.forEach { applicationRuntime.recordDataSourceUsage(it, conversationId, model) } } finally { bumpRevision() }
    }
    fun saveDataSource(source: CustomDataSourceConfig) { try { applicationRuntime.saveDataSource(source) } finally { bumpRevision() } }
    suspend fun refreshDataSource(source: CustomDataSourceConfig, read: suspend () -> CustomDataSourceConfig): CustomDataSourceConfig =
        withContext(Dispatchers.IO) { try { applicationRuntime.refreshDataSource(source, read) } finally { bumpRevision() } }
    fun deleteDataSource(id: String) { applicationRuntime.deleteDataSource(id); bumpRevision() }
    fun setDataSourceEnabled(id: String, enabled: Boolean) { applicationRuntime.setDataSourceEnabled(id, enabled); bumpRevision() }

    private fun credentialFor(target: ModelProfileTarget): String? {
        val current = configuredApiModelProfiles().singleOrNull { it.id == target.id && it.revision == target.revision }
            ?: throw ModelEditConflict()
        return json.parseToJsonElement(current.sourceJson).jsonObject.str("credentialRef")?.takeIf { it.startsWith("android-model:") }
    }

    private fun retireCredential(reference: String?) {
        if (reference == null) return
        // Clean only this edit's old reference. A failed read or an unparseable
        // catalog cannot prove it is safe to remove a device credential.
        val stillInUse = runCatching {
            applicationRuntime.listModelProfiles().any {
                it.deletedAtMs == null && json.parseToJsonElement(it.sourceJson).jsonObject.str("credentialRef") == reference
            }
        }.getOrDefault(true)
        if (!stillInUse) secureTokenStore.deleteModelAccountSecret(reference)
    }

    fun deleteApiModelProfile(target: ModelProfileTarget) = synchronized(modelConfiguration) {
        val oldReference = credentialFor(target)
        modelConfiguration.delete(target)
        bumpRevision()
        retireCredential(oldReference)
    }

    suspend fun saveAgentLlmConfig(
        endpoint: String,
        apiKey: String,
        model: String,
        wireProtocol: String = "chat_completions",
        target: ModelProfileTarget? = null,
        catalog: ApiModelCatalog? = null,
    ): CanonicalModelProfile = withContext(Dispatchers.IO) {
        synchronized(modelConfiguration) {
            modelConfiguration.validateInput(endpoint, model)
            val previous = target?.let(::credentialFor)
            val key = apiKey.trim()
            val ref = key.takeIf { it.isNotEmpty() }?.let { "android-model:" + UUID.randomUUID() }
            if (ref != null) check(secureTokenStore.saveModelAccountSecret(ref, key)) { "Unable to store model account credential" }
            val saved = try {
                modelConfiguration.save(endpoint, model, wireProtocol, ref, target, catalog)
            } catch (pending: AndroidApplicationRuntime.PendingMutation) {
                // The transaction may yet commit. Do not revoke its credential.
                throw pending
            } catch (error: Throwable) {
                retireCredential(ref)
                throw error
            }
            bumpRevision()
            retireCredential(previous)
            saved
        }
    }

    suspend fun saveResponseStyle(style: String) = withContext(Dispatchers.IO) { putProductSetting(RESPONSE_STYLE_SETTING_KEY, style); bumpRevision() }
    suspend fun saveMemoryEnabled(enabled: Boolean) = withContext(Dispatchers.IO) { putProductSetting(MEMORY_ENABLED_SETTING_KEY, enabled); bumpRevision() }
    suspend fun saveAutoCompactTriggerPercent(percent: Int) = withContext(Dispatchers.IO) {
        require(percent in CorePresentationPolicy.autoCompactRange) { "Invalid auto-compact trigger percentage: $percent" }
        applicationRuntime.putProductSetting(CHAT_PREFERENCES_SETTING_KEY, json.encodeToString(ChatPreferences(autoCompactTriggerPercent = percent)), System.currentTimeMillis())
        bumpRevision()
    }

    suspend fun clearAll() = withContext(Dispatchers.IO) {
        synchronized(modelConfiguration) {
            modelConfiguration.clearAll()
            secureTokenStore.clearModelAccountSecrets()
            secureTokenStore.deleteLocalModelApiKey()
        }
        listOf(MEMORY_ENABLED_SETTING_KEY, UPLOADED_DOCUMENTS_SETTING_KEY, RESOURCE_PRINCIPAL_SETTING_KEY, RESPONSE_STYLE_SETTING_KEY, CHAT_PREFERENCES_SETTING_KEY)
            .forEach(applicationRuntime::deleteProductSetting)
        bumpRevision()
    }

    suspend fun getSnapshot(): ChatMemoryProfile = profile.first()
    private fun memoryLines(records: List<StructuredMemoryRecord>, namespace: String) = records.filter { it.isProfileEntry(namespace) }.map { it.content }

    /** The chat editor shows one entry per line, so an entry with several lines comes back in pieces. */
    private fun MutableList<String>.take(content: String): Boolean {
        if (remove(content.trim())) return true
        val parts = content.lines().map(String::trim).filter(String::isNotEmpty)
        return parts.size > 1 && containsAll(parts) && parts.all(::remove)
    }

    private fun reconciledProfileMemories(profile: ChatMemoryProfile): List<StructuredMemoryRecord> {
        val remaining = mapOf("long_term" to profile.longTermMemory, "user_preferences" to profile.userPreferences).mapValues { (_, l) -> l.map(String::trim).toMutableList() }
        val records = profile.memoryRecords.filter { r -> val lines = remaining[r.profileSection]; lines == null || lines.take(r.content) }.toMutableList()
        remaining.forEach { (ns, lines) ->
            val kind = if (ns == "long_term") "reference" else "preference"
            lines.filter(String::isNotEmpty).forEach { records.add(profileMemoryRecord(ns, kind, it)) }
        }
        return records
    }

    internal suspend fun resourcePrincipalId(): String? = withContext(Dispatchers.IO) {
        productSetting(RESOURCE_PRINCIPAL_SETTING_KEY, "").takeIf(String::isNotBlank)
    }

    suspend fun getOrCreateResourcePrincipalId(): String = withContext(Dispatchers.IO) {
        resourcePrincipalId()?.let { return@withContext it }
        UUID.randomUUID().toString().lowercase().also { putProductSetting(RESOURCE_PRINCIPAL_SETTING_KEY, it); bumpRevision() }
    }

    private inline fun <reified T> productSetting(key: String, default: T): T {
        val setting = applicationRuntime.productSetting(key) ?: return default
        val decoded = json.decodeFromString<Setting<T>>(setting.valueJson)
        require(decoded.schemaVersion == CURRENT_SETTING_SCHEMA_VERSION) { "Unsupported product setting schema version ${decoded.schemaVersion} for $key" }
        return decoded.value
    }
    private inline fun <reified T> putProductSetting(key: String, value: T) =
        applicationRuntime.putProductSetting(key, json.encodeToString(Setting(1, value)), System.currentTimeMillis())
}

@Serializable private data class Setting<T>(val schemaVersion: Int, val value: T)
@Serializable private data class ChatPreferences(val schemaVersion: Int = 1, val autoCompactTriggerPercent: Int)

internal fun StructuredMemoryRecord.isProfileEntry(target: String): Boolean = profileSection == target

private fun profileMemoryRecord(namespace: String, kind: String, content: String, provenanceKind: String = "explicit_user") =
    StructuredMemoryRecord(UUID.randomUUID().toString(), PROFILE_OWNER, namespace, kind = kind, content = content, confidence = 0.8, provenanceKind = provenanceKind, sourceReference = "profile://android", profileSection = namespace)
