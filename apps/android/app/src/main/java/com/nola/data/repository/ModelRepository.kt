package com.nola.data.repository

import com.nola.core.NolaJson
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.ApiModelCatalog
import com.nola.data.local.CanonicalModelProfile
import com.nola.data.local.ChatGptPlanRoute
import com.nola.data.local.isChatGptPlan
import com.nola.data.local.ModelProfileTarget
import com.nola.data.local.ModelEditConflict
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ModelWireProtocol
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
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
    suspend fun getApiModelConfig(): ApiModelConfig?
    suspend fun getApiModelConfigFor(model: ModelInfo, parameters: ModelParameters? = null): ApiModelConfig?
    suspend fun saveApiModelConfig(config: ApiModelConfig, catalog: ApiModelCatalog?): ModelInfo
    suspend fun updateModelExecutionCapabilities(model: ModelInfo, capabilities: ModelExecutionCapabilities)
    suspend fun getResponseStyle(): String
    suspend fun saveResponseStyle(style: String)
}

data class ApiModelConfig(
    val endpoint: String,
    val apiKey: String,
    val model: String,
    val wireProtocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
    val resolvedRuntime: kotlinx.serialization.json.JsonObject? = null,
    val target: ModelProfileTarget? = null,
    val chatGptPlan: ChatGptPlanRoute? = null,
)

@Singleton
class ModelRepositoryImpl @Inject constructor(
    private val memoryProfileDataStore: MemoryProfileDataStore,
    private val deviceModelStore: com.nola.llm.local.DeviceModelStore,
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

    override suspend fun getApiModelConfig(): ApiModelConfig? = withContext(Dispatchers.IO) {
        val profile=memoryProfileDataStore.configuredApiModelProfiles().let {all->all.firstOrNull {it.selected} ?: all.firstOrNull()} ?: return@withContext null
        resolve(profile)
    }

    private fun resolve(profile: CanonicalModelProfile, parameters: ModelParameters? = null): ApiModelConfig {
        val (resolved, secret) = memoryProfileDataStore.resolveApiProfile(profile, parameters)
        val runtime = resolved["runtime"] as? kotlinx.serialization.json.JsonObject
        val source = Json.parseToJsonElement(profile.sourceJson).jsonObject
        val wireRaw = source["wireProtocol"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() } ?: "chat_completions"
        val protocol = checkNotNull(ModelWireProtocol.fromWireValue(wireRaw)) { "Unsupported device model protocol" }
        val endpoint = resolved["endpoint"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
            ?: source["baseURL"]?.jsonPrimitive?.contentOrNull.orEmpty()
        val model = resolved["model"]?.jsonPrimitive?.contentOrNull
            ?: resolved["model_name"]?.jsonPrimitive?.contentOrNull
            ?: profile.modelName
        val plan = memoryProfileDataStore.chatGptRoute(profile, resolved)
        return ApiModelConfig(endpoint, secret, if (plan != null) profile.id else model, protocol, runtime,
            ModelProfileTarget(profile.id, profile.revision), plan)
    }

    override suspend fun getApiModelConfigFor(model: ModelInfo, parameters: ModelParameters?): ApiModelConfig? =
        withContext(Dispatchers.IO) {
            val profile=memoryProfileDataStore.configuredApiModelProfiles().singleOrNull {
                it.id==model.profileId && it.modelName==model.id
            } ?: return@withContext null
            if (model.profileRevision != null && profile.revision != model.profileRevision) throw ModelEditConflict()
            resolve(profile, parameters)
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

    override suspend fun getResponseStyle(): String {
        return memoryProfileDataStore.responseStyle.first()
    }

    override suspend fun saveResponseStyle(style: String) {
        memoryProfileDataStore.saveResponseStyle(style)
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
