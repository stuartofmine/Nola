// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.home

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import com.nola.data.local.OnCoreChange
import com.nola.ui.components.NolaTopAppBar
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.compose.foundation.layout.imePadding
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.data.repository.ConversationRepository
import com.nola.domain.model.Conversation
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.ui.components.MarkdownRenderer
import com.nola.ui.components.NolaDisclosureChevron
import com.nola.ui.components.NolaGroupDivider
import com.nola.ui.components.NolaListSearch
import com.nola.ui.components.NolaSize
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.nolaGroupItem
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.theme.NolaIcons
import dagger.hilt.android.lifecycle.HiltViewModel
import javax.inject.Inject
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal data class ConversationKnowledgeState(
    val conversations: List<Conversation>? = null,
    val loading: Boolean = false,
    val failed: Boolean = false,
)

@HiltViewModel
internal class ConversationKnowledgeViewModel @Inject constructor(
    private val conversations: ConversationRepository,
) : ViewModel() {
    private val state = MutableStateFlow(ConversationKnowledgeState())
    val uiState = state.asStateFlow()
    init { refresh() }

    fun refresh() {
        if (state.value.loading) return
        state.value = state.value.copy(loading = true, failed = false)
        viewModelScope.launch {
            try {
                val result = withContext(Dispatchers.IO) {
                    conversations.getAllConversations()
                        .filter { it.agentRoomOwner == null && it.hasKnowledgeContent() }
                        .sortedByDescending { it.lastActiveAt }
                }
                state.value = ConversationKnowledgeState(conversations = result)
            } catch (cancelled: CancellationException) {
                state.value = state.value.copy(loading = false)
                throw cancelled
            } catch (_: Exception) {
                state.value = state.value.copy(loading = false, failed = true)
            }
        }
    }
}

internal fun Conversation.hasKnowledgeContent(): Boolean = knowledgePoints.isNotBlank() || wiki.isNotBlank()

private val previewMarkup = Regex("(?m)^\\s*(?:#{1,6}|[-*+>]|\\d+[.)])\\s+|\\*\\*|`")
private val previewWhitespace = Regex("\\s+")

private fun Conversation.knowledgePreview(): String =
    knowledgePoints.ifBlank { wiki }.trimStart().take(240).replace(previewMarkup, "").replace(previewWhitespace, " ").trim()

/** Existing canonical conversation knowledge, read only; editing stays in its original conversation. */
@Composable
internal fun ConversationKnowledgeScreen(
    onOpenConversation: (String) -> Unit,
    onBack: (() -> Unit)?,
    viewModel: ConversationKnowledgeViewModel = hiltViewModel(),
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    val focus = LocalFocusManager.current
    val normalizedQuery = query.trim()
    val allConversations = state.conversations.orEmpty()
    val visibleConversations = remember(allConversations, normalizedQuery) {
        if (normalizedQuery.isEmpty()) allConversations else allConversations.filter { conv ->
            conv.title.orEmpty().contains(normalizedQuery, ignoreCase = true) ||
                conv.knowledgePoints.contains(normalizedQuery, ignoreCase = true) ||
                conv.wiki.contains(normalizedQuery, ignoreCase = true)
        }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { viewModel.refresh() }
    OnCoreChange("conversations") { viewModel.refresh() }
    Column(Modifier.fillMaxSize()) {
        NolaTopAppBar(title = stringResource(R.string.workspace_knowledge), onBack = onBack)
        LazyColumn(Modifier.fillMaxSize().imePadding().testTag("information.knowledge"),
            contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = 6.dp, bottom = 24.dp)) {
            if (allConversations.isNotEmpty()) {
                item {
                    NolaListSearch(
                        value = query, placeholder = stringResource(R.string.knowledge_search_hint), onValueChange = { query = it },
                        onSearch = { focus.clearFocus() }, onClear = { query = "" },
                        modifier = Modifier.padding(bottom = 14.dp).testTag("knowledge.search"),
                    )
                }
            }
            if (state.loading && state.conversations == null) item { CircularProgressIndicator() }
            if (state.failed) item {
                Column {
                    Text(stringResource(R.string.workspace_knowledge_failed), color = MaterialTheme.colorScheme.error)
                    TextButton(onClick = viewModel::refresh, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text(stringResource(R.string.common_retry))
                    }
                }
            }
            if (state.conversations != null && visibleConversations.isEmpty() && !state.failed) item {
                val isSearching = normalizedQuery.isNotEmpty()
                NolaEmptyState(
                    icon = if (isSearching) NolaIcons.Search else NolaIcons.Book,
                    title = stringResource(if (isSearching) R.string.knowledge_search_empty else R.string.workspace_knowledge_empty),
                    message = if (isSearching) null else stringResource(R.string.workspace_knowledge_guide),
                    action = if (isSearching) ({
                        TextButton(onClick = { query = "" }) { Text(stringResource(R.string.notifications_clear_search)) }
                    }) else null,
                )
            }
            itemsIndexed(visibleConversations, key = { _, conversation -> conversation.id }) { index, conversation ->
                Column(Modifier.nolaGroupItem(first = index == 0, last = index == visibleConversations.lastIndex)) {
                    if (index > 0) NolaGroupDivider()
                    KnowledgeRow(conversation) { onOpenConversation(conversation.id) }
                }
            }
        }
    }
}

/** Tapping the row reads the notes in place; the button goes to the conversation they came from. */
@Composable
private fun KnowledgeRow(conversation: Conversation, onOpen: () -> Unit) {
    var expanded by com.nola.ui.components.rememberSaveableFor(conversation.id) { mutableStateOf(false) }
    val title = ConversationTitlePresentationPolicy.displayTitle(conversation.title, conversation.id, stringResource(R.string.chat_new_chat))
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button) { expanded = !expanded }.heightIn(min = NolaSize.rowStandard)
            .padding(start = NolaSpacing.lg, end = NolaSpacing.xs, top = NolaSpacing.sm, bottom = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            AnimatedVisibility(visible = !expanded, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                Text(
                    remember(conversation.knowledgePoints, conversation.wiki) { conversation.knowledgePreview() },
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
            }
        }
        NolaDisclosureChevron(expanded = expanded)
        IconButton(onOpen, Modifier.testTag("knowledge.open.${conversation.id}")) {
            Icon(NolaIcons.External, stringResource(R.string.workspace_knowledge_open), Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    AnimatedVisibility(visible = expanded, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
        SelectionContainer {
            Column(
                Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.lg, bottom = NolaSpacing.md),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (conversation.knowledgePoints.isNotBlank()) MarkdownRenderer(conversation.knowledgePoints, Modifier.fillMaxWidth())
                if (conversation.wiki.isNotBlank()) {
                    Text(stringResource(R.string.chat_conversation_wiki), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    MarkdownRenderer(conversation.wiki, Modifier.fillMaxWidth())
                }
            }
        }
    }
}
