package com.nola.ui.screen.scheduled

import android.text.format.DateFormat
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.components.NolaAlertDialog
import com.nola.ui.components.NolaGroup
import com.nola.ui.components.NolaGroupDivider
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.NolaValueRow
import java.time.Instant
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

/** The date and time of a schedule as rows, with their pickers and what is wrong with them. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ScheduleTimeFields(
    frequency: String, value: String, zone: String, enabled: Boolean = true,
    leading: @Composable ColumnScope.() -> Unit = {}, // Rows of the same panel, each with its own divider.
    onOpen: () -> Unit = {}, onChange: (String) -> Unit,
) {
    var picker by rememberSaveable { mutableStateOf<String?>(null) }
    val local = scheduleLocalDateTime(value, zone)
    val time = scheduleLocalTime(value, zone)
    val date = local?.toLocalDate()
    val fallback = remember(zone) { LocalDateTime.now(runCatching { ZoneId.of(zone) }.getOrDefault(ZoneId.systemDefault())).withSecond(0).withNano(0) }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val unset = stringResource(R.string.scheduled_not_selected)
        NolaGroup {
            leading()
            if (frequency == "once") {
                NolaValueRow(stringResource(R.string.scheduled_pick_date), date?.format(DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM)) ?: unset,
                    { onOpen(); picker = "date" }, Modifier.testTag("schedule-date"), enabled)
                NolaGroupDivider()
            }
            if (automationFrequencyNeedsTime(frequency)) {
                NolaValueRow(stringResource(R.string.scheduled_pick_time), time?.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)) ?: unset,
                    { onOpen(); picker = "time" }, Modifier.testTag("schedule-time"), enabled)
            }
        }
        // A task that was made elsewhere keeps its zone.
        if (zone != ZoneId.systemDefault().id) Note("${stringResource(R.string.scheduled_timezone)} · $zone")
        when (val checked = validateScheduleTime(frequency, value, zone)) {
            is ScheduleTimeValidation.Valid -> Unit
            is ScheduleTimeValidation.Past -> Note(stringResource(R.string.schedule_future_required), wrong = true)
            is ScheduleTimeValidation.Gap -> Note(stringResource(R.string.scheduled_dst_gap), Modifier.testTag("schedule-gap"), wrong = true)
            is ScheduleTimeValidation.Overlap -> {
                Note(stringResource(R.string.scheduled_dst_overlap), Modifier.testTag("schedule-overlap"))
                checked.offsets.forEachIndexed { index, offset ->
                    OutlinedButton(onClick = { local?.let { onChange(it.atOffset(offset).toString()) } }, enabled = enabled,
                        modifier = Modifier.fillMaxWidth().testTag("schedule-overlap-$index")) {
                        Text(stringResource(if (index == 0) R.string.scheduled_dst_first else R.string.scheduled_dst_second,
                            "UTC${if (offset == ZoneOffset.UTC) "+00:00" else offset.id}"))
                    }
                }
            }
            is ScheduleTimeValidation.Invalid -> if (value.isNotBlank()) Note(
                stringResource(if (frequency == "once") R.string.scheduled_time_invalid_once else R.string.scheduled_time_invalid_recurring), wrong = true)
        }
    }

    val confirm = @Composable { ready: Boolean, pick: () -> Unit ->
        TextButton({ pick(); picker = null }, enabled = ready, modifier = Modifier.testTag("schedule-picker-confirm")) { Text(stringResource(R.string.common_confirm)) }
    }
    val cancel = @Composable {
        TextButton({ picker = null }, Modifier.testTag("schedule-picker-cancel")) { Text(stringResource(R.string.common_cancel)) }
    }
    if (picker == "date") {
        val first = date ?: fallback.toLocalDate()
        val state = rememberDatePickerState(initialSelectedDateMillis = first.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli(),
            yearRange = minOf(1900, first.year)..maxOf(2100, first.year))
        DatePickerDialog(onDismissRequest = { picker = null }, confirmButton = {
            confirm(state.selectedDateMillis != null) {
                val selected = Instant.ofEpochMilli(requireNotNull(state.selectedDateMillis)).atZone(ZoneOffset.UTC).toLocalDate()
                if (selected != date) onChange(LocalDateTime.of(selected, time ?: fallback.toLocalTime()).toString())
            }
        }, dismissButton = cancel) { DatePicker(state) }
    }
    if (picker == "time") {
        val first = time ?: fallback.toLocalTime()
        val state = rememberTimePickerState(first.hour, first.minute, DateFormat.is24HourFormat(LocalContext.current))
        NolaAlertDialog(onDismissRequest = { picker = null }, title = { Text(stringResource(R.string.scheduled_pick_time)) }, text = {
            if (LocalConfiguration.current.screenHeightDp < 600 || LocalConfiguration.current.fontScale > 1.3f) TimeInput(state)
            else TimePicker(state)
        }, confirmButton = {
            confirm(true) {
                val selected = LocalTime.of(state.hour, state.minute)
                if (selected != time) onChange(if (frequency == "once") LocalDateTime.of(date ?: fallback.toLocalDate(), selected).toString()
                    else selected.format(DateTimeFormatter.ofPattern("HH:mm")))
            }
        }, dismissButton = cancel)
    }
}

/** A line below a panel of the editor. */
@Composable
internal fun Note(text: String, modifier: Modifier = Modifier, wrong: Boolean = false) = Text(
    text, modifier.padding(horizontal = NolaSpacing.xs), style = MaterialTheme.typography.bodySmall,
    color = if (wrong) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
)
