// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.activity

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.provider.CalendarContract
import android.provider.ContactsContract
import androidx.core.content.ContextCompat
import com.nola.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.text.DateFormat
import java.time.LocalDate
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import java.util.Date

internal enum class PersonalAttentionCategory {
    BIRTHDAY,
    CALENDAR,
    REMINDER,
}

internal data class PersonalAttentionItem(
    val id: String,
    val category: PersonalAttentionCategory,
    val title: String,
    val subtitle: String,
    val timestampMs: Long,
    val isUrgent: Boolean,
)

internal object ActivityPersonalAttentionReader {
    suspend fun loadUpcoming(context: Context): List<PersonalAttentionItem> = withContext(Dispatchers.IO) {
        val items = mutableListOf<PersonalAttentionItem>()
        val zone = ZoneId.systemDefault()
        val today = LocalDate.now(zone)
        val startOfTodayMs = today.atStartOfDay(zone).toInstant().toEpochMilli()
        val nowMs = System.currentTimeMillis()

        // 1. Contacts birthdays (only if READ_CONTACTS is already granted)
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.READ_CONTACTS) == PackageManager.PERMISSION_GRANTED) {
            runCatching {
                val birthdays = mutableListOf<PersonalAttentionItem>()
                val projection = arrayOf(
                    ContactsContract.Data.CONTACT_ID,
                    ContactsContract.Data.DISPLAY_NAME,
                    ContactsContract.CommonDataKinds.Event.START_DATE,
                )
                val selection = "${ContactsContract.Data.MIMETYPE} = ? AND ${ContactsContract.CommonDataKinds.Event.TYPE} = ?"
                val selectionArgs = arrayOf(
                    ContactsContract.CommonDataKinds.Event.CONTENT_ITEM_TYPE,
                    ContactsContract.CommonDataKinds.Event.TYPE_BIRTHDAY.toString(),
                )
                context.contentResolver.query(
                    ContactsContract.Data.CONTENT_URI,
                    projection,
                    selection,
                    selectionArgs,
                    null,
                )?.use { cursor ->
                    val idIdx = cursor.getColumnIndex(ContactsContract.Data.CONTACT_ID)
                    val nameIdx = cursor.getColumnIndex(ContactsContract.Data.DISPLAY_NAME)
                    val dateIdx = cursor.getColumnIndex(ContactsContract.CommonDataKinds.Event.START_DATE)
                    val birthdayLabel = context.getString(R.string.activity_personal_birthday)
                    while (cursor.moveToNext()) {
                        val contactId = if (idIdx >= 0) cursor.getString(idIdx).orEmpty() else ""
                        val name = if (nameIdx >= 0) cursor.getString(nameIdx).orEmpty().trim() else ""
                        val rawDate = if (dateIdx >= 0) cursor.getString(dateIdx).orEmpty().trim() else ""
                        if (name.isEmpty() || rawDate.isEmpty()) continue
                        val (month, day) = parseMonthDay(rawDate) ?: continue
                        var target = runCatching { LocalDate.of(today.year, month, day) }.getOrNull() ?: continue
                        if (target.isBefore(today)) {
                            target = runCatching { LocalDate.of(today.year + 1, month, day) }.getOrNull() ?: continue
                        }
                        val daysAway = ChronoUnit.DAYS.between(today, target).toInt()
                        if (daysAway in 0..14) {
                            val whenText = when (daysAway) {
                                0 -> context.getString(R.string.activity_personal_today)
                                1 -> context.getString(R.string.activity_personal_tomorrow)
                                else -> context.getString(R.string.activity_personal_in_days, daysAway)
                            }
                            birthdays += PersonalAttentionItem(
                                id = "bday:$contactId:$month-$day",
                                category = PersonalAttentionCategory.BIRTHDAY,
                                title = "$name · $birthdayLabel",
                                subtitle = "$whenText · $birthdayLabel",
                                timestampMs = target.atStartOfDay(zone).toInstant().toEpochMilli(),
                                isUrgent = daysAway <= 1,
                            )
                        }
                    }
                }
                items += birthdays.sortedBy { it.timestampMs }.take(6)
            }
        }

        // 2. Calendar events (today through +7 days, only if READ_CALENDAR is already granted)
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.READ_CALENDAR) == PackageManager.PERMISSION_GRANTED) {
            runCatching {
                val endRangeMs = today.plusDays(7).atStartOfDay(zone).toInstant().toEpochMilli()
                val uri = CalendarContract.Instances.CONTENT_URI.buildUpon().also { builder ->
                    android.content.ContentUris.appendId(builder, startOfTodayMs)
                    android.content.ContentUris.appendId(builder, endRangeMs)
                }.build()
                val projection = arrayOf(
                    CalendarContract.Instances.EVENT_ID,
                    CalendarContract.Instances.TITLE,
                    CalendarContract.Instances.BEGIN,
                    CalendarContract.Instances.END,
                    CalendarContract.Instances.EVENT_LOCATION,
                )
                val calItems = mutableListOf<PersonalAttentionItem>()
                val timeFmt = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)
                val endOfTodayMs = today.plusDays(1).atStartOfDay(zone).toInstant().toEpochMilli()
                context.contentResolver.query(
                    uri,
                    projection,
                    null,
                    null,
                    "${CalendarContract.Instances.BEGIN} ASC",
                )?.use { cursor ->
                    val idIdx = cursor.getColumnIndex(CalendarContract.Instances.EVENT_ID)
                    val titleIdx = cursor.getColumnIndex(CalendarContract.Instances.TITLE)
                    val beginIdx = cursor.getColumnIndex(CalendarContract.Instances.BEGIN)
                    val endIdx = cursor.getColumnIndex(CalendarContract.Instances.END)
                    val locIdx = cursor.getColumnIndex(CalendarContract.Instances.EVENT_LOCATION)
                    while (cursor.moveToNext() && calItems.size < 6) {
                        val title = if (titleIdx >= 0) cursor.getString(titleIdx).orEmpty().trim() else ""
                        val begin = if (beginIdx >= 0) cursor.getLong(beginIdx) else 0L
                        val end = if (endIdx >= 0) cursor.getLong(endIdx) else begin
                        if (title.isEmpty() || end < nowMs) continue
                        val eventId = if (idIdx >= 0) cursor.getLong(idIdx) else 0L
                        val loc = if (locIdx >= 0) cursor.getString(locIdx).orEmpty().trim() else ""
                        val formatted = timeFmt.format(Date(begin))
                        calItems += PersonalAttentionItem(
                            id = "cal:$eventId:$begin",
                            category = PersonalAttentionCategory.CALENDAR,
                            title = title,
                            subtitle = if (loc.isEmpty()) formatted else "$formatted · $loc",
                            timestampMs = begin,
                            isUrgent = begin < endOfTodayMs,
                        )
                    }
                }
                items += calItems
            }
        }

        items.sortedWith(compareByDescending<PersonalAttentionItem> { it.isUrgent }.thenBy { it.timestampMs })
    }

    private fun parseMonthDay(raw: String): Pair<Int, Int>? {
        val cleaned = raw.trim()
        // Supports YYYY-MM-DD, --MM-DD, MM-DD, YYYY/MM/DD
        val parts = cleaned.removePrefix("--").split('-', '/', '.').filter { it.isNotEmpty() }
        val (m, d) = when (parts.size) {
            2 -> parts[0].toIntOrNull() to parts[1].toIntOrNull()
            3 -> parts[1].toIntOrNull() to parts[2].toIntOrNull()
            else -> return null
        }
        if (m == null || d == null || m !in 1..12 || d !in 1..31) return null
        return m to d
    }
}
