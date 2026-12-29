// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import com.nola.core.NolaJson
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.domain.model.ModelInfo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.put

/**
 * The model a new chat starts with. Core keeps it, so experts, Bots and
 * automations that follow the default use the same one. Only a paired computer
 * or a model file on this phone stays here: Core has no profile for them.
 */
internal class AppDefaultModel(private val prefs: PreferenceDataStore, private val runtime: AndroidApplicationRuntime) {
    suspend fun current(models: List<ModelInfo>): ModelInfo? = withContext(Dispatchers.IO) {
        prefs.takeSavedProfileDefault()?.let { id -> if (runtime.productSetting(KEY) == null) save(id) }
        if (prefs.hasDeviceDefault()) return@withContext prefs.deviceDefault(models)
        val id = profileId() ?: return@withContext null
        models.firstOrNull { it.source == ModelInfo.ModelSource.Cloud && it.profileId == id }
    }

    suspend fun choose(model: ModelInfo) = withContext(Dispatchers.IO) {
        if (model.source != ModelInfo.ModelSource.Cloud) return@withContext prefs.saveDeviceDefault(model)
        save(requireNotNull(model.profileId))
        prefs.clearDeviceDefault()
    }

    /** The chosen model is gone or stopped. A choice of another kind stays. */
    suspend fun forget(source: ModelInfo.ModelSource) = withContext(Dispatchers.IO) {
        if (source != ModelInfo.ModelSource.Cloud) prefs.clearDeviceDefault()
        else if (!prefs.hasDeviceDefault()) runtime.deleteProductSetting(KEY)
    }

    private fun profileId(): String? = runtime.productSetting(KEY)?.let { setting ->
        val selection = (NolaJson.Default.parseToJsonElement(setting.valueJson) as? JsonObject)?.get("selection") as? JsonObject
        (selection?.get("profile_id") as? JsonPrimitive)?.contentOrNull
    }

    private fun save(id: String) {
        val value = buildJsonObject {
            put("version", 1)
            put("selection", buildJsonObject { put("kind", "profile"); put("profile_id", id) })
        }.toString()
        runtime.putProductSettingChecked(KEY, value, runtime.productSetting(KEY)?.revision)
    }

    private companion object { const val KEY = "chat.default_model" }
}
