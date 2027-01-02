// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.domain.model.ChatSearchHit
import com.nola.ui.components.NolaGroupDivider
import com.nola.ui.components.NolaModalBottomSheet
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.NolaTextField
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.delay

/** Finds a message of this chat, also one that is not loaded here. */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun ChatSearchSheet(search: suspend (String) -> List<ChatSearchHit>, open: (String) -> Unit, dismiss: () -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    // The results stay until the next ones are there, so that the list does not blink while typing.
    var found by remember { mutableStateOf<Result<List<ChatSearchHit>>?>(null) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(query) {
        if (query.isBlank()) { found = null; return@LaunchedEffect }
        delay(150)
        found = try { Result.success(search(query)) } catch (stopped: kotlinx.coroutines.CancellationException) { throw stopped } catch (error: Exception) { Result.failure(error) }
    }
    NolaModalBottomSheet(onDismissRequest = dismiss) {
        Column(
            Modifier.fillMaxWidth().fillMaxHeight(.92f).imePadding().navigationBarsPadding().padding(horizontal = NolaSpacing.md),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
        ) {
            // The field exists only inside the sheet's own window.
            LaunchedEffect(Unit) { focus.requestFocus() }
            NolaTextField(
                value = query, onValueChange = { query = it }, label = { Text(stringResource(R.string.chat_search_title)) }, singleLine = true,
                trailingIcon = if (query.isNotEmpty()) ({ IconButton(onClick = { query = "" }) { Icon(NolaIcons.Close, stringResource(R.string.common_dismiss)) } }) else null,
                modifier = Modifier.fillMaxWidth().focusRequester(focus).testTag("chat.search.field"),
            )
            val hits = found?.getOrNull()
            when {
                found?.isFailure == true -> Notice(stringResource(R.string.common_unknown_error))
                hits?.isEmpty() == true -> Notice(stringResource(R.string.chat_no_search_results))
                hits != null -> LazyColumn(Modifier.weight(1f).testTag("chat.search.results")) {
                    itemsIndexed(hits, key = { _, hit -> hit.messageId }) { at, hit ->
                        if (at > 0) NolaGroupDivider()
                        Hit(hit, query) { open(hit.messageId) }
                    }
                }
            }
        }
    }
}

@Composable
private fun Notice(text: String) =
    Text(text, Modifier.padding(vertical = NolaSpacing.md), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)

@Composable
private fun Hit(hit: ChatSearchHit, query: String, open: () -> Unit) {
    val shown = remember(hit.snippet, query) {
        buildAnnotatedString {
            append(hit.snippet)
            query.split(Regex("\\s+")).filter { it.isNotEmpty() }.forEach { word ->
                var at = hit.snippet.indexOf(word, ignoreCase = true)
                while (at >= 0) {
                    addStyle(SpanStyle(fontWeight = FontWeight.SemiBold), at, at + word.length)
                    at = hit.snippet.indexOf(word, at + word.length, ignoreCase = true)
                }
            }
        }
    }
    Column(
        Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = open).heightIn(min = 56.dp).padding(horizontal = NolaSpacing.sm, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(hit.name, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(shown, style = MaterialTheme.typography.bodyMedium, maxLines = 3, overflow = TextOverflow.Ellipsis)
    }
}
