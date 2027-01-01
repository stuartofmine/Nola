package com.nola.data.local

import com.nola.domain.model.*
import kotlinx.serialization.json.*
import java.io.File
import java.time.Instant
import java.util.UUID

/** These readers use app-accessible paths or HTTP. None asks Android for access
 * to Contacts, Calendar or Health Connect. Recheck path access at each offer. */
internal fun CustomDataSourceConfig.hasAndroidReader(): Boolean {
    val contract = validationContract ?: return false
    if (!contract.isUsable || contract.sourceId != id) return false
    return when (contract.connectorId) {
        "android.sqlite" -> kind == UnifiedDataSourceKind.Sqlite &&
            contract.readRecipe?.method == DataSourceReadMethod.DatabaseQuery &&
            File(location.trim()).run { isFile && canRead() }
        "android.git" -> kind == UnifiedDataSourceKind.Git &&
            contract.readRecipe?.method == DataSourceReadMethod.DirectoryList &&
            File(location.trim()).run { isDirectory && canRead() }
        "android.http", "android.rss" -> contract.readRecipe?.method == DataSourceReadMethod.HttpGet
        else -> false
    }
}

/** Maps UI values to Application commands; cache bytes remain Host-owned. */
internal class AndroidCanonicalDataSources(
    private val client: CanonicalDataSourceClient,
    private val cacheDirectory: File,
) {
    fun list(contentIds: Set<String>? = null): List<CustomDataSourceConfig> = client.list().map {
        project(it, includeContent = contentIds == null || it.id in contentIds)
    }

    suspend fun refresh(source: CustomDataSourceConfig, read: suspend () -> CustomDataSourceConfig): CustomDataSourceConfig =
        project(CanonicalSourceContentRefresh(client, cacheDirectory).execute(source, read))

    fun delete(id: String) {
        val source = requireNotNull(client.get(id)) { "Data source no longer exists" }
        client.delete(id, source.revision, System.currentTimeMillis())
    }

    fun setEnabled(id: String, enabled: Boolean) {
        val source = requireNotNull(client.get(id)) { "Data source no longer exists" }
        client.setEnabled(id, source.revision, enabled, System.currentTimeMillis())
    }

    fun save(source: CustomDataSourceConfig) {
        val existing = client.get(source.id)
        if (existing != null) {
            require(source.canonicalRevision == existing.revision) { "Data source changed; reload before saving" }
        }
        val now = System.currentTimeMillis()
        if (source.lastError != null && existing != null) {
            val pending = client.requestRefresh(source.id, existing.revision, "Refresh source", now)
            client.recordRead(source.id, pending.readState.string("read_token"), buildJsonObject {
                put("status", "failed"); put("code", "host_read_failed"); put("diagnostic", source.lastError)
            }, now)
            return
        }
        val contract = requireNotNull(source.validationContract) { "Validate the data source before saving" }
        val bytes = source.cachedContent.toByteArray(Charsets.UTF_8)
        require(bytes.size <= MAX_CACHE_BYTES) { "Data source exceeds the cache size limit" }
        val draft = CanonicalDataSourceDraft(
            id = source.id, name = source.name, kind = when (source.kind) {
                UnifiedDataSourceKind.File, UnifiedDataSourceKind.UploadedDocument -> "local_file"
                UnifiedDataSourceKind.Folder -> "directory"
                UnifiedDataSourceKind.Database -> "database"
                UnifiedDataSourceKind.Rss -> "rss"
                UnifiedDataSourceKind.Sqlite -> "sqlite"
                UnifiedDataSourceKind.Git -> "git"
                UnifiedDataSourceKind.Imap -> "imap"
                UnifiedDataSourceKind.Mcp -> "mcp"
                UnifiedDataSourceKind.Health, UnifiedDataSourceKind.Calendar, UnifiedDataSourceKind.Reminder -> "platform"
                UnifiedDataSourceKind.Custom -> existing?.kind ?: "custom"
                else -> "http"
            },
            configuration = CanonicalDataSourceConfiguration(
                connectorId = contract.connectorId,
                locationKind = when (contract.readRecipe?.method) {
                    DataSourceReadMethod.LocalFileRead, DataSourceReadMethod.DirectoryList -> "local_path"
                    DataSourceReadMethod.DatabaseQuery -> "database_reference"
                    DataSourceReadMethod.PlatformApi -> "platform_resource"
                    DataSourceReadMethod.McpTool -> "mcp_capability"
                    DataSourceReadMethod.HttpGet -> "http_url"
                    else -> "opaque_reference"
                }, location = source.location,
                parameters = buildJsonObject {
                    existing?.configuration?.parameters?.forEach { (key, value) -> put(key, value) }
                    if (source.kind != UnifiedDataSourceKind.Custom || existing == null)
                        put("source_kind", source.kind.name.replaceFirstChar { it.lowercase() })
                    if (source.kind == UnifiedDataSourceKind.Imap) {
                        source.imapUsername.trim().takeIf { it.isNotEmpty() }?.let { put("username", it) }
                        source.imapMailbox.trim().takeIf { it.isNotEmpty() }?.let { put("mailbox", it) }
                    }
                },
            ),
            accessPolicy = source.accessPolicy.name.replaceFirstChar { it.lowercase() },
            // A validated app reader has no separate system permission to request.
            // This never changes a denial, the source policy, or its cloud disclosure setting.
            authorization = CanonicalDataSourceAuthorization(
                state = existing?.authorization?.state?.takeUnless { it == "not_determined" }
                    ?: if (source.hasAndroidReader()) "not_required" else "not_determined",
                capability = existing?.authorization?.capability, observedAtMs = now,
            ),
            freshnessPolicy = CanonicalDataSourceFreshness(source.maximumAgeMinutes.toLong(), false),
            capabilities = listOf("read", "context"),
            privacy = if (source.allowCloudContext) "allow-cloud-context" else "local-only",
            createdAtMs = existing?.createdAtMs ?: source.createdAt, updatedAtMs = now,
        )
        val staged = if (existing == null) client.create(draft) else client.update(draft, existing.revision)
        val pending = client.requestValidation(staged.id, staged.revision, now)
        val validated = client.recordValidation(staged.id, requireNotNull(pending.validation.validationToken),
            buildJsonObject { put("status", "succeeded"); put("contract", contract.toCanonicalContract()) }, now)
        check(cacheDirectory.isDirectory || cacheDirectory.mkdirs()) { "Cannot create data source cache directory" }
        val file = File(cacheDirectory, "${UUID.randomUUID()}.txt")
        try { file.writeBytes(bytes) } catch (error: Exception) { file.delete(); throw error }
        var readToken: String? = null
        val stored = try {
            val reading = client.requestRefresh(validated.id, validated.revision, "Persist validated Host read", now)
            val token = reading.readState.string("read_token")
            readToken = token
            client.recordRead(reading.id, token, buildJsonObject {
                if (bytes.isEmpty()) {
                    put("status", "empty")
                } else {
                    put("status", "succeeded")
                    put("content_reference", buildJsonObject {
                        put("uri", file.toURI().toString()); put("mime_type", "text/plain")
                        put("byte_count", bytes.size); put("content_version", file.nameWithoutExtension)
                    })
                    put("record_count", contract.recordCount)
                }
                put("observed_at_ms", contract.observedAt); put("schema_version", 2)
            }, now)
        } catch (error: Exception) {
            // An execute/decode failure is not proof the write did not commit.
            // Keep the file if the authoritative result refers to it, or if
            // reconciliation itself is unavailable.
            try {
                val current = client.get(validated.id)
                val reference = current?.readState?.get("content_reference").present()?.jsonObject
                if (reference?.get("uri")?.jsonPrimitive?.content != file.toURI().toString()) {
                    file.delete()
                    val pendingToken = current?.readState?.get("read_token").present()?.jsonPrimitive?.content
                    if (readToken != null && pendingToken == readToken) {
                        client.recordRead(validated.id, readToken, buildJsonObject {
                            put("status", "failed"); put("code", "cache_commit_failed")
                            put("diagnostic", error.message ?: "Cannot commit cached source content")
                        }, System.currentTimeMillis())
                    }
                }
            } catch (reconciliationError: Exception) {
                error.addSuppressed(reconciliationError)
            }
            throw error
        }
        if (bytes.isEmpty()) file.delete()
        client.setEnabled(stored.id, stored.revision, source.enabled, now)
    }

    private fun project(source: CanonicalDataSource, includeContent: Boolean = true): CustomDataSourceConfig {
        val contract = source.validation.contract?.let(::decodeContract)
        val reference = source.readState["content_reference"].present()?.jsonObject
        val content = reference?.takeIf { includeContent }?.let {
            val uri = java.net.URI(it.string("uri"))
            if (uri.scheme != "file") return@let ""
            val file = File(uri).canonicalFile
            // A remote or malformed projection cannot grant arbitrary file access.
            if (file.parentFile != cacheDirectory.canonicalFile || !file.isFile) return@let ""
            if (file.length() > MAX_CACHE_BYTES) return@let ""
            file.readText(Charsets.UTF_8)
        }.orEmpty()
        return CustomDataSourceConfig(
            id = source.id, name = source.name, location = source.configuration.location,
            kind = UnifiedDataSourceKind.entries.firstOrNull {
                it.name.equals(source.configuration.parameters["source_kind"]?.jsonPrimitive?.contentOrNull, ignoreCase = true)
            } ?: when (source.kind.lowercase()) {
                "http", "https", "url", "web", "api", "rest", "webpage" -> UnifiedDataSourceKind.Url
                "rss", "atom", "feed" -> UnifiedDataSourceKind.Rss
                "sqlite", "sqlite3" -> UnifiedDataSourceKind.Sqlite
                "git", "git_repo", "gitrepo", "repository" -> UnifiedDataSourceKind.Git
                "imap", "imaps", "gmail", "email" -> UnifiedDataSourceKind.Imap
                "local_file", "localfile", "file" -> UnifiedDataSourceKind.File
                "directory", "local_folder", "localfolder", "folder" -> UnifiedDataSourceKind.Folder
                "database", "db" -> UnifiedDataSourceKind.Database
                "mcp" -> UnifiedDataSourceKind.Mcp
                else -> UnifiedDataSourceKind.Custom
            },
            enabled = source.defaultEnabled,
            accessPolicy = parseAccessPolicy(source.accessPolicy),
            allowCloudContext = source.privacy == "allow-cloud-context",
            maximumAgeMinutes = source.freshnessPolicy.maximumAgeMinutes.toInt(),
            validationContract = contract, cachedContent = content,
            lastSuccessfulReadAt = source.lastSuccessfulReadAtMs,
            canonicalAuthorization = source.authorization.state,
            canonicalObservedAt = source.readState["observed_at_ms"].present()?.jsonPrimitive?.longOrNull,
            lastError = if (source.readState["status"].present()?.jsonPrimitive?.contentOrNull in setOf("failed", "denied", "unavailable"))
                source.readState["diagnostic"].present()?.jsonPrimitive?.contentOrNull else source.validation.diagnostic,
            createdAt = source.createdAtMs, updatedAt = source.updatedAtMs, canonicalRevision = source.revision,
            imapUsername = source.configuration.parameters["username"]?.jsonPrimitive?.contentOrNull.orEmpty(),
            imapMailbox = source.configuration.parameters["mailbox"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() } ?: "INBOX",
        )
    }

    private fun parseAccessPolicy(raw: String): DataSourceAccessPolicy {
        val camel = raw.split('_').joinToString("") { part ->
            part.replaceFirstChar { it.uppercase() }
        }
        return DataSourceAccessPolicy.entries.firstOrNull { it.name.equals(camel, ignoreCase = true) }
            ?: DataSourceAccessPolicy.ConversationOptIn
    }

    private fun decodeContract(value: JsonObject): DataSourceValidationContract {
        val recipe = value.getValue("readRecipe").jsonObject
        val rawSchema = recipe.getValue("outputSchema")
        val cleanedSchema = if (rawSchema is JsonObject && SOURCE_FORMAT_ANNOTATION in rawSchema) {
            JsonObject(rawSchema - SOURCE_FORMAT_ANNOTATION)
        } else rawSchema
        return DataSourceValidationContract(
            sourceId = value.string("sourceId"), connectorId = value.string("connectorId"),
            connectorVersion = value.getValue("connectorVersion").jsonPrimitive.int,
            readerDescription = value.string("readerDescription"),
            format = readSourceFormat(rawSchema),
            schemaFields = value.getValue("schemaFields").jsonArray.map { it.jsonPrimitive.content },
            redactedSample = value.string("redactedSample"), recordCount = value.getValue("recordCount").jsonPrimitive.int,
            maximumAgeMinutes = value.getValue("maximumAgeMinutes").jsonPrimitive.int,
            validationState = DataSourceValidationState.valueOf(value.string("validationState").replaceFirstChar { it.uppercase() }),
            validatedAt = Instant.parse(value.string("validatedAt")).toEpochMilli(),
            observedAt = Instant.parse(value["observedAt"].present()?.jsonPrimitive?.content ?: value.string("validatedAt")).toEpochMilli(),
            readRecipe = DataSourceReadRecipe(
                method = DataSourceReadMethod.valueOf(recipe.string("method").replaceFirstChar { it.uppercase() }),
                operationId = recipe.string("operationId"),
                configurationKeys = recipe["configurationKeys"]?.jsonArray?.map { it.jsonPrimitive.content }.orEmpty(),
                outputSchemaJson = cleanedSchema.toString(),
            ),
        )
    }

    private fun JsonElement?.present(): JsonElement? = takeUnless { it == null || it == JsonNull }
    private fun JsonObject.string(key: String): String = getValue(key).jsonPrimitive.content
    private companion object { const val MAX_CACHE_BYTES = 8 * 1024 * 1024 }
}

internal fun DataSourceValidationContract.toCanonicalContract(): JsonObject = buildJsonObject {
    put("sourceId", sourceId); put("connectorId", connectorId); put("connectorVersion", connectorVersion)
    put("readerDescription", readerDescription)
    val recipe = requireNotNull(readRecipe)
    put("readRecipe", buildJsonObject {
        put("method", recipe.method.name.replaceFirstChar { it.lowercase() }); put("operationId", recipe.operationId)
        put("configurationKeys", JsonArray(recipe.configurationKeys.map(::JsonPrimitive)))
        val schema = Json.parseToJsonElement(recipe.outputSchemaJson)
        put("outputSchema", if (schema is JsonObject && format.isNotBlank() && SOURCE_FORMAT_ANNOTATION !in schema) {
            JsonObject(schema + (SOURCE_FORMAT_ANNOTATION to JsonPrimitive(format)))
        } else schema)
    })
    put("schemaFields", JsonArray(schemaFields.map(::JsonPrimitive))); put("redactedSample", redactedSample)
    put("recordCount", recordCount); put("maximumAgeMinutes", maximumAgeMinutes)
    put("validationState", validationState.name.replaceFirstChar { it.lowercase() })
    put("validatedAt", Instant.ofEpochMilli(validatedAt).toString()); put("observedAt", Instant.ofEpochMilli(observedAt).toString())
}

// An annotation on the existing JSON Schema records the observed input format.
// An older schema can describe the same output for several different formats.
private const val SOURCE_FORMAT_ANNOTATION = "x-nola-source-format"

internal fun readSourceFormat(schema: JsonElement): String =
    ((schema as? JsonObject)?.get(SOURCE_FORMAT_ANNOTATION) as? JsonPrimitive)
        ?.takeIf { it.isString }?.content.orEmpty()
