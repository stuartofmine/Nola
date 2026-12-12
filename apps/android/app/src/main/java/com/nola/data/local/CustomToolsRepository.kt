package com.nola.data.local

import com.nola.core.NolaJson
import com.nola.core.bool
import com.nola.core.str
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonClassDiscriminator
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put

@OptIn(ExperimentalSerializationApi::class)
@Serializable
@JsonClassDiscriminator("kind")
sealed interface CustomToolDriver {
    @Serializable
    @SerialName("http")
    data class Http(
        val method: String = "GET",
        @SerialName("url_template") val urlTemplate: String = "",
        val headers: Map<String, String> = emptyMap(),
        @SerialName("body_template") val bodyTemplate: String? = null,
        @SerialName("auth_header") val authHeader: String? = null,
        @SerialName("auth_prefix") val authPrefix: String = "Bearer ",
        @SerialName("timeout_secs") val timeoutSecs: Long = 30,
    ) : CustomToolDriver

    @Serializable
    @SerialName("shell")
    data class Shell(
        @SerialName("command_template") val commandTemplate: String = "",
        @SerialName("timeout_secs") val timeoutSecs: Long = 30,
        @SerialName("expected_duration_secs") val expectedDurationSecs: Long? = null,
    ) : CustomToolDriver

    @Serializable
    @SerialName("quick_js")
    data class QuickJs(
        val script: String = "",
        @SerialName("timeout_secs") val timeoutSecs: Long = 30,
    ) : CustomToolDriver

    @Serializable
    @SerialName("sqlite")
    data class Sqlite(
        @SerialName("db_path") val dbPath: String = "",
        @SerialName("query_template") val queryTemplate: String = "",
        @SerialName("param_order") val paramOrder: List<String> = emptyList(),
        @SerialName("max_rows") val maxRows: Int = 100,
    ) : CustomToolDriver
}

@Serializable
data class CustomToolDef(
    val id: String = "",
    val name: String,
    @SerialName("display_name") val displayName: String = "",
    val description: String = "",
    @SerialName("parameters_schema") val parametersSchema: JsonElement = defaultCustomToolParametersSchema(),
    val driver: CustomToolDriver,
    @SerialName("read_only") val readOnly: Boolean = true,
    val domain: String = "external",
    val enabled: Boolean = true,
    @SerialName("has_secret") val hasSecret: Boolean = false,
    val tags: List<String> = emptyList(),
    @SerialName("created_at_ms") val createdAtMs: Long = 0,
    @SerialName("updated_at_ms") val updatedAtMs: Long = 0,
)

fun defaultCustomToolParametersSchema(): JsonObject = buildJsonObject {
    put("type", "object")
    put("properties", buildJsonObject {})
    put("required", kotlinx.serialization.json.JsonArray(emptyList()))
}

@Serializable
data class ToolsetDef(
    val id: String = "",
    val name: String,
    val description: String = "",
    val icon: String = "wrench",
    @SerialName("builtin_preset") val builtinPreset: Boolean = false,
    @SerialName("builtin_tools") val builtinTools: List<String> = emptyList(),
    @SerialName("mcp_servers") val mcpServers: List<String> = emptyList(),
    @SerialName("custom_tool_ids") val customToolIds: List<String> = emptyList(),
    @SerialName("excluded_tools") val excludedTools: List<String> = emptyList(),
    @SerialName("activation_mode") val activationMode: String = "on_demand",
    @SerialName("read_only_only") val readOnlyOnly: Boolean = false,
    val enabled: Boolean = true,
    @SerialName("created_at_ms") val createdAtMs: Long = 0,
    @SerialName("updated_at_ms") val updatedAtMs: Long = 0,
)

@Serializable
data class ToolsetExportBundle(
    @SerialName("schema_version") val schemaVersion: Int = 1,
    @SerialName("exported_at_ms") val exportedAtMs: Long = 0,
    val toolset: ToolsetDef,
    @SerialName("custom_tools") val customTools: List<CustomToolDef> = emptyList(),
    @SerialName("requires_secrets") val requiresSecrets: List<String> = emptyList(),
)

data class CustomToolTestResult(
    val ok: Boolean,
    val isError: Boolean,
    val display: String,
    val formattedOutput: String,
)

@Singleton
class CustomToolsRepository @Inject constructor(
    private val runtime: AndroidApplicationRuntime,
) {
    private val wireJson = NolaJson.WireNoNulls
    private val decodeJson = NolaJson.Default
    private val prettyJson = NolaJson.PrettyDefaults

    fun listCustomTools(): List<CustomToolDef> {
        val reply = runtime.execute(buildJsonObject { put("type", "custom_tools_list") }).jsonObject
        val array = reply["tools"]?.jsonArray ?: return emptyList()
        return array.map { decodeJson.decodeFromJsonElement<CustomToolDef>(it) }
    }

    fun createCustomTool(tool: CustomToolDef, secret: String? = null): CustomToolDef {
        val reply = runtime.execute(buildJsonObject {
            put("type", "custom_tool_create")
            put("tool", wireJson.encodeToJsonElement(tool))
            if (!secret.isNullOrBlank()) {
                put("secret", secret)
            }
        }).jsonObject
        return decodeJson.decodeFromJsonElement(reply.getValue("tool"))
    }

    fun updateCustomTool(id: String, tool: CustomToolDef, secret: String? = null): CustomToolDef {
        val reply = runtime.execute(buildJsonObject {
            put("type", "custom_tool_update")
            put("id", id)
            put("tool", wireJson.encodeToJsonElement(tool.copy(id = id)))
            if (!secret.isNullOrBlank()) {
                put("secret", secret)
            }
        }).jsonObject
        return decodeJson.decodeFromJsonElement(reply.getValue("tool"))
    }

    fun deleteCustomTool(id: String): Boolean {
        val reply = runtime.execute(buildJsonObject {
            put("type", "custom_tool_delete")
            put("id", id)
        }).jsonObject
        return reply.bool("deleted") ?: false
    }

    fun testCustomTool(id: String, arguments: JsonObject): CustomToolTestResult {
        val reply = runtime.execute(buildJsonObject {
            put("type", "custom_tool_test")
            put("id", id)
            put("arguments", arguments)
        }).jsonObject
        val ok = reply.bool("ok") ?: false
        val isError = reply.bool("isError") ?: !ok
        val display = reply.str("display").orEmpty()
        val outputElement = reply["output"] ?: JsonNull
        val formattedOutput = runCatching {
            prettyJson.encodeToString(JsonElement.serializer(), outputElement)
        }.getOrElse { outputElement.toString() }
        return CustomToolTestResult(
            ok = ok,
            isError = isError,
            display = display,
            formattedOutput = formattedOutput,
        )
    }

    data class Directory(val sets: List<ToolsetDef>, val builtins: List<String>, val servers: List<String>)

    fun listToolsets(): List<ToolsetDef> = directory().sets

    fun directory(): Directory {
        val reply = runtime.execute(buildJsonObject { put("type", "toolsets_list") }).jsonObject
        fun names(key: String) = reply[key]?.jsonArray.orEmpty().map { decodeJson.decodeFromJsonElement<String>(it) }
        return Directory(reply["toolsets"]?.jsonArray.orEmpty().map { decodeJson.decodeFromJsonElement<ToolsetDef>(it) },
            names("builtin_tools"), names("mcp_servers"))
    }

    fun createToolset(toolset: ToolsetDef): ToolsetDef {
        val reply = runtime.execute(buildJsonObject {
            put("type", "toolset_create")
            put("toolset", wireJson.encodeToJsonElement(toolset.copy(builtinPreset = false)))
        }).jsonObject
        return decodeJson.decodeFromJsonElement(reply.getValue("toolset"))
    }

    fun updateToolset(id: String, toolset: ToolsetDef): ToolsetDef {
        val reply = runtime.execute(buildJsonObject {
            put("type", "toolset_update")
            put("id", id)
            put("toolset", wireJson.encodeToJsonElement(toolset.copy(id = id)))
        }).jsonObject
        return decodeJson.decodeFromJsonElement(reply.getValue("toolset"))
    }

    fun deleteToolset(id: String): Boolean {
        val reply = runtime.execute(buildJsonObject {
            put("type", "toolset_delete")
            put("id", id)
        }).jsonObject
        return reply.bool("deleted") ?: false
    }

    fun exportToolsetJson(id: String): String {
        val reply = runtime.execute(buildJsonObject {
            put("type", "toolset_export")
            put("id", id)
        }).jsonObject
        val bundleElement = reply.getValue("bundle")
        return prettyJson.encodeToString(JsonElement.serializer(), bundleElement)
    }

    fun importToolsetJson(bundleJson: String): ToolsetDef {
        val parsed = NolaJson.Lenient.parseToJsonElement(bundleJson.trim())
        val reply = runtime.execute(buildJsonObject {
            put("type", "toolset_import")
            put("bundle", parsed)
        }).jsonObject
        return decodeJson.decodeFromJsonElement(reply.getValue("toolset"))
    }
}
