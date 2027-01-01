package com.nola.ui.generative

import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableLongStateOf
import com.nola.data.local.UiSnapshot
import com.nola.data.local.UiSurfacePhase
import com.nola.data.local.UiSubmission
import com.nola.data.local.UiSurfaceIdentity
import com.nola.data.local.UiEdit
import kotlinx.serialization.json.JsonElement

/** Process-lifetime UI editing buffers, isolated by the complete Core identity.
 * No committed data is owned here, and form values are never written to disk. */
internal class UiDraftState {
    val drafts = mutableStateMapOf<Pair<String, String>, JsonElement>()
    /** What each edited field held when it was first changed. A field that only an edit made visible held nothing. */
    val before = HashMap<Pair<String, String>, JsonElement?>()
    val generation = mutableLongStateOf(1)
    val revision = mutableStateOf<Long?>(null)
    val unresolved = mutableStateOf<UiSubmission?>(null)

    fun restore(submission: UiSubmission, identity: UiSurfaceIdentity) {
        require(submission.interaction.identity == identity) { "Pending submission belongs to another form" }
        clear()
        submission.interaction.edits.forEach { edit ->
            when (edit) {
                is UiEdit.Set -> drafts[edit.instance_id to edit.binding] = edit.value
                is UiEdit.Delete -> Unit // This renderer only edits advertised scalar values.
            }
        }
        revision.value = submission.interaction.expected_surface_revision
        unresolved.value = submission
        generation.longValue += 1
    }

    fun edits(): List<UiEdit> = drafts.map { (key, value) -> UiEdit.Set(key.first, key.second, value) }
    fun clear() { drafts.clear(); before.clear(); revision.value = null }

    private fun missing(snapshot: UiSnapshot) = drafts.keys.any { key -> snapshot.nodes[key.first]?.bindings?.containsKey(key.second) != true && before[key] != null }

    /** The reply went on and left the edited fields alone, so the edits simply belong to the new version. */
    fun follow(snapshot: UiSnapshot, busy: Boolean) {
        if (drafts.isEmpty() || unresolved.value != null || snapshot.phase != UiSurfacePhase.Ready || revision.value == snapshot.revision || missing(snapshot)) return
        fun now(key: Pair<String, String>) = snapshot.nodes[key.first]?.props?.get(key.second)
        if (!busy && drafts.keys.any { now(it) != before[it] }) return
        drafts.keys.forEach { before[it] = now(it) }
        revision.value = snapshot.revision
        generation.longValue += 1
    }

    /** Explicit user confirmation retains values; Core still validates the draft. */
    fun revalidate(snapshot: UiSnapshot, blocked: Boolean): Boolean {
        if (blocked || unresolved.value != null || snapshot.phase != UiSurfacePhase.Ready) return false
        if (missing(snapshot)) return false
        drafts.keys.forEach { before[it] = snapshot.nodes[it.first]?.props?.get(it.second) }
        revision.value = snapshot.revision
        generation.longValue += 1
        return true
    }
}

internal object UiDraftSession {
    private const val MAX_ENTRIES = 64
    private val entries = LinkedHashMap<UiSurfaceIdentity, UiDraftState>(16, 0.75f, true)

    @Synchronized
    fun forSurface(identity: UiSurfaceIdentity): UiDraftState {
        entries[identity]?.let { return it }
        val created = UiDraftState()
        entries[identity] = created
        evictIfNeeded(identity)
        return created
    }

    @Synchronized
    fun releaseIfEmpty(identity: UiSurfaceIdentity, state: UiDraftState) {
        if (state.drafts.isEmpty() && state.unresolved.value == null && entries[identity] === state) {
            entries.remove(identity)
        }
    }

    private fun evictIfNeeded(protectedKey: UiSurfaceIdentity) {
        val iterator = entries.entries.iterator()
        while (entries.size > MAX_ENTRIES && iterator.hasNext()) {
            val eldest = iterator.next()
            if (eldest.key != protectedKey) {
                iterator.remove()
            }
        }
    }
}
