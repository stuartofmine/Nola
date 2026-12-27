// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import com.nola.core.NolaJson
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*

/** One projection per Core database. Only acknowledged values reach the list. */
internal class ConversationDirectoryPreferences(private val runtime: AndroidApplicationRuntime) {
    companion object {
        const val ARCHIVE_DAYS = "conversations.auto_archive_days"
    }

    data class Snapshot(val days: Int, val revision: Long?)
    private val lock = Mutex()
    private val confirmed = MutableStateFlow<Snapshot?>(null)
    val settings = confirmed.asStateFlow()

    private fun decode(setting: CanonicalProductSetting?): Snapshot {
        if (setting == null) return Snapshot(CorePresentationPolicy.autoArchiveDefault, null)
        val parsed = NolaJson.Default.parseToJsonElement(setting.valueJson)
        val value = if (parsed is JsonObject) {
            require((parsed["schemaVersion"] ?: parsed["schema_version"])?.jsonPrimitive?.intOrNull == 1)
            parsed.getValue("value")
        } else parsed
        val days = value.jsonPrimitive.int.coerceIn(CorePresentationPolicy.autoArchiveRange)
        return Snapshot(days, setting.revision)
    }

    suspend fun refresh(): Snapshot = withContext(Dispatchers.IO) {
        lock.withLock { decode(runtime.productSetting(ARCHIVE_DAYS)).also { confirmed.value = it } }
    }

    suspend fun save(days: Int, original: Snapshot): Snapshot = withContext(NonCancellable + Dispatchers.IO) {
        lock.withLock {
            val value = days.coerceIn(CorePresentationPolicy.autoArchiveRange)
            val saved = runtime.putProductSettingChecked(ARCHIVE_DAYS, value.toString(), original.revision)
            decode(saved).also { confirmed.value = it }
        }
    }
}
