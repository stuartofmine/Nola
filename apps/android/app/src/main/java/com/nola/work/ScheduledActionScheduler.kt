package com.nola.work

import android.content.Context
import androidx.work.await
import androidx.work.BackoffPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.workDataOf
import com.nola.data.local.db.entity.ScheduledActionEntity
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.serialization.json.*
import java.time.DayOfWeek
import java.time.Duration
import java.time.Instant
import java.time.LocalDate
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
    private val application:com.nola.data.local.AndroidApplicationRuntime,
) {
    private val workManager: WorkManager get() = WorkManager.getInstance(context)

    // Prepare on IO before changing either the definition or existing work.
    fun prepare(action: ScheduledActionEntity): suspend () -> Unit {
        if (!action.enabled || action.scheduleFrequency == "manual") return { cancel(action.id) }
        return prepareEnqueue(action, ExistingWorkPolicy.REPLACE)
    }

    suspend fun schedule(action: ScheduledActionEntity) = prepare(action).invoke()

    suspend fun scheduleNext(action: ScheduledActionEntity) {
        if (!action.enabled || action.scheduleFrequency !in RECURRING_AUTOMATION_FREQUENCIES) return
        prepareEnqueue(action, ExistingWorkPolicy.KEEP).invoke()
    }

    private fun prepareEnqueue(action: ScheduledActionEntity, policy: ExistingWorkPolicy): suspend () -> Unit {
        val occurrence = nextOccurrence(action)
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

    private fun nextOccurrence(action: ScheduledActionEntity): ZonedDateTime {
        val zone = runCatching { ZoneId.of(action.timezone.ifBlank { "UTC" }) }.getOrDefault(ZoneOffset.UTC)
        val nowInstant = Instant.now()
        val now = nowInstant.toEpochMilli()
        val onceTarget = parseOnceTarget(action.scheduledTimeIso, zone)
        if (action.scheduleFrequency == "once") {
            require(onceTarget != null && onceTarget.toInstant().isAfter(nowInstant)) {
                context.getString(com.nola.R.string.schedule_future_required)
            }
        }
        val result = application.executeQuery(kotlinx.serialization.json.buildJsonObject {
            put("type", "query_automation_occurrences")
            put("input", kotlinx.serialization.json.buildJsonObject {
                put("automation_id", action.id)
                put("timezone", zone.id)
                put("frequency", action.scheduleFrequency)
                put("time", action.scheduledTimeIso?.let { kotlinx.serialization.json.JsonPrimitive(it) } ?: kotlinx.serialization.json.JsonNull)
                put("weekday", action.scheduledWeekday?.let { kotlinx.serialization.json.JsonPrimitive(it) } ?: kotlinx.serialization.json.JsonNull)
                action.cron?.trim()?.takeIf { it.isNotEmpty() }?.let { put("cron", it) }
                put("once_at_ms", onceTarget?.toInstant()?.toEpochMilli()?.let { kotlinx.serialization.json.JsonPrimitive(it) } ?: kotlinx.serialization.json.JsonNull)
                val onceMillis = onceTarget?.takeIf { action.scheduleFrequency == "once" }?.toInstant()?.toEpochMilli()
                put("after_ms", onceMillis?.minus(1) ?: now)
                val horizonDays = if (action.scheduleFrequency in setOf("monthly", "custom_cron")) 35L else 8L
                put("through_ms", onceMillis ?: now + horizonDays * 86_400_000L)
                put("limit", 1)
            })
        }).jsonObject
        val queried = result["occurrences"]?.jsonArray?.firstOrNull()
            ?.jsonObject?.get("scheduled_for_ms")?.jsonPrimitive?.longOrNull
        if (queried != null && queried > now) {
            return Instant.ofEpochMilli(queried).atZone(zone)
        }
        return computeNextOccurrenceLocally(action, zone, nowInstant)
            ?: error(context.getString(com.nola.R.string.schedule_future_required))
    }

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

internal fun isValidCronExpression(expression: String): Boolean {
    val fields = expression.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (fields.size != 5) return false
    val bounds = listOf(0..59, 0..23, 1..31, 1..12, 0..7)
    return fields.zip(bounds).all { (field, range) -> parseCronField(field, range) != null }
}

private fun parseCronField(field: String, range: IntRange): Set<Int>? {
    if (field.isBlank()) return null
    val result = mutableSetOf<Int>()
    for (part in field.split(',')) {
        val slashParts = part.split('/')
        if (slashParts.size > 2) return null
        val step = if (slashParts.size == 2) {
            slashParts[1].toIntOrNull()?.takeIf { it > 0 } ?: return null
        } else 1
        val base = slashParts[0]
        val (start, end) = when {
            base == "*" -> range.first to range.last
            '-' in base -> {
                val bounds = base.split('-')
                if (bounds.size != 2) return null
                val a = bounds[0].toIntOrNull() ?: return null
                val b = bounds[1].toIntOrNull() ?: return null
                if (a !in range || b !in range || a > b) return null
                a to b
            }
            else -> {
                val single = base.toIntOrNull() ?: return null
                if (single !in range) return null
                if (slashParts.size == 2) single to range.last else single to single
            }
        }
        var v = start
        while (v <= end) {
            result.add(v)
            v += step
        }
    }
    return result.takeIf { it.isNotEmpty() }
}

private fun nextCronOccurrence(expression: String?, nowZoned: ZonedDateTime): ZonedDateTime? {
    val raw = expression?.trim().orEmpty()
    val fields = raw.split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (fields.size != 5) return null
    val minutes = parseCronField(fields[0], 0..59) ?: return null
    val hours = parseCronField(fields[1], 0..23) ?: return null
    val daysOfMonth = parseCronField(fields[2], 1..31) ?: return null
    val months = parseCronField(fields[3], 1..12) ?: return null
    val rawDow = parseCronField(fields[4], 0..7) ?: return null
    // Normalize Sunday (0 or 7) to ISO 7; Mon..Sat are 1..6.
    val isoDow = rawDow.map { if (it == 0) 7 else it }.toSet()
    val domWildcard = fields[2] == "*"
    val dowWildcard = fields[4] == "*"

    var candidate = nowZoned.withSecond(0).withNano(0).plusMinutes(1)
    val limit = nowZoned.plusYears(1)
    while (candidate.isBefore(limit)) {
        if (candidate.monthValue !in months) {
            candidate = candidate.plusMonths(1).withDayOfMonth(1).withHour(0).withMinute(0)
            continue
        }
        val domMatch = candidate.dayOfMonth in daysOfMonth
        val dowMatch = candidate.dayOfWeek.value in isoDow
        val dayMatches = when {
            domWildcard && dowWildcard -> true
            domWildcard -> dowMatch
            dowWildcard -> domMatch
            else -> domMatch || dowMatch
        }
        if (!dayMatches) {
            candidate = candidate.plusDays(1).withHour(0).withMinute(0)
            continue
        }
        if (candidate.hour !in hours) {
            candidate = candidate.plusHours(1).withMinute(0)
            continue
        }
        if (candidate.minute !in minutes) {
            candidate = candidate.plusMinutes(1)
            continue
        }
        return candidate
    }
    return null
}

private fun nextMinuteStepOccurrence(stepMinutes: Int, nowZoned: ZonedDateTime): ZonedDateTime {
    val base = nowZoned.withSecond(0).withNano(0)
    val remainder = base.minute % stepMinutes
    val delta = if (remainder == 0) stepMinutes else stepMinutes - remainder
    return base.plusMinutes(delta.toLong())
}

internal fun computeNextOccurrenceLocally(
    action: ScheduledActionEntity,
    zone: ZoneId,
    nowInstant: Instant = Instant.now(),
): ZonedDateTime? {
    val nowZoned = nowInstant.atZone(zone)
    return when (action.scheduleFrequency) {
        "once" -> parseOnceTarget(action.scheduledTimeIso, zone)?.takeIf { it.toInstant().isAfter(nowInstant) }
        "daily" -> {
            val time = parseScheduleClock(action.scheduledTimeIso) ?: return null
            var candidate = ZonedDateTime.of(nowZoned.toLocalDate(), time, zone)
            if (!candidate.toInstant().isAfter(nowInstant)) {
                candidate = candidate.plusDays(1)
            }
            candidate
        }
        "weekdays" -> {
            val time = parseScheduleClock(action.scheduledTimeIso) ?: return null
            var candidate = ZonedDateTime.of(nowZoned.toLocalDate(), time, zone)
            if (!candidate.toInstant().isAfter(nowInstant)) {
                candidate = candidate.plusDays(1)
            }
            while (candidate.dayOfWeek == DayOfWeek.SATURDAY || candidate.dayOfWeek == DayOfWeek.SUNDAY) {
                candidate = candidate.plusDays(1)
            }
            candidate
        }
        "weekly" -> {
            val time = parseScheduleClock(action.scheduledTimeIso) ?: return null
            val isoWeekday = action.scheduledWeekday?.takeIf { it in 1..7 } ?: return null
            val targetDay = DayOfWeek.of(isoWeekday)
            val daysAhead = (targetDay.value - nowZoned.dayOfWeek.value + 7) % 7
            var candidate = ZonedDateTime.of(nowZoned.toLocalDate().plusDays(daysAhead.toLong()), time, zone)
            if (!candidate.toInstant().isAfter(nowInstant)) {
                candidate = candidate.plusWeeks(1)
            }
            candidate
        }
        "monthly" -> {
            val time = parseScheduleClock(action.scheduledTimeIso) ?: return null
            var candidate = ZonedDateTime.of(nowZoned.toLocalDate().withDayOfMonth(1), time, zone)
            if (!candidate.toInstant().isAfter(nowInstant)) {
                candidate = candidate.plusMonths(1)
            }
            candidate
        }
        "hourly" -> {
            val minute = parseScheduleClock(action.scheduledTimeIso)?.minute ?: 0
            var candidate = nowZoned.withMinute(minute).withSecond(0).withNano(0)
            if (!candidate.toInstant().isAfter(nowInstant)) {
                candidate = candidate.plusHours(1)
            }
            candidate
        }
        "every_30m" -> nextMinuteStepOccurrence(30, nowZoned)
        "every_15m" -> nextMinuteStepOccurrence(15, nowZoned)
        "every_5m" -> nextMinuteStepOccurrence(5, nowZoned)
        "custom_cron" -> nextCronOccurrence(action.cron, nowZoned)
        "manual" -> null
        else -> null
    }
}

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

private fun parseScheduleClock(value: String?): LocalTime? {
    parseLocalScheduleTime(value)?.let { return it }
    val match = Regex("""(\d{1,2}):(\d{2})""").findAll(value.orEmpty()).lastOrNull() ?: return null
    val hour = match.groupValues[1].toIntOrNull()?.takeIf { it in 0..23 } ?: return null
    val minute = match.groupValues[2].toIntOrNull()?.takeIf { it in 0..59 } ?: return null
    return LocalTime.of(hour, minute)
}
