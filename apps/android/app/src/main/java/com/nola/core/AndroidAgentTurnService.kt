package com.nola.core

import android.content.Context
import com.nola.data.local.*
import com.nola.data.local.datastore.*
import com.nola.data.repository.ModelRepository
import com.nola.data.repository.ScheduledActionRepository
import com.nola.util.DiagnosticLog
import com.nola.domain.model.*
import com.nola.llm.ActiveModel
import com.nola.llm.local.DeviceModelStore
import com.nola.llm.provider.LocalLlamaProvider
import dagger.hilt.android.qualifiers.ApplicationContext
import java.util.concurrent.atomic.AtomicBoolean
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.*

/**
 * The model of one turn. For a model that runs on this phone also how to ask exactly this one,
 * whatever is loaded meanwhile.
 */
class AndroidTurnModel internal constructor(
    val model: ModelInfo, internal val route: JsonObject, internal val answer: (suspend (ModelInput) -> String)? = null,
)

data class AndroidAgentTurnRequest(
    val model: AndroidTurnModel, val sessionId: String, val input: String,
    val inputOrigin: DeviceAgentInputOrigin = DeviceAgentInputOrigin.INTERACTIVE_USER,
    /** Text that only this run gets, for example a page that its schedule reads. */
    val reference: String? = null,
    val attachments: List<ModelAttachment> = emptyList(), val canonicalTurn: AndroidCanonicalTurnDescriptor,
    val planMode: Boolean? = null,
    val goalInstruction: JsonObject? = null,
)

class AndroidAgentTurnHandle internal constructor(
    internal val coreSessionId: String, val events: Flow<DeviceAgentCoordinatorEvent>,
    private val coreCancelledFlag: AtomicBoolean, private val interactionBridge: CoreTurnInteractionBridge = CoreTurnInteractionBridge(),
    private val cancelCore: () -> Unit = {},
) {
    suspend fun resolvePermission(decision: AndroidAgentPermissionDecision) = interactionBridge.resolve(decision)
    fun requestCancellation(reason: String = "user_requested"): Boolean {
        if (!coreCancelledFlag.compareAndSet(false, true)) return true
        // Signal the native owner first. Waking an approval waiter before that could
        // otherwise submit a denial and persist "failed" for a cancelled call.
        try { cancelCore() } finally { interactionBridge.cancelAll() }
        return true
    }
}

private const val FOLLOW_INTERVAL_MS = 120L

@Singleton
class AndroidAgentTurnService @Inject constructor(
    private val activeModel: ActiveModel, private val modelRepository: ModelRepository,
    private val modelParametersStore: ModelParametersStore, private val preferences: PreferenceDataStore,
    private val localLlamaProvider: LocalLlamaProvider,
    private val deviceModelStore: DeviceModelStore,
    internal val dataTools: AndroidConversationDataTools,
    private val applicationRuntime: AndroidApplicationRuntime, private val automations: ScheduledActionRepository,
    private val notices: com.nola.notifications.CoreNotices,
    @ApplicationContext context: Context,
) {
    internal val permissionBroker = AndroidAgentPermissionBroker(context)
    internal val hostExecutor = AndroidAgentHostExecutor(context)
    private val applicationContext = context.applicationContext
    private val defaultModel = com.nola.data.local.AppDefaultModel(preferences, applicationRuntime)

    private fun localMainContext(id: String): Boolean {
        val record = applicationRuntime.loadConversationHeader(id) ?: return false
        return applicationRuntime.conversationSourceOwner(id) == ConversationSourceOwner.Local &&
            record.settingsJson?.let { NolaJson.Default.parseToJsonElement(it).jsonObject["agentRoomOwner"] } !is JsonObject &&
            applicationRuntime.loadConversationProjectionWindowV1(id, limit = 1).projection.taskChildOwner == null
    }

    suspend fun start(request: AndroidAgentTurnRequest): AndroidAgentTurnHandle {
        check(CoreAgentTurnClient.isAvailable) { "Rust Core agent turn runtime is unavailable" }
        if (request.canonicalTurn.mainExpertSelection != null) require(localMainContext(request.canonicalTurn.conversationId))
        val planMode = request.planMode ?: runCatching { applicationRuntime.conversationRuntimeSnapshot(request.canonicalTurn.conversationId).control.planMode }.getOrDefault(false)
        val started = AndroidCoreAgentTurnRunner.startTurn(
            permissionBroker, dataTools, applicationRuntime, hostExecutor, request, planMode,
        )
        return AndroidAgentTurnHandle(
            request.canonicalTurn.conversationId,
            flow {
                notices.during { emitAll(started.events) }
                // The turn may have written an automation while the app is in the background.
                try {
                    automations.sync()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    DiagnosticLog.w("ScheduledActions", "Automations could not be followed after a turn", error)
                }
            },
            started.cancelledFlag, started.interactionBridge,
        ) { started.sessionRef.get()?.cancel() }
    }

    /**
     * A turn that this screen did not start, for example a scheduled task. Core runs it. Its reply is shown
     * as it grows, and Stop reaches it, both by its identity only.
     */
    fun follow(turn: AndroidCanonicalTurnDescriptor): AndroidAgentTurnHandle {
        val stopped = AtomicBoolean(false)
        fun ask(type: String, fields: JsonObjectBuilder.() -> Unit = {}) = applicationRuntime.executeQuery(buildJsonObject {
            put("type", type); put("conversation_id", turn.conversationId); put("run_id", turn.submissionId); fields()
        })
        val events = flow {
            var shown: JsonElement? = null
            var asked = false
            while (true) {
                if (stopped.get() && !asked) {
                    asked = true
                    applicationRuntime.execute(stopRunCommand(turn.conversationId, turn.submissionId, turn.assistantMessageId))
                }
                // Read before its last text, so that nothing is missed at the end.
                val running = (ask("active_run") as? JsonObject)?.str("run_id") == turn.submissionId
                val heads = ask("local_run_assistant_journal_heads").jsonArray
                if (heads.isNotEmpty() && heads != shown) {
                    shown = heads
                    emit(DeviceAgentCoordinatorEvent.JournalPublications(heads.map { it.jsonObject }))
                }
                if (!running) break
                delay(FOLLOW_INTERVAL_MS)
            }
            emit(DeviceAgentCoordinatorEvent.Completed(
                loadAndroidCanonicalTerminalSeal(turn, turn.conversationId, applicationRuntime::executeQuery) ?: turn.withoutSeal("incomplete"),
            ))
        }.flowOn(Dispatchers.IO)
        return AndroidAgentTurnHandle(turn.conversationId, events, stopped)
    }

    suspend fun captureModel(model: ModelInfo, parameters: ModelParameters): AndroidTurnModel = when (model.source) {
        ModelInfo.ModelSource.Cloud -> AndroidTurnModel(model, modelRepository.modelRoute(model))
        ModelInfo.ModelSource.Local -> {
            val l = localLlamaProvider.parameters
            check(localLlamaProvider.activeModel?.id == model.id && l.temperature == parameters.temperature && l.topP == parameters.topP &&
                l.topK == parameters.topK && l.maxContextTokens == parameters.maxContextTokens && l.maxCompletionTokens == parameters.maxCompletionTokens) {
                "The selected on-device model or parameters are no longer loaded. Load this model before sending."
            }
            AndroidTurnModel(model, buildJsonObject {
                put("mode", "local_host"); put("model", model.id.ifBlank { "local-device" })
                put("context_window", l.maxContextTokens); put("max_output_tokens", l.maxCompletionTokens)
            }) { input -> localLlamaProvider.answer(input, model.id, l) }
        }
        ModelInfo.ModelSource.WebHost -> error("Web-host execution requires its own host turn route")
    }

    suspend fun captureActiveModel(): AndroidTurnModel {
        val choice = activeModel.choice
        val model = if (choice == null) defaultModel.current(modelRepository.listConfiguredModels())
            else modelRepository.listDirectModels().firstOrNull(choice::names)
        checkNotNull(model) { applicationContext.getString(com.nola.R.string.automation_error_no_default_model) }
        return captureModel(model, modelParametersStore.loadParameters(model.profileId ?: model.id))
    }
}
