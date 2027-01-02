package com.nola.ui.screen.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.data.repository.MobileBotRecord
import com.nola.domain.model.Conversation
import com.nola.ui.components.NolaBotAvatarBadge
import com.nola.ui.components.rememberBotEditorStrings
import com.nola.ui.components.rememberModelChoiceStrings
import com.nola.ui.theme.NolaIcons

/** The name of a group in the menu of the header. [hint] says what a choice in it does. */
@Composable
internal fun ChatMenuHeading(title: String, hint: String? = null) = Row(
    Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 4.dp).semantics(mergeDescendants = true) { heading() },
    horizontalArrangement = Arrangement.spacedBy(8.dp),
) {
    CompositionLocalProvider(LocalContentColor provides MaterialTheme.colorScheme.onSurfaceVariant) {
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
        hint?.let { Text(it, style = MaterialTheme.typography.labelSmall) }
    }
}

/** The mark in front of a choice. All marks are as wide as a Bot's picture, so that all names start at one line. */
@Composable
internal fun ChatMenuMark(icon: ImageVector) = Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
    Icon(icon, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** The Bots in the menu of the header. A Bot has its own memory, so a chat with messages keeps its partner. */
@Composable
internal fun ChatBotChoices(
    bots: List<MobileBotRecord>, computerName: String?, active: Conversation?, hasMessages: Boolean,
    enabled: Boolean, onSelect: (MobileBotRecord?) -> Unit,
) {
    val words = rememberModelChoiceStrings()
    val copy = rememberBotEditorStrings()
    val (device, host) = bots.partition { it.hostId == null }
    val onHost = active?.executionHostBinding != null

    @Composable
    fun group(title: String, rows: List<MobileBotRecord>, fromHost: Boolean) {
        if (rows.isEmpty()) return
        // A Bot of the computer always starts a conversation of its own there.
        ChatMenuHeading(title, words("newChat").takeIf { hasMessages || fromHost })
        rows.forEach { record ->
            val current = active?.botId == record.bot.id && onHost == fromHost
            DropdownMenuItem(
                modifier = Modifier.testTag("chat.bot." + record.bot.id).semantics { selected = current },
                leadingIcon = { NolaBotAvatarBadge(record.bot.name, record.bot.avatarColor, record.bot.avatarImage, size = 24.dp) },
                text = { Text(record.bot.name, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                trailingIcon = if (current) ({ Icon(NolaIcons.Check, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary) }) else null,
                enabled = enabled, onClick = { if (!current) onSelect(record) },
            )
        }
    }
    group(if (host.isEmpty()) "Bot" else copy("device"), device, false)
    group(listOfNotNull(copy("host"), computerName?.takeIf(String::isNotBlank)).joinToString(" · "), host, true)
    if (active != null && !onHost && !hasMessages) DropdownMenuItem(
        modifier = Modifier.testTag("chat.bot.none"),
        leadingIcon = { ChatMenuMark(NolaIcons.Close) },
        text = { Text(words("withoutBot"), style = MaterialTheme.typography.bodyMedium) },
        enabled = enabled, onClick = { onSelect(null) },
    )
    if (bots.isNotEmpty() || (active != null && !hasMessages)) HorizontalDivider()
}
