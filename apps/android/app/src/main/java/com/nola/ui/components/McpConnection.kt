// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.domain.model.McpServerConfig

/** What a person started on the connection of one server. Core tells how it ended, through the state of the server. */
data class McpContact(
    val serverId: String, val checkedBefore: Long? = null, val opening: Boolean = false,
    val inBrowser: Boolean = false, val failure: String? = null,
)

/** The words of a button start where the other words start. */
private val QUIET = PaddingValues(horizontal = 0.dp, vertical = 8.dp)

/** One dot and a few words: what the last contact with a server showed. */
@Composable
fun McpState(server: McpServerConfig, modifier: Modifier = Modifier, checking: Boolean = false) {
    val available = server.availability == "available"
    val (words, tone) = when {
        checking -> R.string.mcp_state_checking to MaterialTheme.colorScheme.outline
        available -> R.string.mcp_state_available to NolaColors.success
        server.availability == "authorization_required" -> R.string.mcp_state_sign_in to NolaColors.warning
        server.availability == "unavailable" -> R.string.mcp_state_unavailable to MaterialTheme.colorScheme.error
        else -> R.string.mcp_state_unknown to MaterialTheme.colorScheme.outline
    }
    val offers = server.tools.size + server.resources.size + server.resourceTemplates.size + server.prompts.size
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(7.dp).background(tone, CircleShape))
        Text(
            stringResource(words) + if (available && !checking && offers > 0) " · " + stringResource(R.string.chat_host_mcp_catalog_count, offers) else "",
            style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun McpConnection(
    server: McpServerConfig, contact: McpContact?, onCheck: () -> Unit, onSignIn: () -> Unit, onSignOut: () -> Unit, modifier: Modifier = Modifier,
) {
    val mine = contact?.takeIf { it.serverId == server.serverId }
    val checking = mine?.checkedBefore == server.checkedAtMs || mine?.opening == true
    val needsSignIn = server.availability == "authorization_required"
    Surface(modifier.fillMaxWidth(), shape = MaterialTheme.shapes.medium, color = MaterialTheme.colorScheme.background) {
        Column(Modifier.padding(start = 14.dp, end = 14.dp, top = 12.dp, bottom = 6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            McpState(server, Modifier.semantics { liveRegion = LiveRegionMode.Polite }, checking)
            val reason = when {
                mine?.failure != null -> mine.failure
                mine?.inBrowser == true && needsSignIn -> stringResource(R.string.mcp_finish_sign_in)
                server.availability == "unavailable" && !checking -> server.error
                else -> null
            }
            if (!reason.isNullOrBlank()) Text(
                reason, style = MaterialTheme.typography.bodySmall, maxLines = 8,
                color = if (mine?.failure != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(20.dp)) {
                if (needsSignIn) NolaActionButton(onSignIn, Modifier.heightIn(min = 44.dp).testTag("mcp.sign_in"), enabled = !checking) { Text(stringResource(R.string.mcp_sign_in)) }
                TextButton(onCheck, Modifier.heightIn(min = 44.dp).testTag("mcp.check"), enabled = !checking, contentPadding = QUIET) { Text(stringResource(R.string.mcp_check_again)) }
                if (server.signedIn) TextButton(onSignOut, Modifier.heightIn(min = 44.dp).testTag("mcp.sign_out"), enabled = !checking, contentPadding = QUIET) { Text(stringResource(R.string.mcp_sign_out)) }
            }
        }
    }
}
