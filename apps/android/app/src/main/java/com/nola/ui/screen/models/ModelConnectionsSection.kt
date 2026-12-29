package com.nola.ui.screen.models

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import com.nola.ui.components.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.nola.R

@Composable
internal fun ModelConnectionsSection(
    state: ModelsUiState,
    refresh: () -> Unit,
    connectHost: () -> Unit,
    manageHost: () -> Unit,
) {
    var showAccountDetails by rememberSaveable { mutableStateOf(false) }
    val showInventory = !state.connectionInventory?.connections.isNullOrEmpty() || state.connectionInventoryFailed
    NolaGroup(stringResource(R.string.model_connections_title)) {
        if (state.connectionInventoryFailed) Text(
            stringResource(R.string.model_connections_failed), Modifier.padding(NolaSpacing.lg),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error,
        )
        state.connectionInventory?.let { inventory ->
            inventory.connections.forEach { connection ->
                val sourceLabel = when (connection.source.lowercase()) {
                    "open_code", "opencode" -> "OpenCode"
                    "dsh", "deepseek_harness", "deepseek-harness" -> "DeepSeek Harness"
                    "claude_code" -> "Claude Code"
                    "codex" -> "Codex"
                    "antigravity", "antigravity_cli", "antigravity-cli", "agy" -> "Antigravity CLI"
                    "cursor_agent", "cursor-agent", "cursor_cli", "cursor-cli", "cursor" -> "Cursor Agent"
                    "kimi_code", "kimi-code", "kimi", "kimi_cli", "kimi-cli" -> "Kimi Code"
                    "qwen_code", "qwen-code", "qwen" -> "Qwen Code"
                    "copilot_cli", "copilot-cli", "github_copilot", "copilot" -> "GitHub Copilot CLI"
                    "goose", "goose_cli", "goose-cli" -> "Goose"
                    else -> connection.source.replace('_', ' ').replaceFirstChar { it.uppercase() }
                }
                val account = inventory.accounts.find { it.id == connection.accountId }?.let {
                    "${it.name} · " + it.state.replace('_', ' ').replaceFirstChar { c -> c.uppercase() }
                }
                Column(Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(connection.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(sourceLabel, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    listOfNotNull(connection.address, account, connection.models.joinToString(" · ")).filter { it.isNotBlank() }.forEach { line ->
                        Text(line, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                }
                NolaGroupDivider()
            }
        }
        Row(
            Modifier.fillMaxWidth().clickable(role = Role.Button) { showAccountDetails = !showAccountDetails }
                .heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(stringResource(if (showAccountDetails) R.string.canonical_hide_details else R.string.model_connections_account_details),
                Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            NolaDisclosureChevron(showAccountDetails, Modifier.size(14.dp))
        }
        AnimatedVisibility(
            visible = showAccountDetails,
            enter = nolaDisclosureEnter(),
            exit = nolaDisclosureExit(),
        ) {
            val note = MaterialTheme.typography.bodySmall.copy(color = MaterialTheme.colorScheme.onSurfaceVariant)
            Column(Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.sm), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!showInventory) {
                    if (state.connectionInventoryLoading) Text(stringResource(R.string.model_connections_loading), style = note)
                    else if (state.connectionInventory != null) Text(stringResource(R.string.model_connections_empty), style = note)
                }
                Text(stringResource(R.string.model_connections_source_boundary), style = note)
                Text(stringResource(R.string.model_connections_host_hint), style = note)
                TextButton(enabled = !state.connectionInventoryLoading, onClick = refresh) { Text(stringResource(R.string.model_connections_refresh)) }
                if (state.webHostUrl.isBlank() || state.webHostToken.isBlank()) {
                    TextButton(onClick = connectHost) { Text(stringResource(R.string.chat_setup_host)) }
                } else if (isRelayLogicalOrigin(state.webHostUrl)) {
                    Text(stringResource(R.string.models_host_relay_manage), style = MaterialTheme.typography.bodyMedium)
                } else {
                    TextButton(enabled = !state.openingHostManagement, onClick = manageHost) {
                        Text(stringResource(R.string.model_connections_host_manage))
                    }
                }
            }
        }
    }
}
