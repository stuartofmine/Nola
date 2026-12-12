package com.nola.data.health

import android.content.Context
import androidx.health.connect.client.HealthConnectClient
import androidx.health.connect.client.PermissionController
import androidx.health.connect.client.aggregate.AggregateMetric
import androidx.health.connect.client.permission.HealthPermission
import androidx.health.connect.client.records.*
import androidx.health.connect.client.request.AggregateGroupByPeriodRequest
import kotlinx.serialization.json.*
import java.time.Period
import kotlin.math.round
import androidx.health.connect.client.request.AggregateRequest
import androidx.health.connect.client.request.ReadRecordsRequest
import androidx.health.connect.client.time.TimeRangeFilter
import dagger.hilt.android.qualifiers.ApplicationContext
import java.time.Duration
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException

data class AndroidHealthSummary(
    val availability: AndroidHealthAvailability,
    val permissionState: AndroidHealthPermissionState,
    val missingPermissionCount: Int = 0,
    val days: Int = 7,
    val activityDate: Instant? = null,
    val totalSteps: Long? = null,
    val averageStepsPerDay: Int? = null,
    val averageHeartRateBpm: Int? = null,
    val averageSleepHoursPerDay: Double? = null,
    val latestWorkoutType: String? = null,
    val latestWorkoutMinutes: Int? = null,
    val latestWorkoutDaysAgo: Int? = null,
    val updatedAt: Instant? = null,
    val error: String? = null
) {
    val hasHealthData: Boolean
        get() = totalSteps != null ||
            averageHeartRateBpm != null ||
            averageSleepHoursPerDay != null ||
            latestWorkoutType != null
}

enum class AndroidHealthAvailability {
    Available,
    ProviderUpdateRequired,
    Unavailable
}

enum class AndroidHealthPermissionState {
    Granted,
    Missing,
    Unavailable
}

@Singleton
class AndroidHealthDataSource @Inject constructor(
    @ApplicationContext private val context: Context
) {
    companion object {
        private val records = mapOf(
            "steps" to StepsRecord::class, "distance" to DistanceRecord::class,
            "exercise" to ExerciseSessionRecord::class, "workout" to ExerciseSessionRecord::class,
            "active_energy" to ActiveCaloriesBurnedRecord::class, "sleep" to SleepSessionRecord::class,
            "heart_rate" to HeartRateRecord::class, "resting_heart_rate" to RestingHeartRateRecord::class,
            "weight" to WeightRecord::class, "body_fat" to BodyFatRecord::class,
            "blood_oxygen" to OxygenSaturationRecord::class, "hrv" to HeartRateVariabilityRmssdRecord::class,
            "systolic_pressure" to BloodPressureRecord::class, "diastolic_pressure" to BloodPressureRecord::class,
        )
        internal val metrics = records.keys
        val readPermissions = records.values.mapTo(mutableSetOf()) { HealthPermission.getReadPermission(it) }

        fun permissionContract() =
            PermissionController.createRequestPermissionResultContract()
    }

    private val client: HealthConnectClient by lazy {
        HealthConnectClient.getOrCreate(context)
    }

    fun availability(): AndroidHealthAvailability {
        return when (HealthConnectClient.getSdkStatus(context)) {
            HealthConnectClient.SDK_AVAILABLE -> AndroidHealthAvailability.Available
            HealthConnectClient.SDK_UNAVAILABLE_PROVIDER_UPDATE_REQUIRED -> AndroidHealthAvailability.ProviderUpdateRequired
            else -> AndroidHealthAvailability.Unavailable
        }
    }

    private suspend fun safeGrantedPermissions(): Set<String> = try {
        client.permissionController.getGrantedPermissions()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        emptySet()
    }

    suspend fun hasAllReadPermissions(): Boolean = availability() == AndroidHealthAvailability.Available &&
        safeGrantedPermissions().containsAll(readPermissions)

    suspend fun hasReadPermission(): Boolean {
        if (availability() != AndroidHealthAvailability.Available) return false
        val granted = safeGrantedPermissions()
        return readPermissions.any(granted::contains)
    }

    /** Group totals by local calendar day. Only request record types selected by the model. */
    internal suspend fun query(metrics: Set<String>, start: LocalDate, end: LocalDate): JsonObject {
        val zone = ZoneId.systemDefault()
        val today = LocalDate.now(zone)
        require(metrics.isNotEmpty() && records.keys.containsAll(metrics))
        require(ChronoUnit.DAYS.between(start, end) in 0L..30L && end <= today)
        val granted = safeGrantedPermissions()
        val rows = (0L..ChronoUnit.DAYS.between(start, end)).associate { offset ->
            val date = start.plusDays(offset)
            date to mutableMapOf<String, JsonElement>("date" to JsonPrimitive(date.toString()))
        }
        val units = mutableMapOf<String, JsonElement>()
        val failed = mutableSetOf<String>()
        val totals = mapOf(
            "steps" to StepsRecord.COUNT_TOTAL,
            "distance" to DistanceRecord.DISTANCE_TOTAL,
            "active_energy" to ActiveCaloriesBurnedRecord.ACTIVE_CALORIES_TOTAL,
            "exercise" to ExerciseSessionRecord.EXERCISE_DURATION_TOTAL,
            "sleep" to SleepSessionRecord.SLEEP_DURATION_TOTAL,
        )
        val localRange = TimeRangeFilter.between(start.atStartOfDay(), end.plusDays(1).atStartOfDay())
        val range = TimeRangeFilter.between(start.atStartOfDay(zone).toInstant(),
            minOf(Instant.now(), end.plusDays(1).atStartOfDay(zone).toInstant()))
        for ((type, names) in metrics.groupBy { records.getValue(it) }) {
            if (HealthPermission.getReadPermission(type) !in granted) {
                failed.addAll(names)
                continue
            }
            for (name in names) {
                fun value(day: LocalDate, number: Number?, unit: String, at: Instant? = null) {
                    val row = rows[day] ?: return
                    val n = number?.toDouble()?.takeIf { it.isFinite() } ?: return
                    row[name] = JsonPrimitive(round(n * 100) / 100)
                    units[name] = JsonPrimitive(unit)
                    if (at != null) row[name + "_at"] = JsonPrimitive(at.toString())
                }
                try {
                    val aggregate = totals[name]
                    if (aggregate != null) {
                        val buckets = client.aggregateGroupByPeriod(
                            AggregateGroupByPeriodRequest(setOf(aggregate), localRange, Period.ofDays(1))
                        )
                        for (bucket in buckets) {
                            val day = bucket.startTime.toLocalDate()
                            val result = bucket.result
                            when (name) {
                                "steps" -> value(day, result[StepsRecord.COUNT_TOTAL], "steps")
                                "distance" -> value(day, result[DistanceRecord.DISTANCE_TOTAL]?.inKilometers, "km")
                                "active_energy" -> value(day, result[ActiveCaloriesBurnedRecord.ACTIVE_CALORIES_TOTAL]?.inKilocalories, "kcal")
                                "exercise" -> value(day, result[ExerciseSessionRecord.EXERCISE_DURATION_TOTAL]?.seconds?.div(60.0), "min")
                                "sleep" -> value(day, result[SleepSessionRecord.SLEEP_DURATION_TOTAL]?.seconds?.div(3600.0), "h")
                            }
                        }
                        continue
                    }
                    var token: String? = null
                    val latest = mutableMapOf<LocalDate, Instant>()
                    fun sample(time: Instant, n: Number, unit: String, activity: String? = null) {
                        val day = time.atZone(zone).toLocalDate()
                        if (day !in rows || latest[day]?.let { time <= it } == true) return
                        latest[day] = time
                        value(day, n, unit, time)
                        if (activity != null) rows.getValue(day)["workout_type"] = JsonPrimitive(activity)
                    }
                    do {
                        val page = client.readRecords(ReadRecordsRequest(type, range, ascendingOrder = false, pageToken = token))
                        for (record in page.records) when (record) {
                            is HeartRateRecord -> record.samples.forEach { sample(it.time, it.beatsPerMinute, "bpm") }
                            is RestingHeartRateRecord -> sample(record.time, record.beatsPerMinute, "bpm")
                            is WeightRecord -> sample(record.time, record.weight.inKilograms, "kg")
                            is BodyFatRecord -> sample(record.time, record.percentage.value, "%")
                            is OxygenSaturationRecord -> sample(record.time, record.percentage.value, "%")
                            is HeartRateVariabilityRmssdRecord -> sample(record.time, record.heartRateVariabilityMillis, "ms (RMSSD)")
                            is BloodPressureRecord -> sample(record.time,
                                (if (name == "systolic_pressure") record.systolic else record.diastolic).inMillimetersOfMercury, "mmHg")
                            is ExerciseSessionRecord -> sample(record.startTime,
                                Duration.between(record.startTime, record.endTime).seconds / 60.0, "min", exerciseTypeName(record.exerciseType))
                            else -> Unit
                        }
                        token = page.pageToken
                    } while (token != null && latest.size < rows.size)
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) { failed.add(name) }
            }
        }
        val remaining = safeGrantedPermissions()
        check(metrics.all { name ->
            val permission = HealthPermission.getReadPermission(records.getValue(name))
            permission !in granted || permission in remaining
        })
        return buildJsonObject {
            put("days", JsonArray(rows.values.map { JsonObject(it) }))
            put("units", JsonObject(units))
            put("failed_metrics", JsonArray(failed.map { JsonPrimitive(it) }))
            put("status", if (units.isEmpty()) "no_readable_data" else "ok")
        }
    }

    suspend fun readSummary(days: Int = 7): AndroidHealthSummary {
        val currentAvailability = availability()
        if (currentAvailability != AndroidHealthAvailability.Available) {
            return AndroidHealthSummary(
                availability = currentAvailability,
                permissionState = AndroidHealthPermissionState.Unavailable,
                days = days
            )
        }

        val grantedPermissions = safeGrantedPermissions()
        val grantedReadPermissions = readPermissions.intersect(grantedPermissions)
        if (grantedReadPermissions.isEmpty()) {
            return AndroidHealthSummary(
                availability = currentAvailability,
                permissionState = AndroidHealthPermissionState.Missing,
                missingPermissionCount = readPermissions.size,
                days = days
            )
        }
        val canReadSteps = HealthPermission.getReadPermission(StepsRecord::class) in grantedPermissions
        val canReadHeartRate = HealthPermission.getReadPermission(HeartRateRecord::class) in grantedPermissions
        val canReadSleep = HealthPermission.getReadPermission(SleepSessionRecord::class) in grantedPermissions
        val canReadExercise = HealthPermission.getReadPermission(ExerciseSessionRecord::class) in grantedPermissions

        val safeDays = days.coerceAtLeast(1)
        val end = Instant.now()
        val zone = ZoneId.systemDefault()
        val today = LocalDate.now(zone)
        val recentStart = end.minus(safeDays.toLong(), ChronoUnit.DAYS)
        val recentRange = TimeRangeFilter.between(recentStart, end)

        return try {
            var activityDate: Instant? = null
            var activitySteps: Long? = null
            for (offset in 0 until safeDays) {
                if (!canReadSteps) break
                val date = today.minusDays(offset.toLong())
                val dayStart = date.atStartOfDay(zone).toInstant()
                val dayEnd = if (offset == 0) end else date.plusDays(1).atStartOfDay(zone).toInstant()
                val steps = aggregateLong(TimeRangeFilter.between(dayStart, dayEnd), StepsRecord.COUNT_TOTAL)
                if (steps != null) {
                    activityDate = dayStart
                    activitySteps = steps
                    break
                }
            }
            val latestHeartRate = if (canReadHeartRate) readLatestHeartRate(recentRange) else null
            val sleepStart = end.minus(36, ChronoUnit.HOURS)
            val sleepHours = if (canReadSleep) {
                readLatestSleepHours(TimeRangeFilter.between(sleepStart, end))
            } else null
            val latestWorkout = if (canReadExercise) readLatestWorkout(recentRange, end) else null

            AndroidHealthSummary(
                availability = currentAvailability,
                permissionState = AndroidHealthPermissionState.Granted,
                missingPermissionCount = readPermissions.size - grantedReadPermissions.size,
                days = safeDays,
                activityDate = activityDate,
                totalSteps = activitySteps,
                averageStepsPerDay = activitySteps?.toInt(),
                averageHeartRateBpm = latestHeartRate,
                averageSleepHoursPerDay = sleepHours,
                latestWorkoutType = latestWorkout?.type,
                latestWorkoutMinutes = latestWorkout?.minutes,
                latestWorkoutDaysAgo = latestWorkout?.daysAgo,
                updatedAt = end
            )
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            AndroidHealthSummary(
                availability = currentAvailability,
                permissionState = AndroidHealthPermissionState.Granted,
                missingPermissionCount = readPermissions.size - grantedReadPermissions.size,
                days = safeDays,
                updatedAt = end,
                error = error.localizedMessage ?: error.javaClass.simpleName
            )
        }
    }

    private suspend fun aggregateLong(
        range: TimeRangeFilter,
        metric: AggregateMetric<Long>
    ): Long? {
        val response = client.aggregate(AggregateRequest(metrics = setOf(metric), timeRangeFilter = range))
        return response[metric]?.takeIf { it > 0L }
    }

    private suspend fun readLatestHeartRate(range: TimeRangeFilter): Int? {
        return client.readRecords(
            ReadRecordsRequest(
                recordType = HeartRateRecord::class,
                timeRangeFilter = range,
                ascendingOrder = false
            )
        ).records
            .asSequence()
            .flatMap { it.samples.asSequence() }
            .maxByOrNull { it.time }
            ?.beatsPerMinute
            ?.toInt()
    }

    private suspend fun readLatestSleepHours(range: TimeRangeFilter): Double? {
        val records = client.readRecords(
            ReadRecordsRequest(
                recordType = SleepSessionRecord::class,
                timeRangeFilter = range,
                ascendingOrder = false
            )
        ).records
        val latest = records.maxByOrNull { it.endTime } ?: return null
        val seconds = Duration.between(latest.startTime, latest.endTime).seconds
        return seconds.takeIf { it > 0L }?.let { it / 3600.0 }
    }

    private suspend fun readLatestWorkout(range: TimeRangeFilter, now: Instant): WorkoutSummary? {
        val record = client.readRecords(
            ReadRecordsRequest(
                recordType = ExerciseSessionRecord::class,
                timeRangeFilter = range,
                ascendingOrder = false
            )
        ).records.maxByOrNull { it.endTime }
        return record?.let {
            val minutes = Duration.between(it.startTime, it.endTime).toMinutes().toInt().coerceAtLeast(1)
            WorkoutSummary(
                type = exerciseTypeName(it.exerciseType),
                minutes = minutes,
                daysAgo = Duration.between(it.endTime, now).toDays().toInt().coerceAtLeast(0)
            )
        }
    }

    private fun exerciseTypeName(type: Int): String {
        return when (type) {
            ExerciseSessionRecord.EXERCISE_TYPE_RUNNING -> context.getString(com.nola.R.string.data_workout_running)
            ExerciseSessionRecord.EXERCISE_TYPE_WALKING -> context.getString(com.nola.R.string.data_workout_walking)
            ExerciseSessionRecord.EXERCISE_TYPE_BIKING -> context.getString(com.nola.R.string.data_workout_cycling)
            ExerciseSessionRecord.EXERCISE_TYPE_SWIMMING_OPEN_WATER,
            ExerciseSessionRecord.EXERCISE_TYPE_SWIMMING_POOL -> context.getString(com.nola.R.string.data_workout_swimming)
            ExerciseSessionRecord.EXERCISE_TYPE_YOGA -> context.getString(com.nola.R.string.data_workout_yoga)
            ExerciseSessionRecord.EXERCISE_TYPE_HIGH_INTENSITY_INTERVAL_TRAINING -> context.getString(com.nola.R.string.data_workout_hiit)
            ExerciseSessionRecord.EXERCISE_TYPE_STRENGTH_TRAINING -> context.getString(com.nola.R.string.data_workout_strength)
            else -> context.getString(com.nola.R.string.data_workout_generic)
        }
    }

    private data class WorkoutSummary(
        val type: String,
        val minutes: Int,
        val daysAgo: Int
    )
}
