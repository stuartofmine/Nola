package com.nola.data.local

import com.nola.core.NolaJson
import com.nola.core.bool
import com.nola.core.int
import com.nola.core.obj
import com.nola.core.str
import com.nola.data.local.datastore.ModelParametersStore
import com.nola.domain.model.RemoteModelEndpointURL
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ModelParameterLimits
import com.nola.domain.model.ModelWireProtocol
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import java.net.URI
import java.util.UUID

/** One discovery result, scoped to the endpoint and protocol that produced it. */
class ApiModelCatalog internal constructor(
    private val endpoint: String, private val protocol: ModelWireProtocol, val models: Map<String, JsonObject>,
) {
    internal fun matching(url: String, wireProtocol: String): Map<String, JsonObject> =
        if (endpoint == url.trimEnd('/') && protocol.wireValue == wireProtocol) models else emptyMap()
}

data class ModelProfileTarget(val id: String, val revision: Long)
class ModelEditConflict : IllegalStateException()
class DuplicateModelRoute : IllegalArgumentException()

/** Public route facts from the account catalog. Core owns the bearer token. */
class ChatGptPlanRoute internal constructor(
    val account: String, val model: String, val protocol: String, val capabilities: ModelExecutionCapabilities,
)

internal val CanonicalModelProfile.isChatGptPlan: Boolean
    get() = provider == "ChatGPT" && id.startsWith("chatgpt-plan:") && modelName == id

/** API configuration is a projection of Application-owned model profiles. */
class AndroidModelConfiguration(private val runtime: AndroidApplicationRuntime) {
    data class Snapshot(val endpoint: String, val model: String, val wireProtocol: String)

    private val json = NolaJson.Wire

    private fun profiles() = runtime.listModelProfiles().filter {
        it.provider == "openai-compatible" && it.runtime == "remote" && it.enabled
    }

    fun configuredProfiles(): List<CanonicalModelProfile> = savedProfiles(includeOff = false).filter { it.enabled }

    /** Also the models that are turned off. */
    fun savedProfiles(includeOff: Boolean = true): List<CanonicalModelProfile> = runtime.listModelProfiles(includeOff).filter {
        (it.provider == "openai-compatible" || it.isChatGptPlan) && it.runtime == "remote" && it.deletedAtMs == null
    }

    /** Called only on explicit selection. Reopening never recreates a removed profile. */
    fun selectChatGptProfile(id: String): CanonicalModelProfile {
        val status = runtime.chatgptPlanStatus()
        val item = status.models.singleOrNull { it.id == id }
        if (status.state != "connected" || item == null || !id.startsWith("chatgpt-plan:") || '/' !in id) {
            throw UnavailableChatGptModel()
        }
        val saved = runtime.modelProfile(id)
        if (saved == null) {
            val now = System.currentTimeMillis()
            val source = buildJsonObject {
                put("baseURL", id.substringBefore('/'))
                put("wireProtocol", ModelWireProtocol.Responses.wireValue)
            }
            runtime.upsertModelProfile(CanonicalModelProfile(
                id = id, displayName = item.name, provider = "ChatGPT", modelName = id, runtime = "remote",
                sourceJson = source.toString(), parametersJson = json.encodeToString(ModelParametersStore.defaultParameters),
                selected = false, enabled = true, revision = 1, createdAtMs = now, updatedAtMs = now,
            ), expectedRevision = 0)
        }
        return (saved ?: runtime.modelProfile(id))?.takeIf {
            it.isChatGptPlan && it.runtime == "remote" && it.enabled && it.deletedAtMs == null
        } ?: throw UnavailableChatGptModel()
    }

    class UnavailableChatGptModel : IllegalStateException()

    internal fun planRoute(profile: CanonicalModelProfile, resolved: JsonObject): ChatGptPlanRoute? {
        if (!profile.isChatGptPlan) return null
        val account = source(profile).baseURL
        val model = resolved.str("model")
        val protocol = resolved.str("wire_protocol")
        val capabilities = resolved.obj("runtime")?.obj("model_capabilities")
        if (model.isNullOrEmpty() || profile.id != "$account/$model" || protocol == null ||
            (protocol != "siwc_responses" && protocol != "responses") || capabilities == null ||
            resolved.str("endpoint")?.startsWith("https://") != true) throw UnavailableChatGptModel()
        return ChatGptPlanRoute(account, model, protocol,
            NolaJson.Default.decodeFromJsonElement(ModelExecutionCapabilities.serializer(), capabilities))
    }

    fun updateExecutionCapabilities(profileId: String, expectedRevision: Long, capabilities: ModelExecutionCapabilities) {
        val catalog = runtime.listModelProfiles().filter {
            it.provider == "openai-compatible" && it.runtime == "remote" && it.deletedAtMs == null
        }
        val current = catalog.firstOrNull { it.id == profileId }
            ?: error("The configured model is no longer available")
        require(current.revision == expectedRevision) { "The model changed; reload before editing capabilities" }
        require(source(current).wireProtocol in setOf("chat_completions", "responses", "siwc_responses", "anthropic", "gemini")) {
            "This device cannot edit execution capabilities for another protocol"
        }
        val fields = json.parseToJsonElement(current.sourceJson).jsonObject.toMutableMap()
        fields["executionCapabilities"] = json.encodeToJsonElement(capabilities)
        val updated = current.copy(sourceJson = JsonObject(fields).toString(), updatedAtMs = System.currentTimeMillis())
        runtime.replaceModelProfiles("openai-compatible", "remote", catalog.map {
            if (it.id == profileId) updated else it
        }, catalog.associate { it.id to it.revision }, updated.updatedAtMs)
    }

    fun load(): Snapshot? {
        val configured = profiles().sortedWith(compareByDescending<CanonicalModelProfile> { it.selected }
            .thenBy { source(it).endpointOrder }.thenBy { source(it).modelOrder }.thenBy { it.id })
        val active = configured.firstOrNull() ?: return null
        val activeSource = source(active)
        val group = configured.filter { groupKey(source(it)) == groupKey(activeSource) }
        require(group.all { source(it).baseURL == activeSource.baseURL }) { "API model endpoint has inconsistent URLs" }
        return Snapshot(activeSource.baseURL, group.joinToString(", ") { it.modelName }, activeSource.wireProtocol)
    }

    fun save(
        endpoint: String,
        models: String,
        wireProtocol: String,
        credentialReference: String?,
        target: ModelProfileTarget?,
        discovery: ApiModelCatalog?,
    ): CanonicalModelProfile {
        val normalizedEndpoint = endpoint.trim()
        val names = parseModelNames(models)
        validateInput(normalizedEndpoint, names)
        require(names.isNotEmpty() && ModelWireProtocol.fromWireValue(wireProtocol) != null) { "Invalid API model configuration" }
        val catalog = remoteCatalog()
        val edited = target?.let { requireCurrent(catalog, it) }
        val now = System.currentTimeMillis()
        val merged = mergeRemoteModelProfiles(
            catalog, normalizedEndpoint, names, wireProtocol, credentialReference, now, edited,
            discovery?.matching(normalizedEndpoint, wireProtocol).orEmpty(),
        )
        val selected = merged.single { it.selected }
        return runtime.replaceModelProfiles(
            "openai-compatible", "remote", merged, catalog.associate { it.id to it.revision }, now,
        ).single { it.selected && it.id == selected.id }
    }

    private fun remoteCatalog() = runtime.listModelProfiles().filter {
        it.provider == "openai-compatible" && it.runtime == "remote" && it.deletedAtMs == null
    }

    private fun requireCurrent(catalog: List<CanonicalModelProfile>, target: ModelProfileTarget): CanonicalModelProfile =
        catalog.singleOrNull { it.id == target.id && it.enabled && it.revision == target.revision }
            ?: throw ModelEditConflict()

    fun delete(target: ModelProfileTarget) {
        val catalog = remoteCatalog()
        val profileId = requireCurrent(catalog, target).id
        val remainingRaw = catalog.filterNot { it.id == profileId }
        val remaining = if (remainingRaw.none { it.selected }) {
            val fallback = remainingRaw.firstOrNull { it.enabled }
            remainingRaw.map { if (it.id == fallback?.id) it.copy(selected = true) else it }
        } else remainingRaw
        val now = System.currentTimeMillis()
        runtime.replaceModelProfiles(
            "openai-compatible",
            "remote",
            remaining,
            catalog.associate { it.id to it.revision },
            now,
        )
    }

    fun clearAll() {
        val catalog = runtime.listModelProfiles().filter {
            it.provider == "openai-compatible" && it.runtime == "remote" && it.deletedAtMs == null
        }
        runtime.replaceModelProfiles("openai-compatible", "remote", emptyList(),
            catalog.associate { it.id to it.revision }, System.currentTimeMillis())
    }

    fun validateInput(endpoint: String, models: String) {
        val names = parseModelNames(models)
        validateInput(endpoint.trim(), names)
    }

    private fun validateInput(endpoint: String, names: List<String>) {
        require(endpoint.isEmpty() == names.isEmpty()) { "Endpoint and model names must be configured together" }
        require(endpoint.isEmpty() || RemoteModelEndpointURL.isValid(endpoint)) { "Invalid remote model endpoint URL" }
    }

    private fun source(profile: CanonicalModelProfile): Source = parseRemoteModelSource(profile)

    private fun groupKey(source: Source) = (source.endpointID?.takeIf { it.isNotBlank() } ?: source.baseURL) to source.wireProtocol

    @Serializable
    internal data class Source(
        val schemaVersion: Int = 1,
        val baseURL: String,
        val endpointID: String? = null,
        val connectionID: String? = null,
        val endpointOrder: Int = 0,
        val modelOrder: Int = 0,
        val wireProtocol: String = "chat_completions",
    )
}

private val remoteModelConfigJson = NolaJson.Wire

private fun parseRemoteModelSource(profile: CanonicalModelProfile): AndroidModelConfiguration.Source =
    remoteModelConfigJson.decodeFromString<AndroidModelConfiguration.Source>(profile.sourceJson).also {
        require(it.schemaVersion in 1..2 && it.baseURL.isNotBlank()) { "Unsupported API model source" }
    }

private fun buildRemoteModelSourceJson(
    template: CanonicalModelProfile?,
    endpointId: String,
    endpoint: String,
    order: Int,
    discovered: JsonObject?,
    wireProtocol: String,
    defaultEndpointOrder: Int = 0,
): String {
    val fields = template?.let { remoteModelConfigJson.parseToJsonElement(it.sourceJson).jsonObject.toMutableMap() } ?: mutableMapOf()
    // Only the same route can supply a template. Discovery fills missing declarations.
    discovered?.obj("execution_capabilities")?.let { declared ->
        val saved = fields["executionCapabilities"] as? JsonObject
        fields["executionCapabilities"] = when {
            saved == null -> declared
            saved.bool("reasoning") == true && saved.bool("samplingParameters") == true &&
                "samplingRequiresNoReasoning" !in saved && declared.bool("samplingRequiresNoReasoning") == true ->
                JsonObject(saved + ("samplingRequiresNoReasoning" to JsonPrimitive(true)))
            else -> saved
        }
    }
    discovered?.bool("summary_supported")?.let { fields.putIfAbsent("reasoningSummarySupported", JsonPrimitive(it)) }
    fields["schemaVersion"] = JsonPrimitive(2)
    fields["endpointID"] = JsonPrimitive(endpointId)
    fields["endpointName"] = fields["endpointName"] ?: JsonPrimitive(URI(endpoint).host ?: endpoint)
    fields["baseURL"] = JsonPrimitive(endpoint)
    fields["endpointEnabled"] = fields["endpointEnabled"] ?: JsonPrimitive(true)
    fields["endpointOrder"] = fields["endpointOrder"] ?: JsonPrimitive(defaultEndpointOrder)
    fields["modelEnabled"] = JsonPrimitive(true)
    fields["modelOrder"] = JsonPrimitive(order)
    fields["priority"] = fields["priority"] ?: JsonPrimitive(50)
    fields["capabilities"] = fields["capabilities"] ?: JsonArray(listOf(JsonPrimitive("chat")))
    fields["wireProtocol"] = JsonPrimitive(wireProtocol)
    return JsonObject(fields).toString()
}

private fun mergeRemoteModelProfiles(
    catalog: List<CanonicalModelProfile>,
    normalizedEndpoint: String,
    names: List<String>,
    wireProtocol: String,
    credentialReference: String?,
    now: Long,
    edited: CanonicalModelProfile?,
    discovered: Map<String, JsonObject>,
): List<CanonicalModelProfile> {
    // A managed connection owns its account, catalog and routing. A manual model
    // must never inherit any of those fields from a matching URL.
    val sources = catalog.associate { it.id to parseRemoteModelSource(it) }
    if (edited != null && !sources.getValue(edited.id).connectionID.isNullOrBlank()) throw ModelEditConflict()
    val group = catalog.filter { profile ->
        val source = sources.getValue(profile.id)
        source.connectionID.isNullOrBlank() && source.baseURL == normalizedEndpoint && source.wireProtocol == wireProtocol
    }
    val anchor = edited?.takeIf { it in group } ?: group.firstOrNull { it.enabled } ?: group.firstOrNull()
    val template = anchor?.let { sources.getValue(it.id) }
    val endpointId = template?.endpointID?.takeIf { it.isNotBlank() } ?: UUID.randomUUID().toString()
    val endpointOrder = template?.endpointOrder ?: ((sources.values.maxOfOrNull { it.endpointOrder } ?: -1) + 1)
    var nextOrder = (group.maxOfOrNull { sources.getValue(it.id).modelOrder } ?: -1) + 1
    val defaults = ModelParametersStore.defaultParameters
    val usedIds = catalog.mapTo(mutableSetOf()) { it.id }
    val retained = catalog.filterNot { it.id == edited?.id }.map { if (it.selected) it.copy(selected = false) else it }
    val additions = names.mapIndexed { index, name ->
        val previous = edited?.takeIf { index == 0 }
        if (group.any { it.modelName == name && it.id != previous?.id }) throw DuplicateModelRoute()
        val id = previous?.id ?: if (usedIds.add(name)) name else UUID.randomUUID().toString()
        val sameGroup = previous != null && previous in group
        val sameModel = sameGroup && previous?.modelName == name
        val entry = discovered[name]
        val order = if (sameGroup) sources.getValue(id).modelOrder else nextOrder++
        val baseSource = buildRemoteModelSourceJson(
            template = previous?.takeIf { sameModel },
            endpointId = endpointId,
            endpoint = normalizedEndpoint,
            order = order,
            discovered = entry,
            wireProtocol = wireProtocol,
            defaultEndpointOrder = endpointOrder,
        )
        val sourceWithCredential = JsonObject(
            remoteModelConfigJson.parseToJsonElement(baseSource).jsonObject + mapOf(
                "credentialRef" to (credentialReference?.let(::JsonPrimitive) ?: kotlinx.serialization.json.JsonNull),
                "credentialRequired" to JsonPrimitive(credentialReference != null),
            )
        ).toString()
        CanonicalModelProfile(
            id = id,
            displayName = previous?.takeUnless { it.displayName == it.modelName }?.displayName ?: name,
            provider = "openai-compatible",
            modelName = name,
            runtime = "remote",
            sourceJson = sourceWithCredential,
            parametersJson = previous?.takeIf { sameModel }?.parametersJson ?: remoteModelConfigJson.encodeToString(
                defaults.copy(
                    maxContextTokens = entry?.int("context_window")?.takeIf { it in ModelParameterLimits.remoteContextTokens }
                        ?: defaults.maxContextTokens,
                    maxCompletionTokens = entry?.int("output_limit")?.takeIf { it in ModelParameterLimits.outputTokens }
                        ?: defaults.maxCompletionTokens,
                ),
            ),
            selected = index == 0,
            enabled = true,
            revision = previous?.revision ?: 0,
            createdAtMs = previous?.createdAtMs ?: now,
            updatedAtMs = now,
            deletedAtMs = null,
        )
    }
    return retained + additions
}

internal fun parseModelNames(models: String): List<String> =
    models.split(',', ';', '\n').map { it.trim() }.filter { it.isNotEmpty() }.distinct()
