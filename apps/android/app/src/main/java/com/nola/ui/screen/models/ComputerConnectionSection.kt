// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.models

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.local.datastore.SavedWebHostProfile
import com.nola.data.remote.DiscoveredLanHost
import com.nola.ui.components.*
import com.nola.ui.theme.NolaIcons

@Composable
internal fun ConnectionGroup(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(
        modifier.fillMaxWidth(), shape = RoundedCornerShape(NolaRadius.card),
        color = MaterialTheme.colorScheme.surface, contentColor = MaterialTheme.colorScheme.onSurface,
    ) { Column(content = content) }
}

@Composable
internal fun ConnectionFormGroup(title: String? = null, content: @Composable ColumnScope.() -> Unit) {
    ConnectionGroup {
        Column(
            Modifier.fillMaxWidth().padding(NolaSpacing.lg),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            if (title != null) {
                Text(title, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold)
            }
            content()
        }
    }
}

@Composable
private fun RowDivider() {
    HorizontalDivider(
        Modifier.padding(start = NolaSpacing.lg + NolaSpacing.xl + NolaSpacing.md),
        color = NolaColors.hairlineBorder,
    )
}

@Composable
private fun ConnectionRow(
    title: String, icon: @Composable () -> Unit, onClick: () -> Unit, modifier: Modifier = Modifier,
    detail: String? = null, enabled: Boolean = true, navigation: Boolean = true, destructive: Boolean = false,
    primary: Boolean = false, actionLabel: String? = null,
) {
    val tint = if (destructive) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    Row(
        modifier.fillMaxWidth().clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = NolaSize.rowStandard).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
    ) {
        CompositionLocalProvider(LocalContentColor provides if (destructive || primary) tint else MaterialTheme.colorScheme.onSurfaceVariant) {
            Box(Modifier.size(NolaSpacing.xl), contentAlignment = Alignment.Center) { icon() }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, color = tint,
                fontWeight = if (primary) FontWeight.Medium else null)
            if (!detail.isNullOrBlank()) Text(
                detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
        }
        if (actionLabel != null) Text(actionLabel, style = MaterialTheme.typography.bodyMedium, color = tint)
        if (navigation) NolaPageChevron()
    }
}

@Composable
private fun HandoffRow(onClick: () -> Unit, hint: String? = null) {
    ConnectionRow(
        title = stringResource(R.string.handoff_choose), detail = hint, primary = true,
        icon = { Icon(NolaIcons.Chat, null, Modifier.size(20.dp)) },
        onClick = onClick, modifier = Modifier.testTag("models.host.handoff"),
    )
}

@Composable
internal fun PeerConnectionCardHeader(
    icon: ImageVector,
    title: String,
    badge: String,
    description: String,
    accentColor: Color,
    modifier: Modifier = Modifier,
) {
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
        Row(
            Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
        ) {
            Icon(icon, null, Modifier.size(18.dp), tint = accentColor)
            Text(
                title,
                Modifier.weight(1f).semantics { heading() },
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
            Surface(
                shape = CircleShape,
                color = accentColor.copy(alpha = 0.14f),
                border = BorderStroke(1.dp, accentColor.copy(alpha = 0.28f)),
            ) {
                Text(
                    badge,
                    Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = accentColor,
                )
            }
        }
        Text(
            description,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
internal fun LanDiscoveryRows(
    searching: Boolean,
    discoveredHosts: List<DiscoveredLanHost>,
    onToggleScan: () -> Unit,
    onPairDiscovered: (DiscoveredLanHost) -> Unit,
    enabled: Boolean = true,
    tagPrefix: String = "models.host",
) {
    ConnectionRow(
        title = stringResource(if (searching) R.string.host_lan_discovering else R.string.host_lan_discover_button),
        icon = {
            if (searching) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
            else Icon(NolaIcons.Wifi, null, Modifier.size(21.dp))
        },
        onClick = onToggleScan,
        modifier = Modifier.testTag("$tagPrefix.lan_discovery"),
        enabled = enabled,
        navigation = false,
        actionLabel = if (searching) stringResource(R.string.models_stop) else null,
    )
    AnimatedVisibility(discoveredHosts.isNotEmpty(), enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
        Column(Modifier.fillMaxWidth().testTag("$tagPrefix.lan_results")) {
            discoveredHosts.forEach { host ->
                key(host.id) {
                    RowDivider()
                    ConnectionRow(
                        title = host.displayName,
                        detail = host.origin,
                        icon = { Icon(painterResource(R.drawable.nola_host), null, Modifier.size(20.dp)) },
                        onClick = { onPairDiscovered(host) },
                        enabled = enabled,
                        modifier = Modifier.testTag("$tagPrefix.lan_item." + host.id),
                    )
                }
            }
        }
    }
}

@Composable
internal fun PairComputerSection(
    hasActive: Boolean, onAdd: () -> Unit, onChooseChat: (() -> Unit)?,
    searching: Boolean, discoveredHosts: List<DiscoveredLanHost>, onToggleScan: () -> Unit,
    onPairDiscovered: (DiscoveredLanHost) -> Unit,
) {
    val mobileStrings = rememberConnectionStrings("share.mobile")
    if (hasActive) {
        ConnectionGroup {
            ConnectionRow(
                title = stringResource(R.string.host_add_button), icon = { Icon(NolaIcons.Plus, null) },
                onClick = onAdd, modifier = Modifier.testTag("models.host.add"),
            )
            if (onChooseChat != null) {
                RowDivider()
                HandoffRow(onChooseChat, hint = stringResource(R.string.handoff_connect_hint))
            }
        }
        return
    }

    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
        // Peer Card 1: Cross-network Encrypted Relay (QR / Link)
        ConnectionGroup(Modifier.testTag("models.host.peer.relay")) {
            Column(Modifier.fillMaxWidth().padding(NolaSpacing.lg), verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
                PeerConnectionCardHeader(
                    icon = NolaIcons.Shield,
                    title = mobileStrings("relayTitle"),
                    badge = mobileStrings("relayBadge"),
                    description = mobileStrings("relayDesc"),
                    accentColor = MaterialTheme.colorScheme.primary,
                )
                NolaActionButton(onAdd, Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).testTag(MODEL_HOST_CONNECTION_TEST_TAG)) {
                    Icon(NolaIcons.Scan, null, Modifier.size(19.dp))
                    Spacer(Modifier.width(NolaSpacing.sm))
                    Text(stringResource(R.string.host_add_button))
                }
            }
        }

        // Peer Card 2: Same-Wi-Fi Direct LAN (Expanded by default, zero relay / zero quota)
        ConnectionGroup(Modifier.testTag("models.host.peer.lan")) {
            Column(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.lg, top = NolaSpacing.lg, bottom = NolaSpacing.xs)) {
                PeerConnectionCardHeader(
                    icon = NolaIcons.Wifi,
                    title = mobileStrings("lanPeerTitle"),
                    badge = mobileStrings("lanPeerBadge"),
                    description = mobileStrings("lanPeerDesc"),
                    accentColor = NolaColors.success,
                )
            }
            LanDiscoveryRows(
                searching = searching,
                discoveredHosts = discoveredHosts,
                onToggleScan = onToggleScan,
                onPairDiscovered = onPairDiscovered,
            )
            RowDivider()
            ConnectionRow(
                title = stringResource(R.string.models_web_host_setup_title),
                icon = { Icon(NolaIcons.Link, null, Modifier.size(20.dp)) },
                onClick = onAdd,
                modifier = Modifier.testTag("models.host.lan_direct_entry"),
            )
        }
    }
}

@Composable
private fun hostTransportTitle(tag: String?): String? = when (tag) {
    "LAN" -> stringResource(R.string.host_transport_lan)
    "Relay E2EE" -> stringResource(R.string.host_transport_relay)
    "Direct" -> stringResource(R.string.host_transport_direct)
    "Tailcat" -> stringResource(R.string.host_transport_tailcat)
    else -> null
}

@Composable
internal fun ActiveHostOverviewCard(
    hostName: String, online: Boolean?, transportTag: String?, latencyMs: Int?, workspaceRoot: String?,
    isScratchWorkspace: Boolean, defaultModelName: String?, modelCount: Int, isSelected: Boolean, activating: Boolean,
    refreshing: Boolean = false,
    onRefresh: (() -> Unit)? = null,
    onActivate: () -> Unit, onChooseChat: (() -> Unit)?, onOpenWorkspacePicker: () -> Unit,
    onOpenModelsSheet: () -> Unit, onEditConnection: () -> Unit,
) {
    val accent = when (online) {
        true -> NolaColors.success
        false -> MaterialTheme.colorScheme.onSurfaceVariant
        null -> NolaColors.warning
    }
    val statusLine = listOfNotNull(
        stringResource(when (online) {
            true -> R.string.host_status_online
            false -> R.string.host_status_offline
            null -> R.string.models_web_host_checking
        }),
        hostTransportTitle(transportTag),
        latencyMs?.takeIf { online == true }?.let { stringResource(R.string.host_latency_ms_format, it) },
    ).joinToString(" · ")
    ConnectionGroup(Modifier.testTag("models.host.overview").animateContentSize(nolaTween(NolaMotion.base))) {
        Row(
            Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.sm, top = NolaSpacing.md, bottom = NolaSpacing.md),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            Box(
                Modifier.size(42.dp).background(accent.copy(alpha = 0.14f), CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Icon(painterResource(R.drawable.nola_host), null, Modifier.size(22.dp), tint = accent)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(hostName, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    if (isSelected) {
                        Surface(
                            shape = CircleShape,
                            color = NolaColors.success.copy(alpha = 0.14f),
                        ) {
                            Text(
                                stringResource(R.string.host_roster_active_badge),
                                Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                style = MaterialTheme.typography.labelSmall,
                                fontWeight = FontWeight.SemiBold,
                                color = NolaColors.success,
                            )
                        }
                    }
                }
                HostStatusLine(online == true, statusLine)
            }
            if (onRefresh != null) {
                IconButton(onClick = onRefresh, enabled = !refreshing, modifier = Modifier.testTag("models.host.overview.refresh")) {
                    if (refreshing) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    } else {
                        Icon(NolaIcons.Refresh, stringResource(R.string.common_refresh),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
                    }
                }
            }
            IconButton(onEditConnection, Modifier.testTag(MODEL_HOST_CONNECTION_TEST_TAG)) {
                Icon(NolaIcons.Settings, stringResource(R.string.models_web_host_setup_title),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
            }
        }
        if (onChooseChat != null || !isSelected) {
            Row(
                Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.lg, bottom = NolaSpacing.md),
                horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (onChooseChat != null) {
                    NolaActionButton(
                        onClick = onChooseChat,
                        modifier = Modifier.weight(1f).heightIn(min = 42.dp).testTag("models.host.handoff"),
                    ) {
                        Icon(NolaIcons.Chat, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(stringResource(R.string.handoff_choose), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                if (!isSelected) {
                    FilledTonalButton(
                        onClick = onActivate,
                        enabled = !activating,
                        modifier = Modifier.heightIn(min = 42.dp).testTag("models.host.makeDefault"),
                    ) {
                        if (activating) {
                            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                        } else {
                            Icon(NolaIcons.CheckCircle, null, Modifier.size(17.dp))
                            Spacer(Modifier.width(5.dp))
                            Text(stringResource(R.string.host_use_active_button), maxLines = 1)
                        }
                    }
                }
            }
        }
        HorizontalDivider(Modifier.padding(horizontal = NolaSpacing.lg), color = NolaColors.hairlineBorder)
        val workspace = hostWorkspaceCompactPath(workspaceRoot, stringResource(R.string.host_workspace_pill_default))
        ConnectionRow(
            title = stringResource(R.string.host_overview_workspace),
            detail = if (isScratchWorkspace) stringResource(R.string.host_workspace_sandbox_badge) + " · " + workspace else workspace,
            icon = { Icon(painterResource(R.drawable.nola_folder), null, Modifier.size(20.dp)) },
            onClick = onOpenWorkspacePicker, modifier = Modifier.testTag("models.host.overview.workspace"),
        )
        RowDivider()
        ConnectionRow(
            title = stringResource(R.string.host_overview_models),
            detail = when {
                defaultModelName != null && modelCount > 1 -> stringResource(R.string.host_models_summary_format, defaultModelName, modelCount)
                defaultModelName != null -> defaultModelName
                else -> stringResource(R.string.host_overview_no_models)
            },
            icon = { Icon(painterResource(R.drawable.nola_models), null, Modifier.size(20.dp)) },
            onClick = onOpenModelsSheet, modifier = Modifier.testTag("models.host.overview.models"),
        )
    }
}

@Composable
internal fun HostManagementSection(
    relay: Boolean, opening: Boolean, onManage: () -> Unit, onDisconnect: () -> Unit,
) {
    ConnectionGroup {
        if (!relay) {
            ConnectionRow(
                title = stringResource(R.string.model_connections_host_manage), enabled = !opening,
                icon = {
                    if (opening) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                    else Icon(NolaIcons.External, null, Modifier.size(20.dp))
                },
                onClick = onManage, navigation = false, modifier = Modifier.testTag("models.web_host.manage"),
            )
            RowDivider()
        }
        ConnectionRow(
            title = stringResource(R.string.models_web_host_disconnect), navigation = false, destructive = true,
            icon = { Icon(NolaIcons.Unlink, null, Modifier.size(20.dp)) },
            onClick = onDisconnect, modifier = Modifier.testTag("models.web_host.disconnect"),
        )
    }
}

@Composable
private fun HostStatusLine(online: Boolean, text: String) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(7.dp).background(if (online) NolaColors.success else MaterialTheme.colorScheme.outline, CircleShape))
        Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
internal fun SavedWebHostsCard(
    hosts: List<SavedWebHostProfile>, reachability: Map<String, HostProbeStatus>, switchingHostId: String?,
    onSwitch: (String) -> Unit, onPairAgain: (SavedWebHostProfile) -> Unit,
    onRename: (SavedWebHostProfile) -> Unit, onRemove: (String) -> Unit,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
        Text(stringResource(R.string.host_section_connected_history), style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        ConnectionGroup(Modifier.testTag("models.host.roster")) {
            hosts.forEachIndexed { index, host ->
                key(host.id, host.identity) {
                    if (index > 0) RowDivider()
                    val probe = reachability[host.id]
                    val online = probe?.online == true
                    val whenSeen = if (host.lastConnectedAtMs > 0) nolaRelativeTime(host.lastConnectedAtMs) else ""
                    val subtitle = if (online) listOfNotNull(
                        stringResource(R.string.host_status_online),
                        hostTransportTitle(probe?.transportTag ?: host.lastTransportTag),
                        probe?.latencyMs?.let { stringResource(R.string.host_latency_ms_format, it) },
                    ) else when {
                        probe == null -> listOf(stringResource(R.string.models_web_host_checking))
                        probe.needsPairing -> listOf(stringResource(R.string.host_status_pair_again))
                        else -> listOfNotNull(stringResource(R.string.host_status_offline), whenSeen.takeIf { it.isNotBlank() })
                    }
                    val enabled = switchingHostId == null
                    var expanded by remember { mutableStateOf(false) }
                    var confirming by remember(host.address, host.pin) { mutableStateOf(false) }
                    Row(
                        Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.sm,
                            top = NolaSpacing.md, bottom = NolaSpacing.md).testTag("models.host.roster.item." + host.id),
                        horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm), verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(painterResource(R.drawable.nola_host), null, Modifier.size(NolaSpacing.xl))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
                            Text(host.displayName, style = MaterialTheme.typography.titleSmall,
                                maxLines = 2, overflow = TextOverflow.Ellipsis)
                            HostStatusLine(online, subtitle.joinToString(" · "))
                            Text(hostWorkspaceCompactPath(host.lastWorkspaceRoot, host.address),
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        TextButton(
                            onClick = { if (probe?.needsPairing == true) onPairAgain(host) else onSwitch(host.id) },
                            enabled = enabled,
                        ) {
                            if (host.id == switchingHostId) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            else Text(stringResource(if (probe?.online != false) R.string.host_roster_switch else R.string.host_roster_reconnect))
                        }
                        Box {
                            IconButton({ expanded = true }, enabled = enabled, colors = IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)) {
                                Icon(NolaIcons.More, stringResource(R.string.common_more))
                            }
                            NolaMenu(expanded = expanded && enabled, onDismissRequest = { expanded = false }) {
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.host_roster_rename_title)) },
                                    onClick = { expanded = false; onRename(host) },
                                )
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.host_roster_remove), color = MaterialTheme.colorScheme.error) },
                                    onClick = { expanded = false; confirming = true },
                                )
                            }
                        }
                    }
                    if (confirming && enabled) ForgetHostPairingDialog(
                        onConfirm = { confirming = false; onRemove(host.id) }, onDismiss = { confirming = false },
                    )
                }
            }
        }
    }
}
