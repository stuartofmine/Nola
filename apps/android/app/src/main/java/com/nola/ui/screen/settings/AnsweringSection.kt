// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.OnCoreChange
import com.nola.domain.model.Answering
import com.nola.ui.components.NolaActionButton
import com.nola.ui.components.NolaAlertDialog
import com.nola.ui.components.NolaChoiceRow
import com.nola.ui.components.NolaGroup
import com.nola.ui.components.NolaGroupDivider
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.NolaTextField
import com.nola.ui.components.rememberAnsweringStrings
import dagger.hilt.android.lifecycle.HiltViewModel
import javax.inject.Inject
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

@HiltViewModel
class AnsweringViewModel @Inject constructor(private val runtime: AndroidApplicationRuntime) : ViewModel() {
    private val mutableAnswering = MutableStateFlow<Answering?>(null)
    private val mutableFailed = MutableStateFlow(false)
    private val oneAtATime = Mutex()
    val answering = mutableAnswering.asStateFlow()
    val failed = mutableFailed.asStateFlow()

    fun load() = ask { runtime.answering() }
    fun choose(style: String) = ask { runtime.saveAnswering(style = style) }

    /** Keeps the editor open until Core has the text. */
    fun write(instructions: String, saved: () -> Unit) = ask(saved) { runtime.saveAnswering(instructions = instructions) }

    private fun ask(done: () -> Unit = {}, question: () -> Answering) {
        viewModelScope.launch {
            val answer = oneAtATime.withLock { withContext(Dispatchers.IO) { runCatching(question) } }
            mutableFailed.value = answer.isFailure
            answer.onSuccess { mutableAnswering.value = it; done() }
        }
    }
}

/** How Nola answers in every chat. */
@Composable
internal fun AnsweringSection(model: AnsweringViewModel = hiltViewModel()) {
    val answering by model.answering.collectAsStateWithLifecycle()
    val failed by model.failed.collectAsStateWithLifecycle()
    val words = rememberAnsweringStrings()
    LaunchedEffect(model) { model.load() }
    OnCoreChange("settings") { model.load() }
    var draft by rememberSaveable { mutableStateOf<String?>(null) }
    val shown = answering ?: Answering()
    NolaGroup(words("title")) {
        NolaChoiceRow(
            words("style"), shown.style, shown.styles.map { it.id to it.name }, model::choose,
            Modifier.testTag("settings.replyStyle"), enabled = shown.styles.isNotEmpty(), optionTag = { "settings.replyStyle.$it" },
        )
        NolaGroupDivider()
        SettingsNavRow(
            words("instructions"), shown.instructions.ifBlank { words("none") }, enabled = answering != null,
            modifier = Modifier.testTag("settings.instructions"),
        ) { draft = shown.instructions }
        if (failed && draft == null) {
            NolaGroupDivider()
            SettingsNavRow(stringResource(R.string.settings_load_failed), stringResource(R.string.common_retry)) { model.load() }
        }
    }
    draft?.let { text ->
        val close = { draft = null }
        NolaAlertDialog(
            // A tap beside the dialog must not throw away what was written.
            onDismissRequest = { if (text.trim() == shown.instructions) close() },
            title = { Text(words("instructions")) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
                    Text(words("instructionsHint"), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    NolaTextField(text, { draft = it }, Modifier.fillMaxWidth().testTag("settings.instructions.text"), minLines = 5, maxLines = 12)
                    if (failed) Text(stringResource(R.string.chat_save_failed), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
            },
            confirmButton = {
                NolaActionButton({ model.write(text, close) }, Modifier.heightIn(min = 44.dp).testTag("settings.instructions.save"), enabled = text.trim() != shown.instructions) {
                    Text(stringResource(R.string.common_save))
                }
            },
            dismissButton = { TextButton(close) { Text(stringResource(R.string.common_cancel)) } },
        )
    }
}
