package com.nola.data.repository

import android.content.Context
import com.nola.R
import com.nola.core.NolaJson
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.ApiModelCatalog
import com.nola.data.local.CanonicalModelProfile
import com.nola.data.local.isChatGptPlan
import com.nola.data.local.ModelProfileTarget
import com.nola.data.local.ModelEditConflict
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ModelWireProtocol
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import dagger.hilt.android.qualifiers.ApplicationContext
import javax.inject.Inject
import javax.inject.Singleton

interface ModelRepository {
    suspend fun listDirectModels(): List<ModelInfo>
    /** The internal id only helps to tell two models with the same name apart. */
    suspend fun botModelChoices(): List<Pair<String, String>> = listDirectModels().let { models ->
        val repeated = models.groupingBy { it.name }.eachCount()
        models.map { it.selectionId to if (repeated[it.name] == 1) it.name else it.name + " · " + it.selectionId }
    }
    suspend fun listConfiguredModels(): List<ModelInfo>
    /** Also the models that are turned off. */
    suspend fun listSavedModels(): List<ModelInfo>
    /** What a run needs: which model, and its key if only this phone can read it. Core knows the rest. */
    suspend fun modelRoute(model: ModelInfo): JsonObject
    /** The saved address and key, for the form that edits them. */
    suspend fun getApiModelConfigFor(model: ModelInfo): ApiModelConfig?
    suspend fun saveApiModelConfig(config: ApiModelConfig, catalog: ApiModelCatalog?): ModelInfo
    suspend fun updateModelExecutionCapabilities(model: ModelInfo, capabilities: ModelExecutionCapabilities)
}

data class ApiModelConfig(
    val endpoint: String,
    val apiKey: String,
    val model: String,
    val wireProtocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
    val target: ModelProfileTarget? = null,
)

@Singleton
class ModelRepositoryImpl @Inject constructor(
    private val memoryProfileDataStore: MemoryProfileDataStore,
    private val deviceModelStore: com.nola.llm.local.DeviceModelStore,
    @ApplicationContext private val context: Context,
) : ModelRepository {
    override suspend fun listDirectModels(): List<ModelInfo> = withContext(Dispatchers.IO) {
        listConfiguredModels() + deviceModelStore.installedModels().map {
            ModelInfo(it.id, it.displayName, ModelInfo.ModelSource.Local)
        }
    }


    override suspend fun listConfiguredModels(): List<ModelInfo> = withContext(Dispatchers.IO) {
        memoryProfileDataStore.configuredApiModelProfiles().map(CanonicalModelProfile::toConfiguredModelInfo)
    }

    override suspend fun listSavedModels(): List<ModelInfo> = withContext(Dispatchers.IO) {
        memoryProfileDataStore.savedApiModelProfiles().map(CanonicalModelProfile::toConfiguredModelInfo)
    }

    /** The saved row of a model. Another device can have changed or removed it meanwhile. */
    private fun saved(model: ModelInfo): CanonicalModelProfile? {
        val profile = memoryProfileDataStore.configuredApiModelProfiles().singleOrNull { it.id == model.profileId && it.modelName == model.id }
        if (profile != null && model.profileRevision != null && profile.revision != model.profileRevision) throw ModelEditConflict()
        return profile
    }

    override suspend fun modelRoute(model: ModelInfo): JsonObject = withContext(Dispatchers.IO) {
        // The list may be older than a change that says nothing about this model's identity.
        memoryProfileDataStore.modelRoute(checkNotNull(saved(model.copy(profileRevision = null))) { context.getString(R.string.chat_model_unavailable) })
    }

    override suspend fun getApiModelConfigFor(model: ModelInfo): ApiModelConfig? = withContext(Dispatchers.IO) {
        val profile = saved(model) ?: return@withContext null
        val source = Json.parseToJsonElement(profile.sourceJson).jsonObject
        val protocol = ModelWireProtocol.fromWireValue(source["wireProtocol"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() } ?: "chat_completions")
        ApiModelConfig(source["baseURL"]?.jsonPrimitive?.contentOrNull.orEmpty(), memoryProfileDataStore.modelKey(profile).orEmpty(), profile.modelName,
            checkNotNull(protocol) { "Unsupported device model protocol" }, ModelProfileTarget(profile.id, profile.revision))
    }

    override suspend fun saveApiModelConfig(config: ApiModelConfig, catalog: ApiModelCatalog?): ModelInfo =
        memoryProfileDataStore.saveAgentLlmConfig(
            config.endpoint, config.apiKey, config.model, config.wireProtocol.wireValue, config.target, catalog,
        ).toConfiguredModelInfo()

    override suspend fun updateModelExecutionCapabilities(model: ModelInfo, capabilities: ModelExecutionCapabilities) {
        memoryProfileDataStore.updateModelExecutionCapabilities(
            requireNotNull(model.profileId) { "The model is not a configured profile" },
            requireNotNull(model.profileRevision) { "The model configuration revision is unavailable" },
            capabilities,
        )
    }
}

internal fun CanonicalModelProfile.toConfiguredModelInfo(): ModelInfo {
    val source = Json.parseToJsonElement(sourceJson).jsonObject
    val capabilities = source["executionCapabilities"]
    val host = source["baseURL"]?.jsonPrimitive?.contentOrNull?.let { endpoint ->
        runCatching {
            val url = java.net.URI(endpoint)
            url.host?.let { host -> if (url.port < 0) host else "$host:" + url.port }
        }.getOrNull()
    }
    return ModelInfo(
        id = modelName,
        name = displayName,
        source = ModelInfo.ModelSource.Cloud,
        profileId = id,
        profileRevision = revision,
        endpointHost = host,
        endpointProtocol = ModelWireProtocol.fromWireValue(source["wireProtocol"]?.jsonPrimitive?.contentOrNull ?: "chat_completions"),
        enabled = enabled, onlyMedia = onlyMedia,
        managedConnection = isChatGptPlan || !source["connectionID"]?.jsonPrimitive?.contentOrNull.isNullOrBlank(),
        executionCapabilitiesDeclared = capabilities is kotlinx.serialization.json.JsonObject,
        executionCapabilities = runCatching {
            if (capabilities == null) ModelExecutionCapabilities(toolCalls = true)
            else NolaJson.Default.decodeFromJsonElement(ModelExecutionCapabilities.serializer(), capabilities)
        }.getOrDefault(ModelExecutionCapabilities(toolCalls = false)),
    )
}
