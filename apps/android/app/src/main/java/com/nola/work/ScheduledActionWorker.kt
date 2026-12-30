package com.nola.work

import android.content.Context
import androidx.hilt.work.HiltWorker
import androidx.work.*
import com.nola.R
import com.nola.agent.trace.AgentTraceEvent
import com.nola.core.*
import com.nola.data.local.*
import com.nola.data.local.db.entity.*
import com.nola.data.repository.*
import com.nola.data.repository.coreModelName
import com.nola.domain.model.*
import com.nola.domain.projection.CanonicalConversationProjector
import com.nola.notifications.LocalNotificationService
import dagger.assisted.Assisted
import dagger.assisted.AssistedInject
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.coroutineScope
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.json.*

@HiltWorker
@OptIn(ExperimentalSerializationApi::class)
class ScheduledActionWorker @AssistedInject constructor(
    @Assisted context: Context, @Assisted workerParams: WorkerParameters,
    private val scheduledActionRepo: ScheduledActionRepository, private val notificationRepo: NotificationRepository,
    private val localNotificationService: LocalNotificationService, private val actionSources: ScheduledActionSources,
    private val agentTurnService: AndroidAgentTurnService, private val agentTraceRepository: AgentTraceRepository,
    private val scheduler: ScheduledActionScheduler, private val applicationRuntime: AndroidApplicationRuntime,
    private val conversationRepo: ConversationRepository,
) : CoroutineWorker(context, workerParams) {

    private val json = NolaJson.StrictNoNulls

    override suspend fun doWork(): Result = try {
        val actionId = inputData.getString(KEY_ACTION_ID)
        if (inputData.getBoolean(KEY_RECONCILE_ONLY, false)) {
            val action = actionId?.let { scheduledActionRepo.getById(it) } ?: return Result.success()
            val key = inputData.getString(KEY_OCCURRENCE_ID) ?: return Result.failure()
            val run = applicationRuntime.findAutomationOccurrence(action.id, key) ?: return Result.failure()
            val receipt = applicationRuntime.reconcileAutomationExecution(run.id)
                ?: return if (runAttemptCount >= MAX_RETRY_ATTEMPTS) Result.failure() else Result.retry()
            publishReceipt(action, key, run.id, receipt, applicationRuntime.observeAutomationExecution(run.id).bool("notification_delivered") == true)
            Result.success()
        } else {
            val actions = if (actionId != null) listOfNotNull(scheduledActionRepo.getById(actionId)) else scheduledActionRepo.getAll().filter { it.enabled }
            val scheduledAt = inputData.getLong(KEY_SCHEDULED_AT, 0L).takeIf { it > 0L }
                ?: return Result.failure(workDataOf("error" to "missing_stable_occurrence_time"))
            val providedId = inputData.getString(KEY_OCCURRENCE_ID)
            val outcomes = actions.filter { it.enabled }.map { a ->
                executeCanonicalRun(a, providedId?.takeIf { actionId == a.id } ?: "${a.id}:$scheduledAt", scheduledAt)
            }
            workResultForScheduledOutcomes(outcomes, runAttemptCount)
        }
    } catch (c: CancellationException) { throw c }
    catch (e: Exception) {
        if (isPermanentScheduledError(e) || runAttemptCount >= MAX_RETRY_ATTEMPTS) Result.failure(workDataOf("error" to (e.message ?: e.javaClass.simpleName)))
        else Result.retry()
    }

    private suspend fun executeCanonicalRun(action: ScheduledActionEntity, occurrenceID: String, scheduledAt: Long): ScheduledActionOutcome = coroutineScope {
        val run = applicationRuntime.findAutomationOccurrence(action.id, occurrenceID) ?: run {
            val def = applicationRuntime.loadAutomationDefinition(action.id) ?: error("Scheduled action has no canonical execution definition")
            applicationRuntime.enqueueAutomationRun(action.id, def.revision, occurrenceID, "schedule", scheduledAt)
        }
        val observation = applicationRuntime.observeAutomationExecution(run.id)
        applicationRuntime.reconcileAutomationExecution(run.id)?.let {
            return@coroutineScope publishReceipt(action, occurrenceID, run.id, it, observation.bool("notification_delivered") == true)
        }
        // A turn already carries out this run. Its result is read when it ends.
        if (observation["binding"] is JsonObject) return@coroutineScope ScheduledActionOutcome.Deferred
        val definition = applicationRuntime.loadAutomationDefinition(action.id) ?: error("Scheduled action has no canonical execution definition")
        require(definition.revision == run.definitionRevision) { "Occurrence definition changed before admission; original intent remains pending" }
        require(definition.metadata.str("url") == action.url && definition.metadata.str("format") == action.format) {
            "Local source projection differs from the canonical definition; refresh before admission"
        }
        val workerId = "android:${applicationContext.packageName}:$id"
        val lease = AndroidAutomationLease(run.id, run.definitionRevision, workerId, UUID.randomUUID().toString())
        val now = System.currentTimeMillis()
        if (!applicationRuntime.claimAutomationRun(run.id, workerId, lease.leaseToken, now, now + LEASE_DURATION_MS)) return@coroutineScope ScheduledActionOutcome.Deferred
        try {
            executeAction(action, occurrenceID, scheduledAt, definition.spec, lease, observation)
            val committed = applicationRuntime.reconcileAutomationExecution(run.id)
            if (committed == null) ScheduledActionOutcome.Deferred else publishReceipt(action, occurrenceID, run.id, committed, false)
        } catch (c: CancellationException) { throw c }
        catch (e: Exception) {
            // The turn took the run over and then failed. Core has its result.
            applicationRuntime.reconcileAutomationExecution(run.id)?.let { return@coroutineScope publishReceipt(action, occurrenceID, run.id, it, false) }
            val reason = e.message ?: e.javaClass.simpleName
            val final = isPermanentScheduledError(e) || runAttemptCount >= MAX_RETRY_ATTEMPTS
            applicationRuntime.releaseAutomationRun(lease, reason, retry = !final)
            val existing = runCatching { scheduledActionRepo.getResult(scheduledExecutionResultId(occurrenceID)) }.getOrNull()
            if (existing != null && existing.status.lowercase() in setOf("pending", "running")) {
                runCatching {
                    scheduledActionRepo.recordResult(existing.copy(status = "failed", failureReason = reason, eventsJson = buildEventJournal(existing.journalSessionId, "failed", existing.journal?.get("trace"))))
                }
            }
            if (final) {
                try {
                    notifyResult(action, reason, succeeded = false, notificationID = "failed:$occurrenceID")
                } catch (c: CancellationException) {
                    throw c
                } catch (_: Exception) { }
                if (action.enabled && !shouldAutoDisableAfterReceipt(action.scheduleFrequency)) {
                    try {
                        scheduler.scheduleNext(action)
                    } catch (c: CancellationException) {
                        throw c
                    } catch (_: Exception) { }
                }
                ScheduledActionOutcome.Failed
            } else ScheduledActionOutcome.Deferred
        }
    }

    private suspend fun publishReceipt(action: ScheduledActionEntity, occurrenceID: String, occurrenceId: String, receipt: JsonObject, delivered: Boolean): ScheduledActionOutcome {
        val terminal = receipt.getValue("terminal").jsonObject
        val identity = terminal.getValue("identity").jsonObject
        val binding = receipt.getValue("binding").jsonObject
        require(binding.getValue("occurrence_id").jsonPrimitive.content == occurrenceId)
        val session = binding.getValue("conversation_id").jsonPrimitive.content
        require(identity.getValue("conversation_id").jsonPrimitive.content == session && identity.getValue("run_id") == binding.getValue("run_id"))
        val kind = terminal.getValue("result").jsonObject.getValue("value").jsonObject.getValue("kind").jsonPrimitive.content
        val outcome = outcomeForCanonicalAutomationKind(kind)
        val assistantId = identity.getValue("assistant_message_id").jsonPrimitive.content
        val text = CanonicalConversationProjector.project(conversationRepo.getProjectionWindow(session, null).projection)
            .filter { it.id == assistantId && it.role == ChatRole.assistant }.joinToString("\n\n") { it.text }
        scheduledActionRepo.recordResult(buildReceiptExecutionResult(
            scheduledActionRepo.getResult(scheduledExecutionResultId(occurrenceID)), action, occurrenceID, kind, text, session,
            terminal.getValue("completed_at_ms").jsonPrimitive.long,
        ))
        if (!delivered) {
            val nid = receipt.getValue("notification_id").jsonPrimitive.content
            notifyResult(action, text.ifBlank { kind }, outcome == ScheduledActionOutcome.Success, nid)
            applicationRuntime.acknowledgeAutomationNotification(occurrenceId, nid)
        }
        val defRev = binding.getValue("definition_revision").jsonPrimitive.long
        if (shouldAutoDisableAfterReceipt(action.scheduleFrequency)) scheduledActionRepo.disableCompletedOccurrence(action, defRev)
        else if (applicationRuntime.loadAutomationDefinition(action.id)?.revision == defRev) scheduler.scheduleNext(action)
        return outcome
    }

    private suspend fun executeAction(
        action: ScheduledActionEntity, occurrenceID: String, scheduledAt: Long,
        spec: AndroidAutomationSpec, lease: AndroidAutomationLease, observation: JsonObject,
    ) {
        val resultId = scheduledExecutionResultId(occurrenceID)
        val identity = observation.getValue("identity").jsonObject
        val sessionId = identity.getValue("conversation_id").jsonPrimitive.content
        val runningResult = ExecutionResultEntity(resultId, action.id, action.name, action.url, action.format, status = "running", scheduledAt = scheduledAt, createdAt = scheduledAt)
        scheduledActionRepo.recordResult(runningResult)
        val traceEvents = mutableListOf<AgentTraceEvent>()
        val model = agentTurnService.captureActiveModel()
        require(spec.skillRefs.isEmpty()) { "Scheduled Android Skill execution is not configured" }
        val source = actionSources.load(action, spec, sessionId, resultId, modelName = model.model.coreModelName())
        val permission = AndroidAgentPermissionMode.fromWireValue(spec.permissionProfile)
        val toolPlan = agentTurnService.toolPlan(sessionId, resultEgressAuthorized = true, permissionMode = permission)
        val admission = applicationRuntime.loadConversation(sessionId, lastOnly = true)
        val descriptor = AndroidCanonicalTurnDescriptor(
            sessionId, action.name, identity.getValue("submission_id").jsonPrimitive.content,
            identity.getValue("user_message_id").jsonPrimitive.content, spec.prompt, null,
            identity.getValue("assistant_message_id").jsonPrimitive.content,
            automationLease = lease, automationSpec = spec,
            expectedConfigurationRevision = admission?.configurationRevision, expectedParentMessageId = admission?.messages?.lastOrNull()?.id,
        )
        val references = source?.let {
            val prepared = AndroidContextCoordinator().prepare(AndroidContextRequest(
                route = if (model.model.source == ModelInfo.ModelSource.Local) AndroidContextRoute.Local else AndroidContextRoute.Cloud,
                messages = listOf(buildJsonObject { put("role", "user"); put("content", spec.prompt) }),
                components = listOf(it.component),
                tools = model.modelFacingTools(toolPlan.tools),
                budget = AgentCoreContextPrepareBudget(model.parameters.maxContextTokens, model.parameters.maxCompletionTokens),
            ))
            prepared.modelReferences().also { used -> actionSources.validateForUse(it, sessionId, prepared, used, model.model.coreModelName()) }
        }.orEmpty()
        agentTurnService.start(AndroidAgentTurnRequest(
            model = model, sessionId = sessionId, input = spec.prompt, tools = toolPlan.tools, toolPlan = toolPlan,
            inputOrigin = DeviceAgentInputOrigin.SCHEDULED_ACTION,
            preparedReferences = references,
            canonicalTurn = descriptor, resultEgressAuthorized = true,
        )).events.collect { event ->
            if (event is DeviceAgentCoordinatorEvent.JournalPublications) {
                val text = CanonicalConversationProjector.project(conversationRepo.getProjectionWindow(sessionId, null).projection)
                    .filter { it.role == ChatRole.assistant }.joinToString("\n\n") { it.text }
                scheduledActionRepo.recordResult(runningResult.copy(
                    fetchedAt = source?.observedAt, llmSummaryText = text.takeIf(String::isNotBlank),
                    eventsJson = buildEventJournal(sessionId, "running", JsonArray(traceEvents.map { json.encodeToJsonElement(AgentTraceEvent.serializer(), it) })),
                ))
            }
        }
    }

    private suspend fun notifyResult(action: ScheduledActionEntity, detail: String, succeeded: Boolean, notificationID: String) {
        val title = applicationContext.getString(if (succeeded) R.string.scheduled_notification_completed else R.string.scheduled_notification_failed)
        val body = "${action.name}: ${detail.take(160)}"
        notificationRepo.add(NotificationEntity(id = notificationID, title = title, body = body, source = "scheduled", notificationType = "scheduled_action", dedupeKey = notificationID))
        localNotificationService.showScheduledActionResult(title, body, notificationID.hashCode(), urgent = !succeeded)
    }

    companion object {
        const val KEY_RECONCILE_ONLY = "reconcile_only"
        const val KEY_ACTION_ID = "action_id"
        const val KEY_OCCURRENCE_ID = "occurrence_id"
        const val KEY_SCHEDULED_AT = "scheduled_at"
        private const val LEASE_DURATION_MS = 5 * 60_000L
    }
}

private fun buildEventJournal(sessionId: String?, state: String, trace: JsonElement?, extra: JsonObjectBuilder.() -> Unit = {}): String = buildJsonObject {
    trace?.let { put("trace", it) }; put("schema_version", 1); sessionId?.let { put("session_id", it) }; put("state", state); extra()
}.toString()

internal const val MAX_RETRY_ATTEMPTS = 3

internal fun isPermanentScheduledError(error: Throwable): Boolean =
    error is IllegalArgumentException || error is IllegalStateException || error is SecurityException ||
        error is UnsupportedOperationException || error is java.net.MalformedURLException || error is java.net.URISyntaxException

internal enum class ScheduledActionOutcome { Success, NeedsAttention, Deferred, Failed, AlreadyHandled }

internal fun outcomeForCanonicalAutomationKind(kind: String): ScheduledActionOutcome = when (kind) {
    "answered", "action_completed" -> ScheduledActionOutcome.Success
    "incomplete", "blocked" -> ScheduledActionOutcome.NeedsAttention
    "delegation_accepted", "failed", "cancelled" -> ScheduledActionOutcome.AlreadyHandled
    else -> error("Unknown canonical automation result")
}

internal fun shouldAutoDisableAfterReceipt(scheduleFrequency: String): Boolean = scheduleFrequency == "once" || scheduleFrequency == "none"

internal fun workResultForScheduledOutcomes(outcomes: List<ScheduledActionOutcome>, runAttemptCount: Int = 0): ListenableWorker.Result = when {
    outcomes.any { it == ScheduledActionOutcome.Deferred } -> if (runAttemptCount >= MAX_RETRY_ATTEMPTS) ListenableWorker.Result.failure() else ListenableWorker.Result.retry()
    outcomes.any { it == ScheduledActionOutcome.Failed } -> ListenableWorker.Result.failure()
    else -> ListenableWorker.Result.success()
}

private const val SCHEDULED_RESULT_PREFIX = "scheduled-result:"
internal fun scheduledExecutionResultId(occurrenceId: String): String = SCHEDULED_RESULT_PREFIX + occurrenceId
internal val ExecutionResultEntity.occurrenceKey: String?
    get() = id.takeIf { it.startsWith(SCHEDULED_RESULT_PREFIX) }?.removePrefix(SCHEDULED_RESULT_PREFIX)?.takeIf { it.isNotBlank() }

internal fun buildReceiptExecutionResult(
    existing: ExecutionResultEntity?, action: ScheduledActionEntity, occurrenceId: String,
    kind: String, summaryText: String, sessionId: String, completedAtMs: Long,
): ExecutionResultEntity = (existing ?: ExecutionResultEntity(scheduledExecutionResultId(occurrenceId), action.id, action.name)).copy(
    status = kind, llmSummaryText = summaryText.takeIf(String::isNotBlank), failureReason = null,
    eventsJson = buildEventJournal(sessionId, kind, existing?.journal?.get("trace")) { put("completed_at_ms", completedAtMs) },
)

private val ExecutionResultEntity.journal: JsonObject? get() = runCatching { NolaJson.Default.parseToJsonElement(eventsJson) as? JsonObject }.getOrNull()
internal val ExecutionResultEntity.journalSessionId: String? get() = journal?.nonBlankExactStr("session_id")
internal val ExecutionResultEntity.journalCompletedAt: Long? get() = journal?.long("completed_at_ms")
