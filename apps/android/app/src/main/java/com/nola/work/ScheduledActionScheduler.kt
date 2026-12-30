package com.nola.work

import android.content.Context
import androidx.work.await
import androidx.work.BackoffPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.workDataOf
import com.nola.core.AgentCoreNative
import com.nola.data.local.db.entity.ScheduledActionEntity
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.serialization.json.*
import java.time.Duration
import java.time.Instant
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.ZonedDateTime
import java.time.format.DateTimeParseException
import java.util.concurrent.TimeUnit
import javax.inject.Inject
import javax.inject.Singleton

@Singleton
class ScheduledActionScheduler @Inject constructor(
    @ApplicationContext private val context: Context,
) {
    private val workManager: WorkManager get() = WorkManager.getInstance(context)

    // Prepare on IO before changing either the definition or existing work.
    fun prepare(action: ScheduledActionEntity): suspend () -> Unit {
        if (!action.enabled || action.scheduleFrequency == "manual") return { cancel(action.id) }
        return prepareEnqueue(action, ExistingWorkPolicy.REPLACE, nextOccurrence(action))
    }

    suspend fun schedule(action: ScheduledActionEntity) = prepare(action).invoke()

    suspend fun scheduleNext(action: ScheduledActionEntity) {
        if (!action.enabled || action.scheduleFrequency !in RECURRING_AUTOMATION_FREQUENCIES) return
        prepareEnqueue(action, ExistingWorkPolicy.KEEP, nextOccurrence(action)).invoke()
    }

    /**
     * Queues a definition that changed in Core, for example from a chat. It never
     * cancels, because the change can come from this automation's own run. A one-time
     * task that became due before the app saw it still runs once.
     */
    suspend fun follow(action: ScheduledActionEntity) {
        if (action.scheduleFrequency != "once") return scheduleNext(action)
        if (!action.enabled) return
        val target = onceTarget(action) ?: return
        prepareEnqueue(action, ExistingWorkPolicy.KEEP, target).invoke()
    }

    suspend fun runNow(action: ScheduledActionEntity) {
        val nowMillis = System.currentTimeMillis()
        val occurrenceID = "${action.id}:manual:$nowMillis"
        val inputData = workDataOf(
            ScheduledActionWorker.KEY_ACTION_ID to action.id,
            ScheduledActionWorker.KEY_OCCURRENCE_ID to occurrenceID,
            ScheduledActionWorker.KEY_SCHEDULED_AT to nowMillis,
        )
        val request = OneTimeWorkRequestBuilder<ScheduledActionWorker>()
            .setInputData(inputData)
            .addTag(TAG)
            .addTag(actionTag(action.id))
            .build()
        workManager.enqueueUniqueWork("scheduled_manual_$occurrenceID", ExistingWorkPolicy.KEEP, request).await()
    }

    private fun prepareEnqueue(action: ScheduledActionEntity, policy: ExistingWorkPolicy, occurrence: ZonedDateTime): suspend () -> Unit {
        val occurrenceMillis = occurrence.toInstant().toEpochMilli()
        val occurrenceID = "${action.id}:$occurrenceMillis"
        val inputData = workDataOf(
            ScheduledActionWorker.KEY_ACTION_ID to action.id,
            ScheduledActionWorker.KEY_OCCURRENCE_ID to occurrenceID,
            ScheduledActionWorker.KEY_SCHEDULED_AT to occurrenceMillis,
        )
        val name = if (policy == ExistingWorkPolicy.KEEP) "scheduled_occurrence_$occurrenceID" else uniqueWorkName(action.id)
        return {
            if (policy == ExistingWorkPolicy.REPLACE) cancel(action.id)
            val delay = Duration.between(Instant.now(), occurrence.toInstant())
                .coerceAtLeast(Duration.ZERO)
            val request = OneTimeWorkRequestBuilder<ScheduledActionWorker>()
                .setInputData(inputData)
                .setInitialDelay(delay)
                .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
                .addTag(TAG)
                .addTag(actionTag(action.id))
                .build()
            workManager.enqueueUniqueWork(name, policy, request).await()
        }
    }

    fun reconcileCompleted(actionId: String, occurrence: String) {
        val request = OneTimeWorkRequestBuilder<ScheduledActionWorker>()
            .setInputData(workDataOf(ScheduledActionWorker.KEY_ACTION_ID to actionId,
                ScheduledActionWorker.KEY_OCCURRENCE_ID to occurrence,
                ScheduledActionWorker.KEY_RECONCILE_ONLY to true))
            .build()
        workManager.enqueueUniqueWork("scheduled_receipt_$occurrence", ExistingWorkPolicy.KEEP, request)
    }

    suspend fun cancel(actionId: String) {
        workManager.cancelAllWorkByTag(actionTag(actionId)).await()
    }

    fun cancelAll() {
        workManager.cancelAllWorkByTag(TAG)
    }

    private fun nextOccurrence(action: ScheduledActionEntity): ZonedDateTime =
        nextScheduledOccurrence(action, Instant.now())
            ?: error(context.getString(com.nola.R.string.schedule_future_required))

    companion object {
        private const val TAG = "scheduled_actions"

        fun uniqueWorkName(actionId: String): String = "scheduled_action_$actionId"
        fun actionTag(actionId: String): String = "scheduled_action_id_$actionId"
    }
}

internal val RECURRING_AUTOMATION_FREQUENCIES = setOf(
    "daily",
    "weekdays",
    "weekly",
    "monthly",
    "hourly",
    "every_30m",
    "every_15m",
    "every_5m",
    "custom_cron",
)

private fun corePlan(request: JsonObject): JsonObject? {
    if (!AgentCoreNative.isLoaded) return null
    val bytes = AgentCoreNative.nativeAutomationPlan(request.toString().encodeToByteArray()) ?: return null
    return Json.parseToJsonElement(bytes.decodeToString()).jsonObject
}

private fun coreNextRun(request: JsonObject): Long? = corePlan(request)?.get("next_run_ms")?.jsonPrimitive?.longOrNull

/** When it runs, in the words of Core. Every client shows the same line. */
internal fun scheduleText(action: ScheduledActionEntity, language: String): String? = corePlan(buildJsonObject {
    putSchedule(action)
    if (action.timezone.isNotBlank() && action.timezone != ZoneId.systemDefault().id) put("timezone", action.timezone)
    put("locale", language)
})?.get("schedule_text")?.jsonPrimitive?.contentOrNull

private fun JsonObjectBuilder.putSchedule(action: ScheduledActionEntity) {
    put("frequency", action.scheduleFrequency)
    parseScheduleClock(action.scheduledTimeIso)?.let { put("time", it.toString()) }
    action.scheduledWeekday?.takeIf { it in 1..7 }?.let { put("weekday", it % 7 + 1) }
    if (action.scheduleFrequency == "custom_cron") put("cron", action.cron.orEmpty().trim())
}

internal fun isValidCronExpression(expression: String): Boolean =
    expression.isNotBlank() && coreNextRun(buildJsonObject {
        put("frequency", "custom_cron")
        put("cron", expression.trim())
    }) != null

// Preview and WorkManager must agree on both the instant and the occurrence ID.
internal fun nextScheduledOccurrence(action: ScheduledActionEntity, now: Instant): ZonedDateTime? {
    val zone = scheduleZone(action)
    val frequency = action.scheduleFrequency
    if (frequency == "once") return onceTarget(action)?.takeIf { it.toInstant() > now }
    if (frequency !in RECURRING_AUTOMATION_FREQUENCIES) return null
    val time = parseScheduleClock(action.scheduledTimeIso)
    if (frequency in setOf("daily", "weekdays", "weekly", "monthly") && time == null) return null
    val isoDay = action.scheduledWeekday?.takeIf { it in 1..7 }
    if (frequency == "weekly" && isoDay == null) return null
    val next = coreNextRun(buildJsonObject {
        putSchedule(action)
        put("timezone", zone.id)
        put("now_ms", now.toEpochMilli())
    }) ?: return null
    return Instant.ofEpochMilli(next).atZone(zone)
}

private fun scheduleZone(action: ScheduledActionEntity): ZoneId =
    runCatching { ZoneId.of(action.timezone.ifBlank { "UTC" }) }.getOrDefault(ZoneOffset.UTC)

internal fun onceTarget(action: ScheduledActionEntity): ZonedDateTime? =
    parseOnceTarget(action.scheduledTimeIso, scheduleZone(action))

private fun parseOnceTarget(value: String?, zone: ZoneId): ZonedDateTime? {
    if (value.isNullOrBlank()) return null
    return runCatching { ZonedDateTime.parse(value).withZoneSameInstant(zone) }.getOrNull()
        ?: runCatching { OffsetDateTime.parse(value).atZoneSameInstant(zone) }.getOrNull()
        ?: runCatching { LocalDateTime.parse(value).atZone(zone) }.getOrNull()
}

private fun parseLocalScheduleTime(value: String?): LocalTime? {
    if (value.isNullOrBlank()) return null
    return try {
        LocalTime.parse(value)
    } catch (_: DateTimeParseException) {
        null
    }
}

internal fun parseScheduleClock(value: String?): LocalTime? {
    parseLocalScheduleTime(value)?.let { return it }
    val match = Regex("""(\d{1,2}):(\d{2})""").findAll(value.orEmpty()).lastOrNull() ?: return null
    val hour = match.groupValues[1].toIntOrNull()?.takeIf { it in 0..23 } ?: return null
    val minute = match.groupValues[2].toIntOrNull()?.takeIf { it in 0..59 } ?: return null
    return LocalTime.of(hour, minute)
}
