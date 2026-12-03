package com.nola.ui.screen.chat

import com.nola.ui.components.dismissImeOnBlankTap
import com.nola.ui.components.NolaRootPageTitle
import androidx.compose.animation.Crossfade
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material.icons.filled.Close
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.foundation.layout.heightIn
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.withStyle
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.foundation.layout.imePadding
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.material3.OutlinedTextField
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.platform.testTag
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Chat
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nola.ui.components.nolaPageGutter
import com.nola.R
import com.nola.domain.model.Conversation
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaIconBadge
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaSpacing
import java.text.DateFormat
import java.util.Date
import java.util.Locale

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun ConversationListScreen(
    conversations: List<Conversation>,
    currentConversationId: String? = null,
    onConversationSelected: (String) -> Unit,
    onNewConversation: () -> Unit,
    onDeleteConversation: (String) -> Unit,
    search: String,
    onSearchChange: (String) -> Unit,
    listState: LazyListState,
    previews: Map<String, String>,
    drafts: Map<String, String> = emptyMap(),
    activity: Map<String, ChatUiState>,
    experts: Map<String, List<String>> = emptyMap(),
    onLoadPreview: (String) -> Unit,
    error: String? = null,
    onRetry: () -> Unit = {},
    expertChildren: @Composable (Conversation) -> Unit = {},
    onRenameConversation: (String, String) -> Unit = { _, _ -> }
) {
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var deleteTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var menuTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameDraft by rememberSaveable { mutableStateOf("") }
    var needsResponseOnly by rememberSaveable { mutableStateOf(false) }
    val deleteTarget = deleteTargetId?.let { id -> conversations.firstOrNull { it.id == id } }
    val timeFmt = remember(Locale.getDefault()) { DateFormat.getTimeInstance(DateFormat.SHORT, Locale.getDefault()) }
    val dayFmt = remember(Locale.getDefault()) { DateFormat.getDateInstance(DateFormat.SHORT, Locale.getDefault()) }


    renameTargetId?.let { targetId ->
        val renameEnabled = renameDraft.trim().isNotEmpty()
        com.nola.ui.components.NolaAlertDialog(
            modifier = Modifier.dismissImeOnBlankTap(),
            onDismissRequest = { renameTargetId = null },
            title = { Text(stringResource(R.string.chat_rename_conversation)) },
            text = {
                OutlinedTextField(
                    value = renameDraft,
                    onValueChange = { renameDraft = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.chat_conversation_title_hint)) },
                    modifier = Modifier.fillMaxWidth()
                )
            },
            confirmButton = {
                androidx.compose.material3.Button(
                    onClick = {
                        onRenameConversation(targetId, renameDraft)
                        renameTargetId = null
                    },
                    enabled = renameEnabled,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = renameEnabled),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    Text(stringResource(R.string.common_save))
                }
            },
            dismissButton = {
                TextButton(onClick = { renameTargetId = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        )
    }

    deleteTarget?.let { target ->
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { deleteTargetId = null },
            title = { Text(stringResource(R.string.conversation_delete_title)) },
            text = {
                Text(
                    stringResource(
                        R.string.conversation_delete_message,
                        ConversationTitlePresentationPolicy.displayTitle(
                            target.title,
                            target.id,
                            stringResource(R.string.conversation_untitled),
                        ),
                    )
                )
            },
            confirmButton = {
                androidx.compose.material3.Button(
                    onClick = {
                        onDeleteConversation(target.id)
                        deleteTargetId = null
                    },
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    Text(stringResource(R.string.common_delete))
                }
            },
            dismissButton = {
                TextButton(onClick = { deleteTargetId = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        )
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            NolaRootPageTitle(stringResource(R.string.conversations_title), Modifier.padding(horizontal = nolaPageGutter())) {
                IconButton(onClick = onNewConversation, modifier = Modifier.size(48.dp).testTag("chat.conversations.new")) {
                    Icon(painterResource(R.drawable.nola_edit), stringResource(R.string.chat_new_chat))
                }
            }
        }
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            OutlinedTextField(value = search, onValueChange = onSearchChange,
                placeholder = { Text(stringResource(R.string.conversations_search_title)) }, singleLine = true,
                leadingIcon = { Icon(painterResource(R.drawable.nola_search), contentDescription = null, modifier = Modifier.size(17.dp)) },
                trailingIcon = if (search.isNotEmpty()) { {
                    IconButton(onClick = { onSearchChange("") }) {
                        Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.notifications_clear_search))
                    }
                } } else null,
                shape = RoundedCornerShape(999.dp),
                colors = OutlinedTextFieldDefaults.colors(
                    unfocusedContainerColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.05f),
                    focusedContainerColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.06f),
                    unfocusedBorderColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.35f),
                    focusedBorderColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.28f)
                ),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { focusManager.clearFocus(); keyboard?.hide() }),
                modifier = Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = nolaPageGutter(), vertical = 8.dp).testTag("chat.conversations.search"))
            if (error != null) {
                Text(error, Modifier.padding(horizontal = nolaPageGutter(), vertical = 8.dp), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = onRetry) { Text(stringResource(R.string.common_retry)) }
            }
            val waitingCount = conversations.count { activity[it.id]?.isWaitingForUser == true }
            val chipColors = com.nola.ui.components.nolaChoiceChipColors()
            Row(
                Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(horizontal = nolaPageGutter(), vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                FilterChip(
                    selected = !needsResponseOnly,
                    onClick = { needsResponseOnly = false },
                    colors = chipColors,
                    border = com.nola.ui.components.nolaChoiceChipBorder(selected = !needsResponseOnly),
                    shape = CircleShape,
                    label = { Text(stringResource(R.string.activity_all)) },
                )
                FilterChip(
                    selected = needsResponseOnly,
                    onClick = { needsResponseOnly = true },
                    colors = chipColors,
                    border = com.nola.ui.components.nolaChoiceChipBorder(selected = needsResponseOnly),
                    shape = CircleShape,
                    label = {
                        val base = stringResource(R.string.conversations_waiting)
                        Text(if (waitingCount > 0) "$base ($waitingCount)" else base)
                    },
                )
            }
            val visible = conversations.filter {
                (!needsResponseOnly || activity[it.id]?.isWaitingForUser == true) &&
                    (search.isBlank() || it.title.orEmpty().contains(search.trim(), true) || drafts[it.id].orEmpty().contains(search.trim(), true) ||
                        previews[it.id].orEmpty().contains(search.trim(), true))
            }
            LazyColumn(
                state = listState,
                contentPadding = PaddingValues(bottom = 88.dp),
                modifier = Modifier.widthIn(max = 720.dp).fillMaxSize().testTag("chat.conversations.list")
            ) {
                if (visible.isEmpty()) item {
                    val unfiltered = search.isBlank() && !needsResponseOnly
                    NolaEmptyState(
                        icon = if (unfiltered) Icons.AutoMirrored.Filled.Chat else Icons.Filled.Search,
                        title = stringResource(if (unfiltered) R.string.conversations_empty_message else R.string.conversations_no_results),
                    )
                }
                items(visible, key = { it.id }) { conv ->
                    LaunchedEffect(conv.id, conv.lastActiveAt) { onLoadPreview(conv.id) }
                    val displayedTitle = ConversationTitlePresentationPolicy.displayTitle(
                        conv.title,
                        conv.id,
                        stringResource(R.string.chat_new_chat)
                    )
                    val isBusy = activity[conv.id]?.processingState?.blocksInput == true
                    val isCurrent = currentConversationId != null && conv.id == currentConversationId
                    Row(Modifier.fillMaxWidth()
                        .padding(horizontal = 10.dp, vertical = 2.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(if (isCurrent) MaterialTheme.colorScheme.onSurface.copy(alpha = 0.07f) else Color.Transparent)
                        .combinedClickable(onClick = { onConversationSelected(conv.id) }, onLongClick = { menuTargetId = conv.id })
                        .testTag("chat.conversation.${conv.id}").padding(start = 12.dp, top = 12.dp, bottom = 12.dp, end = 6.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Row(verticalAlignment = Alignment.Top) {
                                Text(displayedTitle,
                                    modifier = Modifier.weight(1f), style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, lineHeight = 23.sp, fontWeight = FontWeight.Medium),
                                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Spacer(Modifier.width(8.dp))
                                if (conv.lastActiveAt > 0L) {
                                    Text((if (android.text.format.DateUtils.isToday(conv.lastActiveAt)) timeFmt else dayFmt).format(Date(conv.lastActiveAt)),
                                        style = MaterialTheme.typography.labelSmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
                                        color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 3.dp))
                                }
                            }
                            val live = activity[conv.id]
                            val draft = drafts[conv.id].orEmpty()
                            val status = when {
                                draft.isNotBlank() -> stringResource(R.string.chat_draft)
                                live?.isWaitingForUser == true -> stringResource(R.string.conversations_waiting)
                                live?.processingState?.blocksInput == true -> stringResource(R.string.conversations_running)
                                else -> null
                            }
                            val preview = draft.takeIf { it.isNotBlank() } ?: live?.currentResponse?.takeIf { it.isNotBlank() } ?: previews[conv.id].orEmpty()
                            Text(buildAnnotatedString {
                                if (status != null) {
                                    withStyle(SpanStyle(color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.Medium)) { append(status) }
                                    if (preview.isNotBlank()) append(" · ")
                                }
                                append(preview)
                            }, style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp, lineHeight = 22.sp),
                                color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        Box {
                            IconButton(onClick = { menuTargetId = conv.id }) {
                                Icon(
                                    Icons.Filled.MoreVert,
                                    contentDescription = stringResource(R.string.conversation_more_options, displayedTitle),
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                            DropdownMenu(
                                expanded = menuTargetId == conv.id,
                                onDismissRequest = { menuTargetId = null }
                            ) {
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.chat_rename_conversation)) },
                                    onClick = {
                                        val targetId = conv.id
                                        menuTargetId = null
                                        renameTargetId = targetId
                                        renameDraft = displayedTitle
                                    }
                                )
                                DropdownMenuItem(
                                    text = {
                                        Text(
                                            stringResource(R.string.common_delete),
                                            color = if (!isBusy) NolaColors.danger else NolaColors.danger.copy(alpha = 0.38f)
                                        )
                                    },
                                    enabled = !isBusy,
                                    onClick = {
                                        menuTargetId = null
                                        deleteTargetId = conv.id
                                    }
                                )
                            }
                        }
                    }
                    if (conv.id != visible.lastOrNull()?.id) HorizontalDivider(
                        modifier = Modifier.padding(horizontal = nolaPageGutter()), thickness = 0.5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant)
                }
            }
        }
    }
}
