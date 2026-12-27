package com.nola.data.repository

import com.nola.core.NolaJson
import io.ktor.client.request.prepareGet
import io.ktor.client.statement.bodyAsChannel
import io.ktor.http.charset
import io.ktor.utils.io.readRemaining
import io.ktor.utils.io.core.readBytes

import com.nola.data.local.CanonicalDataSourceSelection
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.DataSourceReadMethod
import com.nola.domain.model.DataSourceReadRecipe
import com.nola.domain.model.DataSourceUsageRecord
import com.nola.domain.model.DataSourceValidationContract
import com.nola.domain.model.DataSourceValidationState
import com.nola.domain.model.DATA_SOURCE_MAXIMUM_AGE_MINUTES
import com.nola.domain.model.DATA_SOURCE_MINIMUM_AGE_MINUTES
import com.nola.domain.model.UnifiedDataSourceKind
import io.ktor.client.HttpClient
import io.ktor.client.call.body
import io.ktor.client.request.get
import io.ktor.client.statement.HttpResponse
import io.ktor.client.statement.bodyAsText
import io.ktor.http.ContentType
import io.ktor.http.isSuccess
import java.net.URI
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonPrimitive

data class DataSourceReadResult(
    val content: String,
    val contract: DataSourceValidationContract
)

internal fun buildDataSourceUsageRecords(
    usedComponentIds: Collection<String>,
    sources: List<CustomDataSourceConfig>,
    conversationId: String,
    consumer: String,
    disclosedToCloud: Boolean,
    usedAt: Long = System.currentTimeMillis()
): List<DataSourceUsageRecord> {
    val sourcesById = sources.associateBy { it.id }
    return usedComponentIds.asSequence()
        .mapNotNull { componentId ->
            componentId.removePrefix("data_source:").takeIf { it != componentId && it.isNotBlank() }
        }
        .distinct()
        .mapNotNull { sourceId ->
            sourcesById[sourceId]?.let { source ->
                DataSourceUsageRecord(
                    sourceId = source.id,
                    sourceTitle = source.name,
                    consumer = consumer,
                    purpose = "Conversation context",
                    conversationId = conversationId,
                    disclosedToCloud = disclosedToCloud,
                    usedAt = usedAt
                )
            }
        }
        .toList()
}

object DataSourceDocumentInspector {
    private val json = NolaJson.LenientHttp
    private val secretPattern = Regex(
        "(?i)(\\\"?(?:api[_-]?key|authorization|token|secret|password)\\\"?\\s*[:=]\\s*)(\\\"?)[^\\\",\\s}]+(\\\"?)"
    )
    private val htmlScriptStyleRegex = Regex("(?is)<script.*?</script>|<style.*?</style>")
    private val htmlTagRegex = Regex("(?s)<[^>]+>")
    private val whitespaceRegex = Regex("\\s+")
    private val rssItemTagRegex = Regex("(?i)<(?:item|entry)(?:\\s|>)")
    private val rssItemBlockRegex = Regex("(?is)<(?:item|entry)(?:\\s[^>]*)?>(.*?)</(?:item|entry)>")
    private val xmlCdataRegex = Regex("(?is)<!\\[CDATA\\[(.*?)]]>")
    private val xmlTagRegexByName = mapOf(
        "title" to Regex("(?is)<title(?:\\s[^>]*)?>(.*?)</title>"),
        "link" to Regex("(?is)<link(?:\\s[^>]*)?>(.*?)</link>"),
        "description" to Regex("(?is)<description(?:\\s[^>]*)?>(.*?)</description>"),
        "summary" to Regex("(?is)<summary(?:\\s[^>]*)?>(.*?)</summary>"),
        "content" to Regex("(?is)<content(?:\\s[^>]*)?>(.*?)</content>"),
    )

    fun inspect(
        sourceId: String,
        location: String,
        contentType: String?,
        rawContent: String,
        maximumAgeMinutes: Int,
        now: Long = System.currentTimeMillis(),
        kind: UnifiedDataSourceKind = UnifiedDataSourceKind.Url,
    ): DataSourceReadResult {
        require(rawContent.toByteArray(Charsets.UTF_8).size <= 1_000_000) { "Data source response exceeds the 1 MB limit" }
        val raw = rawContent.trim()
        require(raw.isNotBlank()) { "Data source returned no readable content" }
        val mediaType = contentType.orEmpty().lowercase()
        val isRss = kind == UnifiedDataSourceKind.Rss ||
            "rss" in mediaType || "atom" in mediaType ||
            raw.contains("<rss", ignoreCase = true) || raw.contains("<feed", ignoreCase = true)
        val parsedJson = if (!isRss && ("json" in mediaType || raw.startsWith("{") || raw.startsWith("["))) {
            runCatching { json.parseToJsonElement(raw) }.getOrNull()
        } else null
        val isHtml = !isRss && ("html" in mediaType || raw.startsWith("<!doctype", true) || raw.startsWith("<html", true))
        val isCsv = !isRss && !isHtml && parsedJson == null && raw.lineSequence().firstOrNull()?.count { it == ',' }?.let { it > 0 } == true
        val normalized = when {
            isRss -> extractRssText(raw)
            isHtml -> raw
                .replace(htmlScriptStyleRegex, " ")
                .replace(htmlTagRegex, " ")
                .replace("&nbsp;", " ")
                .replace("&amp;", "&")
                .replace(whitespaceRegex, " ")
                .trim()
            else -> raw
        }
        require(normalized.isNotBlank()) { "Data source returned no readable content" }
        val format = when {
            isRss -> "RSS / Atom"
            parsedJson != null -> "JSON"
            isCsv -> "CSV"
            isHtml -> "HTML text"
            else -> "Plain text"
        }
        val schema = when {
            isRss -> listOf("title", "link", "summary")
            parsedJson is JsonObject -> parsedJson.keys.sorted().take(32)
            parsedJson is JsonArray -> (parsedJson.firstOrNull() as? JsonObject)?.keys?.sorted()?.take(32).orEmpty()
            isCsv -> normalized.lineSequence().first().split(',').map(String::trim).filter(String::isNotBlank).take(32)
            else -> emptyList()
        }
        val records = when {
            isRss -> rssItemTagRegex.findAll(raw).count().coerceAtLeast(1)
            parsedJson is JsonArray -> parsedJson.size
            isCsv -> (normalized.lineSequence().count() - 1).coerceAtLeast(1)
            else -> 1
        }
        val reader = when (format) {
            "RSS / Atom" -> "HTTP GET -> RSS/Atom -> RawEvent"
            "JSON" -> "HTTP GET -> JSON -> RawEvent"
            "CSV" -> "HTTP GET -> CSV -> RawEvent"
            "HTML text" -> "HTTP GET -> HTML text -> RawEvent"
            else -> "HTTP GET -> text -> RawEvent"
        }
        val sample = redactSecrets(normalized.take(800))
        val outputSchemaJson = when (format) {
            "RSS / Atom" -> "{\"type\":\"array\",\"items\":{\"type\":\"object\",\"properties\":{\"title\":{\"type\":\"string\"},\"link\":{\"type\":\"string\"},\"summary\":{\"type\":\"string\"}}}}"
            "CSV" -> "{\"type\":\"array\",\"items\":{\"type\":\"object\",\"properties\":{${
                schema.joinToString(",") { field -> "\"${jsonEscaped(field)}\":{\"type\":\"string\"}" }
            }}}}"
            "JSON" -> if (schema.isEmpty()) {
                "{\"type\":\"object\"}"
            } else {
                "{\"type\":\"object\",\"properties\":{${
                    schema.joinToString(",") { field -> "\"${jsonEscaped(field)}\":{}" }
                }}}"
            }
            else -> "{\"type\":\"string\"}"
        }
        val connectorId = if (kind == UnifiedDataSourceKind.Rss) "android.rss" else "android.http"
        val operationId = if (kind == UnifiedDataSourceKind.Rss) "android.rss.get" else "android.http.get"
        val contract = DataSourceValidationContract(
            sourceId = sourceId,
            connectorId = connectorId,
            readerDescription = reader,
            format = format,
            schemaFields = schema,
            redactedSample = sample,
            recordCount = records,
            maximumAgeMinutes = maximumAgeMinutes.coerceIn(
                DATA_SOURCE_MINIMUM_AGE_MINUTES,
                DATA_SOURCE_MAXIMUM_AGE_MINUTES
            ),
            validationState = DataSourceValidationState.Verified,
            validatedAt = now,
            observedAt = now
        )
        val sealedContract = contract.copy(
            readRecipe = DataSourceReadRecipe(
                method = DataSourceReadMethod.HttpGet,
                operationId = operationId,
                configurationKeys = listOf("url", "maximumBytes"),
                outputSchemaJson = outputSchemaJson
            )
        )
        return DataSourceReadResult(
            content = normalized,
            contract = sealedContract
        )
    }

    internal fun redactSecrets(text: String): String = secretPattern.replace(text) { match ->
        "${match.groupValues[1]}${match.groupValues[2]}[REDACTED]${match.groupValues[3]}"
    }

    private fun extractRssText(xml: String): String {
        val items = rssItemBlockRegex
            .findAll(xml)
            .take(50)
            .mapNotNull { match ->
                val body = match.groupValues[1]
                val title = extractXmlTag(body, "title")
                val link = extractXmlTag(body, "link")
                val summary = extractXmlTag(body, "description")
                    .ifBlank { extractXmlTag(body, "summary") }
                    .ifBlank { extractXmlTag(body, "content") }
                listOf(title, link, summary).filter { it.isNotBlank() }.joinToString(" — ").takeIf { it.isNotBlank() }
            }
            .toList()
        if (items.isNotEmpty()) return items.joinToString("\n")
        return xml
            .replace(htmlTagRegex, " ")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace(whitespaceRegex, " ")
            .trim()
    }

    private fun extractXmlTag(xml: String, tag: String): String {
        val tagRegex = xmlTagRegexByName[tag] ?: Regex("(?is)<$tag(?:\\s[^>]*)?>(.*?)</$tag>")
        val match = tagRegex.find(xml) ?: return ""
        return match.groupValues[1]
            .replace(xmlCdataRegex, "$1")
            .replace(htmlTagRegex, " ")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace(whitespaceRegex, " ")
            .trim()
    }

    private fun jsonEscaped(value: String): String = buildString(value.length) {
        value.forEach { character ->
            when (character) {
                '\\' -> append("\\\\")
                '"' -> append("\\\"")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> append(character)
            }
        }
    }
}

@Singleton
class AndroidDataSourceReader @Inject constructor(
    private val client: HttpClient
) {
    private val noRedirectClient: HttpClient by lazy {
        client.config { followRedirects = false }
    }

    suspend fun read(source: CustomDataSourceConfig): DataSourceReadResult = when (source.kind) {
        UnifiedDataSourceKind.Sqlite -> readSqlite(source)
        UnifiedDataSourceKind.Git -> readGitRepository(source)
        else -> readHttp(source)
    }

    private suspend fun readSqlite(source: CustomDataSourceConfig): DataSourceReadResult =
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            val location = source.location.trim()
            require(location.isNotBlank() && '\u0000' !in location) { "SQLite database path is required" }
            val file = java.io.File(location)
            require(file.isFile && file.canRead()) { "SQLite database file not found or not readable: $location" }
            val now = System.currentTimeMillis()
            val tables = mutableListOf<String>()
            val contentBuilder = StringBuilder()
            var totalRows = 0
            val db = android.database.sqlite.SQLiteDatabase.openDatabase(
                file.absolutePath,
                null,
                android.database.sqlite.SQLiteDatabase.OPEN_READONLY,
            )
            try {
                db.rawQuery(
                    "SELECT name, sql FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT 32",
                    null,
                ).use { cursor ->
                    while (cursor.moveToNext()) {
                        val tableName = cursor.getString(0) ?: continue
                        val ddl = cursor.getString(1).orEmpty()
                        tables.add(tableName)
                        contentBuilder.append("TABLE ").append(tableName).append('\n')
                        if (ddl.isNotBlank()) contentBuilder.append(ddl).append('\n')
                    }
                }
                for (table in tables.take(12)) {
                    val escaped = table.replace("\"", "\"\"")
                    runCatching {
                        db.rawQuery("SELECT * FROM \"$escaped\" LIMIT 10", null).use { cursor ->
                            val columns = cursor.columnNames
                            if (columns.isNotEmpty()) {
                                contentBuilder.append("\n-- Sample rows from ").append(table).append('\n')
                                contentBuilder.append(columns.joinToString(" | ")).append('\n')
                                while (cursor.moveToNext() && contentBuilder.length < 256_000) {
                                    totalRows += 1
                                    val row = (0 until cursor.columnCount).joinToString(" | ") { idx ->
                                        runCatching { cursor.getString(idx) }.getOrNull().orEmpty().take(120)
                                    }
                                    contentBuilder.append(row).append('\n')
                                }
                            }
                        }
                    }
                }
            } finally {
                db.close()
            }
            val normalized = contentBuilder.toString().trim()
            require(normalized.isNotBlank()) { "SQLite database has no readable tables" }
            val contract = DataSourceValidationContract(
                sourceId = source.id,
                connectorId = "android.sqlite",
                readerDescription = "SQLite READONLY -> Schema & Sample Rows",
                format = "SQLite",
                schemaFields = tables.take(32),
                redactedSample = DataSourceDocumentInspector.redactSecrets(normalized.take(800)),
                recordCount = totalRows.coerceAtLeast(tables.size),
                maximumAgeMinutes = source.maximumAgeMinutes.coerceIn(
                    DATA_SOURCE_MINIMUM_AGE_MINUTES,
                    DATA_SOURCE_MAXIMUM_AGE_MINUTES
                ),
                validationState = DataSourceValidationState.Verified,
                validatedAt = now,
                observedAt = now,
                readRecipe = DataSourceReadRecipe(
                    method = DataSourceReadMethod.DatabaseQuery,
                    operationId = "android.sqlite.read",
                    configurationKeys = listOf("path"),
                    outputSchemaJson = "{\"type\":\"object\"}"
                )
            )
            DataSourceReadResult(content = normalized, contract = contract)
        }

    private suspend fun readGitRepository(source: CustomDataSourceConfig): DataSourceReadResult =
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            val location = source.location.trim()
            require(location.isNotBlank() && '\u0000' !in location) { "Git repository path is required" }
            val dir = java.io.File(location)
            require(dir.isDirectory && dir.canRead()) { "Git repository directory not found or not readable: $location" }
            val now = System.currentTimeMillis()
            val contentBuilder = StringBuilder()
            val indexedFiles = mutableListOf<String>()
            val gitHead = java.io.File(dir, ".git/HEAD")
            if (gitHead.isFile && gitHead.canRead()) {
                contentBuilder.append("HEAD: ").append(gitHead.readText().trim()).append('\n')
            }
            val gitLog = java.io.File(dir, ".git/logs/HEAD")
            if (gitLog.isFile && gitLog.canRead()) {
                val recentCommits = gitLog.readLines().takeLast(20)
                if (recentCommits.isNotEmpty()) {
                    contentBuilder.append("\nRecent Git Activity:\n")
                    recentCommits.forEach { contentBuilder.append(it.take(200)).append('\n') }
                }
            }
            val allowedExtensions = setOf("md", "txt", "rst", "json", "yaml", "yml", "toml")
            dir.walkTopDown()
                .onEnter { child -> child.name != ".git" && child.name != "node_modules" && child.name != "build" && child.name != "target" }
                .filter { it.isFile && it.canRead() && it.extension.lowercase() in allowedExtensions && it.length() <= 128_000L }
                .take(40)
                .forEach { file ->
                    if (contentBuilder.length < 512_000) {
                        val rel = file.relativeTo(dir).path
                        indexedFiles.add(rel)
                        contentBuilder.append("\n--- ").append(rel).append(" ---\n")
                        contentBuilder.append(file.readText(Charsets.UTF_8).take(16_000)).append('\n')
                    }
                }
            val normalized = contentBuilder.toString().trim()
            require(normalized.isNotBlank()) { "Git repository contains no readable documents or commit history" }
            val contract = DataSourceValidationContract(
                sourceId = source.id,
                connectorId = "android.git",
                readerDescription = "Local Git -> Docs & History",
                format = "Git repository",
                schemaFields = indexedFiles.take(32),
                redactedSample = DataSourceDocumentInspector.redactSecrets(normalized.take(800)),
                recordCount = indexedFiles.size.coerceAtLeast(1),
                maximumAgeMinutes = source.maximumAgeMinutes.coerceIn(
                    DATA_SOURCE_MINIMUM_AGE_MINUTES,
                    DATA_SOURCE_MAXIMUM_AGE_MINUTES
                ),
                validationState = DataSourceValidationState.Verified,
                validatedAt = now,
                observedAt = now,
                readRecipe = DataSourceReadRecipe(
                    method = DataSourceReadMethod.DirectoryList,
                    operationId = "android.git.read",
                    configurationKeys = listOf("path"),
                    outputSchemaJson = "{\"type\":\"string\"}"
                )
            )
            DataSourceReadResult(content = normalized, contract = contract)
        }

    private suspend fun readHttp(source: CustomDataSourceConfig): DataSourceReadResult = kotlinx.coroutines.withTimeoutOrNull(20_000) {
        val location = source.location.trim()
        var currentUrl = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            com.nola.core.AndroidMobileWebGuard.validatePublicUrl(location, resolveDns = true)
        }
        var redirects = 0
        while (true) {
            var nextLocation: String? = null
            val result = noRedirectClient.prepareGet(currentUrl.toString()).execute { response ->
                if (response.status.value in 300..399) {
                    val redirectTarget = response.headers[io.ktor.http.HttpHeaders.Location]?.trim()
                    require(!redirectTarget.isNullOrEmpty()) { "Data source redirect missing Location header" }
                    nextLocation = java.net.URL(currentUrl, redirectTarget).toString()
                    null
                } else {
                    require(response.status.isSuccess()) { "Data source returned HTTP ${response.status.value}" }
                    val declaredBytes = response.headers["Content-Length"]?.toLongOrNull()
                    require(declaredBytes == null || declaredBytes <= 1_000_000L) {
                        "Data source response exceeds the 1 MB limit"
                    }
                    // execute scopes the streaming response; never materialize an
                    // unbounded body before enforcing the limit, including chunked data.
                    val bytes = response.bodyAsChannel().readRemaining(limit = 1_000_001L).readBytes()
                    require(bytes.size <= 1_000_000) { "Data source response exceeds the 1 MB limit" }
                    val contentType = response.headers["Content-Type"]
                    val charset = contentType?.let { runCatching { io.ktor.http.ContentType.parse(it).charset() }.getOrNull() } ?: Charsets.UTF_8
                    DataSourceDocumentInspector.inspect(
                        sourceId = source.id,
                        location = source.location,
                        contentType = contentType,
                        rawContent = bytes.toString(charset),
                        maximumAgeMinutes = source.maximumAgeMinutes,
                        kind = source.kind,
                    )
                }
            }
            if (result != null) return@withTimeoutOrNull result
            redirects += 1
            require(redirects <= MAX_DATA_SOURCE_REDIRECTS) { "Data source exceeded redirect limit" }
            val target = requireNotNull(nextLocation) { "Data source redirect missing Location header" }
            currentUrl = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                com.nola.core.AndroidMobileWebGuard.validatePublicUrl(target, resolveDns = true)
            }
        }
        error("Data source request failed")
    } ?: error("Data source request timed out")

    private companion object {
        const val MAX_DATA_SOURCE_REDIRECTS = 5
    }
}

internal data class AutomationSourceChoice(val id: String, val name: String, val localOnly: Boolean)

@Singleton
class AndroidDataSourceRepository @Inject constructor(
    private val store: MemoryProfileDataStore,
    private val reader: AndroidDataSourceReader
) {
    val sources: Flow<List<CustomDataSourceConfig>> = store.profile.map { it.customDataSources }
    val usage: Flow<List<DataSourceUsageRecord>> = store.profile.map { it.dataSourceUsageRecords }

    suspend fun sourceMetadata(): List<CustomDataSourceConfig> = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
        store.dataSources(emptySet())
    }

    suspend fun snapshot(): Pair<List<CustomDataSourceConfig>, List<DataSourceUsageRecord>> {
        val profile = store.getSnapshot()
        return profile.customDataSources to profile.dataSourceUsageRecords
    }

    suspend fun validateAndUpsert(draft: CustomDataSourceConfig): CustomDataSourceConfig {
        require(draft.name.trim().isNotBlank()) { "Data source name is required" }
        val result = reader.read(draft)
        val profile = store.getSnapshot()
        val previous = profile.customDataSources.firstOrNull { it.id == draft.id }
        val saved = draft.copy(
            name = draft.name.trim(),
            validationContract = result.contract,
            cachedContent = result.content,
            lastSuccessfulReadAt = result.contract.observedAt,
            lastError = null,
            createdAt = previous?.createdAt ?: draft.createdAt,
            updatedAt = System.currentTimeMillis()
        )
        store.saveDataSource(saved)
        return store.getSnapshot().customDataSources.first { it.id == saved.id }
    }

    suspend fun delete(sourceId: String) {
        store.deleteDataSource(sourceId)
    }

    suspend fun setEnabled(sourceId: String, enabled: Boolean) {
        store.setDataSourceEnabled(sourceId, enabled)
    }

    suspend fun refreshAll() {
        val profile = store.getSnapshot()
        profile.customDataSources.forEach { source -> refreshSource(source) }
    }

    suspend fun indexSource(sourceId: String): CustomDataSourceConfig {
        val profile = store.getSnapshot()
        val source = requireNotNull(profile.customDataSources.firstOrNull { it.id == sourceId }) {
            "Data source no longer exists"
        }
        return if (source.validationContract == null) {
            validateAndUpsert(source)
        } else {
            val refreshed = store.refreshDataSource(source) { refreshDataSourceContent(source, enabledForRead = true, reader::read) }
            refreshed.lastError?.takeIf { it.isNotBlank() }?.let { error(it) }
            refreshed
        }
    }

    private fun CanonicalDataSourceSelection?.allows(source: CustomDataSourceConfig): Boolean =
        this != null && enabled && sourceRevision == source.canonicalRevision && (usable || shouldRefresh)

    internal fun selectedSources(conversationId: String, cloud: Boolean): List<CustomDataSourceConfig> {
        val selected = store.resolveDataSources(conversationId, cloud).associateBy { it.sourceId }
        return store.dataSources(emptySet()).filter { selected[it.id].allows(it) }
    }

    // Each run gets a new conversation. An opt-in for an existing chat never grants access here.
    internal suspend fun automationChoices(): List<AutomationSourceChoice> =
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            val local = store.resolveDefaultDataSources(disclosesToCloud = false).associateBy { it.sourceId }
            if (local.isEmpty()) return@withContext emptyList()
            val available = store.dataSources(emptySet()).filter { local[it.id].allows(it) }
            if (available.isEmpty()) return@withContext emptyList()
            val cloud = store.resolveDefaultDataSources(disclosesToCloud = true).associateBy { it.sourceId }
            available.map { AutomationSourceChoice(it.id, it.name, !cloud[it.id].allows(it)) }
                .sortedBy { it.name.lowercase() }
        }

    suspend fun sourcesForConversation(
        conversationId: String,
        disclosesToCloud: Boolean,
        sourceId: String? = null,
    ): List<CustomDataSourceConfig> {
        val selections = store.resolveDataSources(conversationId, disclosesToCloud).associateBy { it.sourceId }
        val allowedBeforeRefresh = store.dataSources(emptySet()).filter { source ->
            val selection = selections[source.id]
            (sourceId == null || source.id == sourceId) && selection?.enabled == true && selection.sourceRevision == source.canonicalRevision
        }
        allowedBeforeRefresh.forEach { source ->
            val resolution = selections[source.id]
            if (resolution?.shouldRefresh == true) {
                refreshSource(source, enabledForRead = resolution.enabled)
            }
        }
        val resolved = store.resolveDataSources(conversationId, disclosesToCloud).associateBy { it.sourceId }
        val current = store.dataSources(resolved.filter { (id, row) ->
            (sourceId == null || id == sourceId) && row.enabled && row.usable
        }.keys)
        return current.filter { source ->
            val selection = resolved[source.id]
            (sourceId == null || source.id == sourceId) && selection?.enabled == true && selection.usable &&
                selection.sourceRevision == source.canonicalRevision && source.cachedContent.isNotBlank()
        }
    }

    private suspend fun refreshSource(
        source: CustomDataSourceConfig,
        enabledForRead: Boolean = source.enabled
    ): CustomDataSourceConfig {
        if (!enabledForRead || source.validationContract == null) return source
        return store.refreshDataSource(source) { refreshDataSourceContent(source, enabledForRead, reader::read) }
    }

    suspend fun recordUsage(records: List<DataSourceUsageRecord>) {
        store.recordDataSourceUsage(records)
    }
}
