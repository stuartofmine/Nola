// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.scheduled

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.nola.R
import com.nola.data.local.OnCoreChange
import com.nola.data.repository.AutomationSourceChoice
import com.nola.data.repository.ScheduledTask
import com.nola.data.repository.TaskSchedule
import com.nola.data.repository.isValidCron
import com.nola.ui.components.*
import com.nola.ui.screen.home.DataSourcesScreen
import java.net.URI
import java.text.DateFormatSymbols
import java.time.Instant
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.temporal.ChronoUnit
import java.util.Calendar
import kotlinx.coroutines.CancellationException

internal class TaskDraft(val name: String, val prompt: String, val schedule: TaskSchedule, val source: String?, val url: String)

/** Null for a new task. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ScheduledTaskEditor(
    task: ScheduledTask?, loadSources: suspend () -> List<AutomationSourceChoice>, saving: Boolean, failure: String?,
    /** Switched on again after its time: it opens with a new one. */
    renews: Boolean = false,
    onDismiss: () -> Unit, onSave: (TaskDraft) -> Unit,
) {
    val zone = task?.schedule?.timezone ?: ZoneId.systemDefault().id
    val locale = LocalConfiguration.current.locales[0]
    fun nextHour() = ZonedDateTime.now(ZoneId.of(zone)).plusHours(1).truncatedTo(ChronoUnit.HOURS).toOffsetDateTime().toString()
    val saved = listOf(task?.name.orEmpty(), task?.prompt.orEmpty(), task?.sourceId.orEmpty(), task?.url.orEmpty(),
        task?.schedule?.frequency ?: "daily", task?.schedule?.time ?: "09:00", (task?.schedule?.weekday ?: Calendar.getInstance().get(Calendar.DAY_OF_WEEK)).toString(), task?.schedule?.cron.orEmpty(),
        task?.schedule?.runAtMs?.let { Instant.ofEpochMilli(it).atZone(ZoneId.of(zone)).toOffsetDateTime().toString() }.orEmpty())
    val first = remember { if (renews) saved.dropLast(1) + nextHour() else saved }
    val fields = first.mapIndexed { at, value -> rememberSaveable(task?.id, at) { mutableStateOf(value) } }
    var name by fields[0]
    var prompt by fields[1]
    var source by fields[2]
    var url by fields[3]
    var frequency by fields[4]
    var time by fields[5]
    var weekday by fields[6]
    var cron by fields[7]
    var moment by fields[8]
    val once = frequency == "once"
    var asksToDiscard by rememberSaveable { mutableStateOf(false) }
    val changed = fields.map { it.value } != first

    var managesSources by rememberSaveable { mutableStateOf(false) }
    var readAgain by remember { mutableIntStateOf(0) }
    var sources by remember { mutableStateOf<List<AutomationSourceChoice>?>(null) }
    var sourcesFailed by remember { mutableStateOf(false) }
    LaunchedEffect(readAgain) {
        sourcesFailed = false
        try { sources = loadSources() } catch (cancelled: CancellationException) { throw cancelled } catch (_: Exception) { sourcesFailed = true }
    }
    OnCoreChange("data_sources") { readAgain++ }
    val chosen = sources?.find { it.id == source }
    // It was deleted, or may no longer be read. The task keeps it until another one is chosen.
    val sourceIsGone = source.isNotEmpty() && sources != null && chosen == null

    val cronIsWrong = remember(frequency, cron) { frequency == "custom_cron" && !isValidCron(cron) }
    val schedule = if (task != null && fields.drop(4).map { it.value } == saved.drop(4)) task.schedule else
        (validateScheduleTime(frequency, if (once) moment else time, zone) as? ScheduleTimeValidation.Valid)?.takeUnless { cronIsWrong }?.let {
            TaskSchedule(frequency, it.wireValue.takeIf { automationFrequencyNeedsTime(frequency) && !once }, weekday.toInt().takeIf { frequency == "weekly" },
                cron.trim().takeIf { frequency == "custom_cron" }, if (once) OffsetDateTime.parse(it.wireValue).toInstant().toEpochMilli() else null, zone)
        }
    val urlIsWrong = url.isNotBlank() && !isWebAddress(url)
    val leave = { if (!saving) { if (changed) asksToDiscard = true else onDismiss() } }

    if (asksToDiscard) NolaConfirmDialog(
        stringResource(R.string.scheduled_discard_title), stringResource(R.string.scheduled_discard_message),
        stringResource(R.string.scheduled_discard_changes), stringResource(R.string.scheduled_keep_editing),
        onDismiss = { asksToDiscard = false }, onConfirm = { asksToDiscard = false; onDismiss() },
    )
    if (managesSources) {
        val close = { managesSources = false; readAgain += 1 }
        Dialog(close, DialogProperties(usePlatformDefaultWidth = false)) {
            Surface(Modifier.fillMaxSize()) { Column(Modifier.safeDrawingPadding()) { DataSourcesScreen(onBack = close) } }
        }
    }

    NolaModalBottomSheet(onDismissRequest = leave, grouped = true, sheetState = rememberGuardedEditorSheetState(saving, changed) { asksToDiscard = true }) {
        // The sheet owns its own focus manager and input connection.
        val focus = LocalFocusManager.current
        val keyboard = LocalSoftwareKeyboardController.current
        val finishInput = { focus.clearFocus(); keyboard?.hide(); Unit }
        LazyColumn(
            Modifier.imePadding().navigationBarsPadding().testTag("scheduled.editor"),
            contentPadding = PaddingValues(start = NolaSpacing.lg, end = NolaSpacing.lg, bottom = NolaSpacing.xl),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.lg),
        ) {
            item {
                Text(stringResource(if (task != null) R.string.scheduled_action_editor_edit else R.string.scheduled_action_editor_new),
                    Modifier.padding(horizontal = NolaSpacing.xs), style = MaterialTheme.typography.titleLarge)
            }
            item {
                Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                    NolaTextField(name, { name = it }, Modifier.fillMaxWidth().testTag("scheduled.name"), enabled = !saving, singleLine = true,
                        label = { Text(stringResource(R.string.scheduled_name)) }, placeholder = { Text(stringResource(R.string.scheduled_name_placeholder)) },
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done), keyboardActions = KeyboardActions(onDone = { finishInput() }))
                    NolaTextField(prompt, { prompt = it }, Modifier.fillMaxWidth().testTag("scheduled-task-instruction"), enabled = !saving, minLines = 3,
                        label = { Text(stringResource(R.string.scheduled_task_instruction)) },
                        placeholder = { Text(stringResource(if (source.isEmpty()) R.string.scheduled_task_instruction_help else R.string.scheduled_task_instruction_optional)) })
                }
            }
            item {
                Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                    ScheduleTimeFields(frequency, if (once) moment else time, zone, enabled = !saving, onOpen = finishInput, leading = {
                        NolaChoiceRow(stringResource(R.string.scheduled_schedule), frequency, TASK_FREQUENCIES.map { it to scheduleFrequencyLabel(it) }, { value ->
                            // What a picker shows counts, also when nobody touched it.
                            if (value == "once" && validateScheduleTime(value, moment, zone) !is ScheduleTimeValidation.Valid)
                                moment = nextHour()
                            frequency = value
                        }, Modifier.testTag("scheduled.frequency"), enabled = !saving, optionTag = { "scheduled.frequency.$it" }, placeholder = frequency, onOpen = finishInput)
                        if (automationFrequencyNeedsTime(frequency)) NolaGroupDivider()
                        if (frequency == "weekly") {
                            val names = DateFormatSymbols.getInstance(locale).weekdays
                            val monday = Calendar.getInstance(locale).firstDayOfWeek
                            NolaChoiceRow(stringResource(R.string.scheduled_weekday_label), weekday, (0..6).map { (monday - 1 + it) % 7 + 1 }.map { "$it" to names[it] }, { weekday = it },
                                Modifier.testTag("scheduled.weekday"), enabled = !saving, onOpen = finishInput)
                            NolaGroupDivider()
                        }
                    }) { if (once) moment = it else time = it }
                    if (frequency == "custom_cron") NolaTextField(
                        cron, { cron = it }, Modifier.fillMaxWidth().testTag("schedule-cron"), enabled = !saving, isError = cron.isNotBlank() && cronIsWrong, singleLine = true,
                        label = { Text(stringResource(R.string.scheduled_cron_label)) }, placeholder = { Text("0 */2 * * 1-5") },
                        supportingText = if (cron.isNotBlank() && cronIsWrong) { { Text(stringResource(R.string.scheduled_cron_invalid)) } } else null,
                    )
                    if (frequency == "manual") Note(stringResource(R.string.scheduled_manual_hint))
                }
            }
            item {
                Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                    NolaGroup {
                        NolaChoiceRow(stringResource(R.string.scheduled_source), source, listOf("" to stringResource(R.string.scheduled_source_none)) + sources.orEmpty().map { it.id to it.name },
                            { source = it }, Modifier.testTag("scheduled.source"), enabled = !saving, optionTag = { "scheduled.source.$it" },
                            placeholder = if (sourceIsGone) stringResource(R.string.data_sources_status_unavailable) else "…", onOpen = finishInput)
                        NolaGroupDivider()
                        NolaValueRow(stringResource(R.string.scheduled_source_manage), "", { finishInput(); managesSources = true }, Modifier.testTag("scheduled.source.manage"), enabled = !saving, opensPage = true)
                    }
                    when {
                        sourcesFailed -> Note(stringResource(R.string.scheduled_sources_failed), wrong = true)
                        sourceIsGone -> Note(stringResource(R.string.scheduled_source_reselect), Modifier.testTag("scheduled.source.gone"), wrong = true)
                        chosen?.localOnly == true -> Note(stringResource(R.string.scheduled_source_local_only))
                    }
                    // Only tasks of earlier versions name a page.
                    if (!task?.url.isNullOrBlank() && source.isEmpty()) NolaTextField(
                        url, { url = it }, Modifier.fillMaxWidth().testTag("scheduled.url"), enabled = !saving, isError = urlIsWrong, singleLine = true,
                        supportingText = if (urlIsWrong) { { Text(stringResource(R.string.models_endpoint_invalid_url)) } } else null,
                        label = { Text(stringResource(R.string.scheduled_url)) }, placeholder = { Text(stringResource(R.string.scheduled_url_placeholder)) },
                    )
                }
            }
            item {
                if (failure != null) Note(failure, Modifier.padding(bottom = NolaSpacing.sm).testTag("schedule-save-error"), wrong = true)
                NolaActionButton(
                    onClick = {
                        val words = prompt.trim()
                        // Without a name it is called what it is about.
                        val label = name.trim().ifEmpty { chosen?.name ?: words.lineSequence().first().take(40) }
                        onSave(TaskDraft(label, words, requireNotNull(schedule), source.ifEmpty { null }, url.trim()))
                    },
                    enabled = !saving && schedule != null && (prompt.isNotBlank() || source.isNotEmpty()) && !urlIsWrong && (!sourceIsGone || source == task?.sourceId),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("schedule-save"),
                ) { Text(stringResource(if (saving) R.string.scheduled_saving else R.string.common_save)) }
                TextButton(leave, enabled = !saving, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_cancel)) }
            }
        }
    }
}

@Composable
private fun scheduleFrequencyLabel(value: String): String = stringResource(when (value) {
    "once" -> R.string.scheduled_once; "daily" -> R.string.scheduled_daily; "weekdays" -> R.string.scheduled_weekdays
    "weekly" -> R.string.scheduled_weekly; "monthly" -> R.string.scheduled_monthly; "hourly" -> R.string.scheduled_hourly
    "every_30m" -> R.string.scheduled_every_30m; "every_15m" -> R.string.scheduled_every_15m; "every_5m" -> R.string.scheduled_every_5m
    "custom_cron" -> R.string.scheduled_custom_cron; else -> R.string.scheduled_manual
})

private fun isWebAddress(text: String): Boolean = runCatching { URI(text.trim()) }.getOrNull()
    ?.let { it.scheme?.lowercase() in setOf("http", "https") && !it.host.isNullOrBlank() } == true
