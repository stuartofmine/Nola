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
    val generation = mutableLongStateOf(1)
    val revision = mutableStateOf<Long?>(null)
    val unresolved = mutableStateOf<UiSubmission?>(null)

    fun restore(submission: UiSubmission, identity: UiSurfaceIdentity) {
        require(submission.interaction.identity == identity) { "Pending submission belongs to another form" }
        drafts.clear()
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

    /** Explicit user confirmation retains values; Core still validates the draft. */
    fun revalidate(snapshot: UiSnapshot, blocked: Boolean): Boolean {
        if (blocked || unresolved.value != null || snapshot.phase != UiSurfacePhase.Ready) return false
        if (drafts.keys.any { (node, binding) -> snapshot.nodes[node]?.bindings?.containsKey(binding) != true }) return false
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
