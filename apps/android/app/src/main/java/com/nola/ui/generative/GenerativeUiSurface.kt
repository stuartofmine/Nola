package com.nola.ui.generative

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalContext
import com.nola.R
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import com.nola.data.local.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import java.util.UUID

/** Stable semantic ownership for accessibility tooling and real UI acceptance. */
val UiSurfaceIdentitySemantics = SemanticsPropertyKey<UiSurfaceIdentity>("UiSurfaceIdentity")

/** Called when the reader uses an interface. The chat keeps it in place while the reply goes on below. */
val LocalUiSurfaceUsed = staticCompositionLocalOf<() -> Unit> { {} }

sealed interface UiSubmissionOutcome {
    data class Committed(val receipt: UiInteractionReceipt) : UiSubmissionOutcome
    data class Rejected(val message: String) : UiSubmissionOutcome
    data class Unknown(val message: String) : UiSubmissionOutcome
}

/** Mount under key(snapshot.identity). Revision changes retain focus and drafts. */
@Composable
fun GenerativeUiSurface(
    snapshot: UiSnapshot,
    submit: suspend (UiSubmission) -> UiSubmissionOutcome,
    accepted: (UiInteractionReceipt) -> Unit,
    restore: suspend (UiSurfaceIdentity) -> UiSubmission? = { null },
    preview: (suspend (UiPreviewInput) -> UiPreview)? = null,
) {
    key(snapshot.identity) { SurfaceContent(snapshot, submit, accepted, restore, preview) }
}

@Composable
private fun SurfaceContent(
    arrived: UiSnapshot,
    submit: suspend (UiSubmission) -> UiSubmissionOutcome,
    accepted: (UiInteractionReceipt) -> Unit,
    restore: suspend (UiSurfaceIdentity) -> UiSubmission?,
    preview: (suspend (UiPreviewInput) -> UiPreview)?,
) {
    val context = LocalContext.current
    val used by rememberUpdatedState(LocalUiSurfaceUsed.current)
    // The answer to a click is shown at once, also when the chat has not read it yet.
    var answered by remember { mutableStateOf<UiSnapshot?>(null) }
    val newest by rememberUpdatedState(arrived)
    val current = { answered?.takeIf { it.revision > newest.revision } ?: newest }
    val snapshot = answered?.takeIf { it.revision > arrived.revision } ?: arrived
    var restoreAttempt by remember { mutableIntStateOf(0) }
    var restoreFailed by remember { mutableStateOf(false) }
    val composing = remember { mutableStateMapOf<String, Boolean>() }
    val maximumDialogHeight = (LocalConfiguration.current.screenHeightDp * 0.85f).dp
    val editing = remember(snapshot.identity) {
        if (snapshot.phase != UiSurfacePhase.ReadOnly && snapshot.phase != UiSurfacePhase.Deleted) UiDraftSession.forSurface(snapshot.identity) else UiDraftState()
    }
    val drafts = editing.drafts
    var draftRevision by editing.revision
    var pending by remember { mutableStateOf(false) }
    var restoring by remember { mutableStateOf(snapshot.phase == UiSurfacePhase.Ready || snapshot.phase == UiSurfacePhase.Pending) }
    var unresolved by editing.unresolved
    var failure by remember { mutableStateOf<String?>(null) }
    var modal by remember { mutableStateOf<String?>(null) }
    DisposableEffect(snapshot.identity) {
        onDispose { UiDraftSession.releaseIfEmpty(snapshot.identity, editing) }
    }
    val scope = rememberCoroutineScope()
    val currentRestore by rememberUpdatedState(restore)
    val currentSubmit by rememberUpdatedState(submit)
    val currentAccepted by rememberUpdatedState(accepted)
    val currentPreview by rememberUpdatedState(preview)
    var draftGeneration by editing.generation
    var candidate by remember { mutableStateOf<UiPreview?>(null) }
    var previewFailure by remember { mutableStateOf<String?>(null) }
    var previewRetry by remember { mutableIntStateOf(0) }
    /** A click that waits for Core to answer what the last edit means. */
    var waiting by remember { mutableStateOf<UiActionRef?>(null) }
    // The last answer stays until the next one arrives. Going back to the saved state on every key
    // would hide fields that exist only because of an edit, and the cursor in them.
    val rendered = {
        val saved = current()
        candidate?.snapshot?.takeIf { drafts.isNotEmpty() && previewFailure == null && saved.phase == UiSurfacePhase.Ready && it.identity == saved.identity } ?: saved
    }
    // If the question failed, the click goes to Core all the same and gets its answer there.
    val actionsReady = { preview == null || drafts.isEmpty() || previewFailure != null || candidate?.let { it.base_revision == current().revision && it.draft_generation == draftGeneration } == true }
    val renderedSnapshot = rendered()
    LaunchedEffect(snapshot.revision, snapshot.phase, pending) { if (!pending) editing.follow(current(), composing.isNotEmpty()) }
    val question by remember {
        derivedStateOf {
            val saved = current()
            if (drafts.isEmpty() || composing.isNotEmpty() || unresolved != null || pending || restoring || saved.phase != UiSurfacePhase.Ready || draftRevision != saved.revision) null
            else saved to UiPreviewInput(saved.identity, saved.revision, editing.edits(), draftGeneration)
        }
    }
    // One question at a time, then the newest. Typing fast neither floods Core nor leaves the view behind.
    LaunchedEffect(previewRetry) {
        snapshotFlow { question }.filterNotNull().conflate().collect { asked ->
            val (saved, input) = asked
            val ask = currentPreview ?: return@collect
            try {
                val result = ask(input)
                result.requireMatches(input, saved)
                if (drafts.isNotEmpty() && !pending) { candidate = result; previewFailure = null }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (error: Exception) {
                // While a reply arrives, Core is often one version ahead. That version is on its way.
                val moved = withTimeoutOrNull(800) { snapshotFlow { question }.first { it != asked } }
                if (moved == null && question == asked) { waiting = null; previewFailure = error.message ?: context.getString(R.string.ui_preview_failed) }
            }
        }
    }
    LaunchedEffect(snapshot.identity, restoreAttempt) {
        if (restoring) {
            restoreFailed = false
            try {
                currentRestore(snapshot.identity)?.let { editing.restore(it, snapshot.identity) }
                restoring = false
                failure = null
            }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (error: Exception) { restoreFailed = true; failure = error.message ?: context.getString(R.string.ui_restore_failed) }
        }
    }
    val enabled = !pending && unresolved == null && snapshot.phase == UiSurfacePhase.Ready
    val deliver: (UiSubmission) -> Unit = { input ->
        if (!pending && input.interaction.identity == arrived.identity) {
            pending = true
            failure = null
            // Retain before transport, including while the coroutine is cancelled.
            unresolved = input
            scope.launch {
                try {
                    val result = currentSubmit(input)
                    if (input.interaction.identity == arrived.identity) when (result) {
                        is UiSubmissionOutcome.Committed -> {
                            if (result.receipt.snapshot.identity == arrived.identity) {
                                editing.clear()
                                candidate = null
                                unresolved = null
                                answered = result.receipt.snapshot
                                currentAccepted(result.receipt)
                            } else failure = context.getString(R.string.ui_receipt_owner_mismatch)
                        }
                        is UiSubmissionOutcome.Rejected -> { unresolved = null; failure = result.message }
                        is UiSubmissionOutcome.Unknown -> failure = result.message
                    }
                } catch (cancelled: CancellationException) {
                    if (unresolved === input) unresolved = null
                    throw cancelled
                } catch (error: Exception) {
                    failure = error.message ?: context.getString(R.string.ui_submission_unconfirmed)
                } finally { pending = false }
            }
        }
    }
    // The click before this one, or the last edit, may have taken the button away.
    val stillThere = { action: UiActionRef ->
        rendered().nodes[action.instance_id]?.let { it.props["disabled"] != JsonPrimitive(true) && it.validation_errors.isEmpty() } == true
    }
    // Nothing leaves the chat, so nothing has to be locked or kept for later. Clicks go one after another, and each one counts.
    val clicks = remember { Mutex() }
    val clickLocal: (UiActionRef) -> Unit = { action ->
        scope.launch {
            clicks.withLock {
                val saved = current()
                if (saved.phase != UiSurfacePhase.Ready || !stillThere(action)) return@withLock
                val sent = drafts.toMap()
                val result = try {
                    currentSubmit(UiSubmission(UiInteraction(saved.identity, saved.revision, editing.edits(), action), UUID.randomUUID().toString(), System.currentTimeMillis()))
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (error: Exception) { UiSubmissionOutcome.Unknown(error.message ?: context.getString(R.string.ui_submission_unconfirmed)) }
                when (result) {
                    is UiSubmissionOutcome.Committed -> {
                        failure = null
                        // What was typed during the click stays.
                        sent.forEach { (key, value) -> if (drafts[key] === value) { drafts.remove(key); editing.before.remove(key) } }
                        draftRevision = if (drafts.isEmpty()) null else result.receipt.snapshot.revision
                        draftGeneration += 1
                        if (drafts.isEmpty()) { candidate = null; previewFailure = null }
                        answered = result.receipt.snapshot
                        currentAccepted(result.receipt)
                    }
                    is UiSubmissionOutcome.Rejected -> failure = result.message
                    is UiSubmissionOutcome.Unknown -> failure = result.message
                }
            }
        }
    }
    val dispatch: (UiActionRef) -> Unit = { action ->
        used()
        val saved = current()
        if (!enabled) Unit
        else if (action.local) clickLocal(action)
        else if (composing.isNotEmpty()) failure = context.getString(R.string.ui_finish_composition)
        else if (draftRevision != null && draftRevision != saved.revision) failure = context.getString(R.string.ui_edit_review_version)
        else if (restoring || !actionsReady()) waiting = action
        else deliver(UiSubmission(UiInteraction(saved.identity, saved.revision, editing.edits(), action), UUID.randomUUID().toString(), System.currentTimeMillis()))
    }
    LaunchedEffect(waiting, restoring, candidate, previewFailure, draftRevision, snapshot.revision) {
        val action = waiting ?: return@LaunchedEffect
        if (!restoring && actionsReady()) { waiting = null; if (stillThere(action)) dispatch(action) }
    }
    val render: @Composable (String) -> Unit = { id ->
        GenerativeUiNode(id, renderedSnapshot, enabled,
            value = { node, binding, committed -> if (snapshot.phase == UiSurfacePhase.Ready) drafts[node to binding] ?: committed else committed },
            edit = { node, binding, value ->
                if (enabled && rendered().nodes[node]?.bindings?.containsKey(binding) == true) {
                    used()
                    val saved = current()
                    if (draftRevision == null) draftRevision = saved.revision
                    editing.before.getOrPut(node to binding) { saved.nodes[node]?.props?.get(binding) }
                    drafts[node to binding] = value
                    draftGeneration += 1
                    previewFailure = null
                }
            }, dispatch = dispatch, present = { id -> if (modal == null) modal = id },
            composition = { id, active ->
                if ((composing[id] == true) != active) {
                    if (active) composing[id] = true else composing.remove(id)
                    draftGeneration += 1
                }
            })
    }
    Column(Modifier.onFocusChanged { if (it.hasFocus) used() }.semantics { this[UiSurfaceIdentitySemantics] = snapshot.identity },
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        when (snapshot.phase) {
            UiSurfacePhase.Pending -> Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                Text(context.getString(R.string.ui_surface_pending))
            }
            UiSurfacePhase.Deleted -> Text(context.getString(R.string.ui_surface_deleted))
            else -> renderedSnapshot.root_instance_id?.let { render(it) }
                ?: snapshot.summary.takeIf { it.isNotEmpty() }?.let { Text(it) }
        }
        if (pending) LinearProgressIndicator(Modifier.fillMaxWidth())
        failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (restoreFailed) TextButton(onClick = { restoreAttempt += 1 }) {
            Text(context.getString(R.string.ui_restore_retry))
        }
        previewFailure?.let { message ->
            Text(message, color = MaterialTheme.colorScheme.error)
            TextButton(enabled = enabled && composing.isEmpty(), onClick = {
                if (editing.revalidate(current(), !enabled || composing.isNotEmpty())) {
                    previewFailure = null
                    previewRetry += 1
                } else {
                    failure = context.getString(R.string.ui_edit_preserved)
                }
            }) { Text(context.getString(R.string.ui_revalidate)) }
        }
        if (!pending && unresolved == null && drafts.isNotEmpty() && (failure != null || draftRevision != snapshot.revision)) {
            TextButton(onClick = { editing.clear(); candidate = null; previewFailure = null; failure = null }) {
                Text(context.getString(R.string.ui_discard_edits))
            }
        }
        if (snapshot.phase == UiSurfacePhase.Ready || snapshot.phase == UiSurfacePhase.Pending) unresolved?.let { input -> TextButton(enabled = !pending, onClick = { deliver(input) }) { Text(context.getString(R.string.ui_check_submission)) } }
    }
    LaunchedEffect(snapshot.identity, snapshot.phase, renderedSnapshot.nodes.keys) {
        if (snapshot.phase != UiSurfacePhase.Ready || modal !in renderedSnapshot.nodes) modal = null
    }
    modal?.let { id ->
        Dialog(onDismissRequest = { modal = null }) {
            com.nola.ui.adaptive.KeepDialogOffFold()
            Surface(
                shape = com.nola.ui.components.NolaDialogTokens.shape,
                color = com.nola.ui.components.NolaDialogTokens.containerColor,
                border = androidx.compose.foundation.BorderStroke(1.dp, com.nola.ui.components.NolaDialogTokens.borderColor),
                tonalElevation = 0.dp,
            ) {
                Column(Modifier.heightIn(max = maximumDialogHeight)) {
                    Row(
                        Modifier.fillMaxWidth().padding(start = 20.dp, top = 12.dp, end = 20.dp),
                        horizontalArrangement = Arrangement.End,
                    ) {
                        TextButton(onClick = { modal = null }) { Text(context.getString(R.string.common_close)) }
                    }
                    Column(
                        Modifier
                            .weight(1f, fill = false)
                            .verticalScroll(rememberScrollState())
                            .padding(start = 20.dp, end = 20.dp, bottom = 20.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        renderedSnapshot.nodes[id]?.slots?.get("content").orEmpty().forEach { render(it) }
                    }
                }
            }
        }
    }
}
