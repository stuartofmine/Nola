// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.core.NolaJson
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.remote.dto.BotSummaryDto
import com.nola.data.repository.ModelRepository
import dagger.hilt.android.lifecycle.HiltViewModel
import javax.inject.Inject
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*

internal data class BotFields(
    val name: String = "",
    val description: String = "",
    val color: String = NolaIdentityColor.Blue.key,
    val avatar: String? = null,
    val tags: String = "",
    val model: String = "",
    val effort: String = "",
    val permission: String = "",
    val capabilities: JsonObject = JsonObject(emptyMap()),
    val enabled: Boolean = true,
    val showInComposer: Boolean = true,
) {
    fun command(id: String?, revision: Long?) = buildJsonObject {
        put("type", "bot_upsert")
        revision?.let { put("expected_updated_at_ms", it) }
        id?.let { put("id", it) }
        put("name", name.trim())
        put("description", description.trim())
        put("avatar_color", color)
        put("avatar_image", avatar.orEmpty())
        put("tags", JsonArray(tags.split(',', '，').map(String::trim).filter(String::isNotBlank).distinct().map(::JsonPrimitive)))
        put("model_override", model.trim())
        put("reasoning_effort", effort)
        put("permission_profile", permission)
        put("capabilities", capabilities)
        put("enabled", enabled)
        put("show_in_composer", showInComposer)
    }
}

internal enum class BotDocument(val fileName: String, val field: String) {
    Soul("soul.md", "soul_md"), Agents("agents.md", "agents_md"), Memory("memory.md", "memory_md"),
}

internal data class BotDraft(
    val fields: BotFields = BotFields(),
    val docs: Map<BotDocument, String> = emptyMap(),
    val revision: Long? = null,
) {
    fun withDoc(doc: BotDocument, content: String) = copy(docs = docs + (doc to content))

    companion object {
        fun decode(id: String, payload: JsonObject): BotDraft {
            val raw = payload.getValue("bot").jsonObject
            val row = NolaJson.Wire.decodeFromJsonElement<BotSummaryDto>(raw)
            check(row.id == id)
            val docs = payload.getValue("docs").jsonObject
            return BotDraft(
                BotFields(
                    name = row.name, description = row.description, avatar = row.avatarImage,
                    color = NolaIdentityColor.fromCore(row.avatarColor).key, tags = row.tags.joinToString(", "),
                    model = row.modelOverride.orEmpty(), effort = row.reasoningEffort.orEmpty(),
                    permission = row.permissionProfile.orEmpty(), enabled = row.enabled, showInComposer = row.showInComposer,
                    capabilities = raw["capabilities"] as? JsonObject ?: JsonObject(emptyMap()),
                ),
                BotDocument.entries.associateWith { requireNotNull(docs.str(it.field)) },
                row.updatedAtMs,
            )
        }
    }
}

internal data class BotDocConflict(val doc: BotDocument, val latest: String)
internal enum class BotEditorResult { Saved, Deleted }

/** Only drafts and presentation state live here. Core owns persisted Bot fields and documents. */
@HiltViewModel
internal class BotEditorViewModel @Inject constructor(
    private val runtime: AndroidApplicationRuntime,
    private val models: ModelRepository,
) : ViewModel() {
    var session by mutableStateOf<String?>(null)
        private set
    private var owner: String? = null
    private var loadJob: Job? = null
    private var modelJob: Job? = null

    var draft by mutableStateOf(BotDraft())
        private set
    var original by mutableStateOf<BotDraft?>(null)
        private set
    var loading by mutableStateOf(true)
        private set
    var saving by mutableStateOf(false)
        private set
    var errorKey by mutableStateOf<String?>(null)
        private set
    var conflict by mutableStateOf<BotDocConflict?>(null)
        private set
    var modelChoices by mutableStateOf(emptyList<Pair<String, String>>())
        private set
    var catalogFailed by mutableStateOf(false)
        private set
    var result by mutableStateOf<BotEditorResult?>(null)
        private set
    val dirty get() = original != null && original != draft

    fun open(key: String, id: String?) {
        if (session == key && owner == id) return
        session = key
        owner = id
        draft = BotDraft()
        original = null
        modelChoices = emptyList()
        conflict = null
        result = null
        saving = false
        load()
        loadModels()
    }

    fun close(key: String) {
        if (session != key || saving) return
        loadJob?.cancel()
        modelJob?.cancel()
        session = null
        owner = null
        draft = BotDraft()
        original = null
        conflict = null
        result = null
    }

    fun load() {
        if (original != null || saving) return
        loadJob?.cancel()
        val id = owner
        errorKey = null
        loading = id != null
        if (id == null) {
            original = draft
            return
        }
        loadJob = viewModelScope.launch {
            try {
                draft = withContext(Dispatchers.IO) {
                    val value = runtime.executeQuery(buildJsonObject { put("type", "bot_get"); put("id", id) })
                    BotDraft.decode(id, value.jsonObject)
                }
                original = draft
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                errorKey = "loadFailed"
            }
            loading = false
        }
    }

    /** Another module changed this Bot. Take its new values unless there are edits to keep. */
    fun refreshUnedited() {
        val id = owner ?: return
        val shown = original ?: return
        if (saving || dirty || conflict != null) return
        viewModelScope.launch {
            val latest = try {
                withContext(Dispatchers.IO) {
                    BotDraft.decode(id, runtime.executeQuery(buildJsonObject { put("type", "bot_get"); put("id", id) }).jsonObject)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) { return@launch }
            if (owner == id && original == shown && !dirty && !saving) { draft = latest; original = latest }
        }
    }

    fun loadModels() {
        modelJob?.cancel()
        catalogFailed = false
        modelJob = viewModelScope.launch {
            try {
                modelChoices = models.botModelChoices()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                catalogFailed = true
            }
        }
    }

    suspend fun capabilities(): JsonObject {
        val id = owner
        return withContext(Dispatchers.IO) {
            runtime.executeQuery(buildJsonObject {
                put("type", "bot_capability_catalog")
                if (id != null) put("bot_id", id)
            }).jsonObject
        }
    }

    fun edit(fields: BotFields) {
        if (!saving) draft = draft.copy(fields = fields)
    }

    fun editDoc(doc: BotDocument, text: String) {
        if (!saving) draft = draft.withDoc(doc, text)
    }

    fun resolve(keepDraft: Boolean?) {
        val current = conflict ?: return
        if (keepDraft != null) {
            original = original?.withDoc(current.doc, current.latest)
            if (!keepDraft) editDoc(current.doc, current.latest)
        }
        conflict = null
    }

    fun remove() {
        val id = owner ?: return
        if (saving || original == null) return
        saving = true
        errorKey = null
        val key = session
        viewModelScope.launch {
            try {
                withContext(Dispatchers.IO) {
                    runtime.execute(buildJsonObject { put("type", "bot_delete"); put("id", id) })
                }
                if (session == key) result = BotEditorResult.Deleted
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (session == key) errorKey = "removeFailed"
            } finally {
                if (session == key) saving = false
            }
        }
    }

    private suspend fun commitDocument(id: String, doc: BotDocument, content: String, previous: String): BotDocConflict? =
        withContext(Dispatchers.IO) {
            try {
                runtime.execute(buildJsonObject {
                    put("type", "bot_doc_write")
                    put("bot_id", id)
                    put("doc", doc.fileName)
                    put("content", content)
                    put("expected_content", previous)
                })
                null
            } catch (rejection: AndroidApplicationRuntime.RejectedMutation) {
                if (rejection.code != "revision_conflict") throw rejection
                val current = runtime.executeQuery(buildJsonObject {
                    put("type", "bot_doc_read")
                    put("bot_id", id)
                    put("doc", doc.fileName)
                }).jsonObject
                BotDocConflict(doc, requireNotNull(current.str("content")))
            }
        }

    fun save() {
        val baseline = original ?: return
        val snapshot = draft
        val id = owner
        val key = session
        if (saving || conflict != null || !dirty || snapshot.fields.name.isBlank()) return
        saving = true
        errorKey = null
        viewModelScope.launch {
            try {
                if (id != null) {
                    for ((doc, text) in snapshot.docs) {
                        val previous = baseline.docs.getValue(doc)
                        if (text == previous) continue
                        val changed = commitDocument(id, doc, text, previous)
                        if (session != key) return@launch
                        if (changed != null) {
                            conflict = changed
                            return@launch
                        }
                        original = original?.withDoc(doc, text)
                    }
                }
                if (snapshot.fields != baseline.fields) {
                    withContext(Dispatchers.IO) { runtime.execute(snapshot.fields.command(id, baseline.revision)) }
                }
                if (session == key) result = BotEditorResult.Saved
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (rejection: AndroidApplicationRuntime.RejectedMutation) {
                if (session == key) errorKey = if (rejection.code == "revision_conflict") "settingsChanged" else "saveFailed"
            } catch (_: Exception) {
                if (session == key) errorKey = "saveFailed"
            } finally {
                if (session == key) saving = false
            }
        }
    }
}
