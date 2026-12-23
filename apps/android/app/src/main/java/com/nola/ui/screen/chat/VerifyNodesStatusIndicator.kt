package com.nola.ui.screen.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import java.net.HttpURLConnection
import java.net.URL

data class VerifyNodeUi(
    val nodeId: String,
    val os: String,
    val capabilities: List<String>,
    val maxSlots: Int,
    val busySlots: Int,
    val online: Boolean,
    val invoked: Boolean,
    val activeCommand: String?,
)

data class VerifyHostUi(
    val os: String,
    val invoked: Boolean,
    val activeRuns: Int,
    val onlineNodes: Int,
    val totalNodes: Int,
)

data class VerifyRunUi(
    val runId: String,
    val epoch: Int,
    val snapshotOid: String,
    val phase: String,
    val verifiedRef: String?,
)

private val verifyJson = Json { ignoreUnknownKeys = true }

private suspend fun fetchVerifyNodesHttp(baseUrl: String, token: String): Pair<VerifyHostUi?, List<VerifyNodeUi>> =
    withContext(Dispatchers.IO) {
        val cleanBase = baseUrl.trimEnd('/')
        val conn = (URL("$cleanBase/api/verify/nodes").openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 8_000
            readTimeout = 8_000
            if (token.isNotBlank()) setRequestProperty("Authorization", "Bearer $token")
        }
        try {
            if (conn.responseCode !in 200..299) return@withContext null to emptyList()
            val root = verifyJson.parseToJsonElement(conn.inputStream.bufferedReader().readText()).jsonObject
            val hostObj = root["host"]?.jsonObject
            val host = hostObj?.let {
                VerifyHostUi(
                    os = it["os"]?.jsonPrimitive?.contentOrNull ?: "macos",
                    invoked = it["invoked"]?.jsonPrimitive?.booleanOrNull ?: false,
                    activeRuns = it["active_runs"]?.jsonPrimitive?.intOrNull ?: 0,
                    onlineNodes = it["online_nodes"]?.jsonPrimitive?.intOrNull ?: 0,
                    totalNodes = it["total_nodes"]?.jsonPrimitive?.intOrNull ?: 0,
                )
            }
            val nodes = root["nodes"]?.jsonArray?.mapNotNull { el ->
                val obj = el.jsonObject
                val id = obj["node_id"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null
                val caps = obj["capabilities"]?.jsonArray?.mapNotNull { it.jsonPrimitive.contentOrNull } ?: emptyList()
                val activeCmd = obj["active_jobs"]?.jsonArray?.firstOrNull()?.jsonObject?.get("command")?.jsonPrimitive?.contentOrNull
                VerifyNodeUi(
                    nodeId = id,
                    os = obj["os"]?.jsonPrimitive?.contentOrNull ?: "linux",
                    capabilities = caps,
                    maxSlots = obj["max_slots"]?.jsonPrimitive?.intOrNull ?: 1,
                    busySlots = obj["busy_slots"]?.jsonPrimitive?.intOrNull ?: 0,
                    online = obj["online"]?.jsonPrimitive?.booleanOrNull ?: false,
                    invoked = obj["invoked"]?.jsonPrimitive?.booleanOrNull ?: false,
                    activeCommand = activeCmd,
                )
            } ?: emptyList()
            host to nodes
        } finally {
            conn.disconnect()
        }
    }

private suspend fun fetchVerifyRunsHttp(baseUrl: String, token: String): List<VerifyRunUi> =
    withContext(Dispatchers.IO) {
        val cleanBase = baseUrl.trimEnd('/')
        val conn = (URL("$cleanBase/api/verify/runs").openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 8_000
            readTimeout = 8_000
            if (token.isNotBlank()) setRequestProperty("Authorization", "Bearer $token")
        }
        try {
            if (conn.responseCode !in 200..299) return@withContext emptyList()
            val root = verifyJson.parseToJsonElement(conn.inputStream.bufferedReader().readText()).jsonObject
            root["runs"]?.jsonArray?.mapNotNull { el ->
                val obj = el.jsonObject
                val runObj = obj["run"]?.jsonObject ?: return@mapNotNull null
                val verifiedRef = obj["approvals"]?.jsonArray?.firstOrNull { a ->
                    a.jsonObject["action"]?.jsonPrimitive?.contentOrNull == "APPROVE" &&
                        !a.jsonObject["verified_ref"]?.jsonPrimitive?.contentOrNull.isNullOrBlank()
                }?.jsonObject?.get("verified_ref")?.jsonPrimitive?.contentOrNull
                VerifyRunUi(
                    runId = runObj["run_id"]?.jsonPrimitive?.contentOrNull ?: return@mapNotNull null,
                    epoch = runObj["epoch"]?.jsonPrimitive?.intOrNull ?: 1,
                    snapshotOid = runObj["snapshot_oid"]?.jsonPrimitive?.contentOrNull ?: "",
                    phase = runObj["phase"]?.jsonPrimitive?.contentOrNull ?: "CODING",
                    verifiedRef = verifiedRef,
                )
            } ?: emptyList()
        } finally {
            conn.disconnect()
        }
    }

private suspend fun postVerifyApprovalHttp(
    baseUrl: String,
    token: String,
    runId: String,
    epoch: Int,
    oid: String,
    action: String,
): Boolean = withContext(Dispatchers.IO) {
    val cleanBase = baseUrl.trimEnd('/')
    val conn = (URL("$cleanBase/api/verify/runs/$runId/approve").openConnection() as HttpURLConnection).apply {
        requestMethod = "POST"
        doOutput = true
        connectTimeout = 10_000
        readTimeout = 10_000
        setRequestProperty("Content-Type", "application/json")
        setRequestProperty("Origin", cleanBase)
        if (token.isNotBlank()) setRequestProperty("Authorization", "Bearer $token")
    }
    try {
        val payload = buildJsonObject {
            put("epoch", epoch)
            put("oid", oid)
            put("action", action)
            put("actor", "android-client")
        }.toString()
        conn.outputStream.use { it.write(payload.toByteArray()) }
        conn.responseCode in 200..299
    } finally {
        conn.disconnect()
    }
}

private fun verifyOsIcon(os: String): ImageVector = when (os.lowercase()) {
    "windows" -> Icons.Filled.GridView
    "linux" -> Icons.Filled.Terminal
    else -> Icons.Filled.Computer
}

private fun verifyOsAccent(os: String, dark: Boolean): Color = when (os.lowercase()) {
    "windows" -> if (dark) Color(0xFF38BDF8) else Color(0xFF0284C7)
    "linux" -> if (dark) Color(0xFF34D399) else Color(0xFF059669)
    else -> if (dark) Color(0xFFA5B4FC) else Color(0xFF4F46E5)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VerifyNodesStatusIndicator(
    hostBaseUrl: String,
    hostToken: String,
) {
    val dark = isSystemInDarkTheme()
    val scope = rememberCoroutineScope()
    var host by remember { mutableStateOf<VerifyHostUi?>(null) }
    var nodes by remember { mutableStateOf<List<VerifyNodeUi>>(emptyList()) }
    var runs by remember { mutableStateOf<List<VerifyRunUi>>(emptyList()) }
    var showSheet by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }

    suspend fun refresh(includeRuns: Boolean) {
        runCatching { fetchVerifyNodesHttp(hostBaseUrl, hostToken) }.onSuccess { (h, n) ->
            host = h
            nodes = n
        }
        if (includeRuns) {
            runCatching { fetchVerifyRunsHttp(hostBaseUrl, hostToken) }.onSuccess { runs = it }
        }
    }

    LaunchedEffect(hostBaseUrl, hostToken) {
        while (true) {
            refresh(includeRuns = showSheet)
            delay(5_000)
        }
    }

    val hostInvoked = host?.invoked == true
    val amber = Color(0xFFF59E0B)
    val emerald = Color(0xFF10B981)
    val pillBg = when {
        hostInvoked && dark -> Color(0xFF2B2112).copy(alpha = 0.88f)
        hostInvoked -> Color(0xFFFFFBEB).copy(alpha = 0.92f)
        dark -> Color(0xFF121724).copy(alpha = 0.84f)
        else -> Color.White.copy(alpha = 0.86f)
    }
    val pillBorder = when {
        hostInvoked -> amber.copy(alpha = 0.55f)
        dark -> Color(0xFF94B3FF).copy(alpha = 0.24f)
        else -> Color.Black.copy(alpha = 0.09f)
    }

    Surface(
        onClick = {
            showSheet = true
            scope.launch { refresh(includeRuns = true) }
        },
        shape = CircleShape,
        color = pillBg,
        border = BorderStroke(1.dp, pillBorder),
        modifier = Modifier.height(34.dp),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = verifyOsIcon(host?.os ?: "macos"),
                    contentDescription = null,
                    modifier = Modifier.size(15.dp),
                    tint = if (hostInvoked) amber else verifyOsAccent(host?.os ?: "macos", dark),
                )
                if (hostInvoked) {
                    Icon(
                        imageVector = Icons.Filled.Bolt,
                        contentDescription = null,
                        modifier = Modifier
                            .size(10.dp)
                            .align(Alignment.TopEnd)
                            .offset(x = 3.dp, y = (-3).dp),
                        tint = amber,
                    )
                } else {
                    Box(
                        modifier = Modifier
                            .size(6.dp)
                            .align(Alignment.BottomEnd)
                            .offset(x = 2.dp, y = 2.dp)
                            .clip(CircleShape)
                            .background(emerald),
                    )
                }
            }

            if (nodes.isNotEmpty()) {
                Box(
                    modifier = Modifier
                        .width(1.dp)
                        .height(12.dp)
                        .background(if (dark) Color.White.copy(alpha = 0.16f) else Color.Black.copy(alpha = 0.12f)),
                )
                nodes.take(3).forEach { node ->
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = verifyOsIcon(node.os),
                            contentDescription = null,
                            modifier = Modifier.size(14.dp),
                            tint = if (node.online) verifyOsAccent(node.os, dark) else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.4f),
                        )
                        Box(
                            modifier = Modifier
                                .size(5.5.dp)
                                .align(Alignment.BottomEnd)
                                .offset(x = 2.dp, y = 2.dp)
                                .clip(CircleShape)
                                .background(
                                    when {
                                        node.invoked -> amber
                                        node.online -> emerald
                                        else -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.4f)
                                    },
                                ),
                        )
                    }
                }
            }
        }
    }

    if (showSheet) {
        val sheetBg = if (dark) Color(0xFF0F131E).copy(alpha = 0.96f) else Color(0xFFF8FAFC)
        val cardBg = if (dark) Color(0xFF182238).copy(alpha = 0.78f) else Color.White.copy(alpha = 0.92f)
        val cardRim = if (dark) Color(0xFF94B3FF).copy(alpha = 0.22f) else Color.Black.copy(alpha = 0.08f)

        ModalBottomSheet(
            onDismissRequest = { showSheet = false },
            containerColor = sheetBg,
            shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 18.dp, vertical = 6.dp)
                    .padding(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Host & Worker Nodes", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                    IconButton(onClick = { scope.launch { refresh(includeRuns = true) } }) {
                        Icon(Icons.Filled.Refresh, contentDescription = "Refresh", tint = Color(0xFF60A5FA))
                    }
                }

                // Current Host Card
                Surface(
                    shape = RoundedCornerShape(16.dp),
                    color = if (hostInvoked) amber.copy(alpha = if (dark) 0.14f else 0.10f) else cardBg,
                    border = BorderStroke(1.dp, if (hostInvoked) amber.copy(alpha = 0.45f) else cardRim),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.padding(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(36.dp)
                                .clip(RoundedCornerShape(10.dp))
                                .background((if (hostInvoked) amber else verifyOsAccent(host?.os ?: "macos", dark)).copy(alpha = 0.16f)),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                verifyOsIcon(host?.os ?: "macos"),
                                contentDescription = null,
                                tint = if (hostInvoked) amber else verifyOsAccent(host?.os ?: "macos", dark),
                                modifier = Modifier.size(18.dp),
                            )
                        }
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Host (${(host?.os ?: "macos").uppercase()})", fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                            Text(
                                if (hostInvoked) "Active runs: ${maxOf(host?.activeRuns ?: 1, 1)}" else "Idle",
                                fontSize = 12.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Surface(
                            shape = CircleShape,
                            color = (if (hostInvoked) amber else emerald).copy(alpha = 0.16f),
                        ) {
                            Text(
                                if (hostInvoked) "Invoked" else "Idle",
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                                fontSize = 11.5.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = if (hostInvoked) amber else emerald,
                            )
                        }
                    }
                }

                // Online Nodes
                Text(
                    "Online Workers (${host?.onlineNodes ?: 0}/${host?.totalNodes ?: nodes.size})",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (nodes.isEmpty()) {
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = cardBg,
                        border = BorderStroke(1.dp, cardRim),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            "No worker nodes connected yet.",
                            modifier = Modifier.padding(14.dp),
                            fontSize = 13.sp,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                } else {
                    nodes.forEach { node ->
                        val accent = if (node.invoked) amber else verifyOsAccent(node.os, dark)
                        Surface(
                            shape = RoundedCornerShape(15.dp),
                            color = if (node.invoked) amber.copy(alpha = if (dark) 0.12f else 0.08f) else cardBg,
                            border = BorderStroke(1.dp, if (node.invoked) amber.copy(alpha = 0.42f) else cardRim),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Row(
                                modifier = Modifier.padding(12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(36.dp)
                                        .clip(RoundedCornerShape(10.dp))
                                        .background(accent.copy(alpha = 0.16f)),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(verifyOsIcon(node.os), contentDescription = null, tint = accent, modifier = Modifier.size(18.dp))
                                }
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(node.nodeId, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Text(
                                        "${node.os.replaceFirstChar { it.uppercase() }} · ${node.capabilities.joinToString(", ")} · ${node.busySlots}/${node.maxSlots}",
                                        fontSize = 12.sp,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    if (!node.activeCommand.isNullOrBlank()) {
                                        Text(
                                            node.activeCommand,
                                            fontFamily = FontFamily.Monospace,
                                            fontSize = 11.sp,
                                            color = if (dark) Color(0xFFC7D2FE) else MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                                val badgeColor = when {
                                    node.invoked -> amber
                                    node.online -> emerald
                                    else -> MaterialTheme.colorScheme.onSurfaceVariant
                                }
                                Surface(shape = CircleShape, color = badgeColor.copy(alpha = 0.16f)) {
                                    Text(
                                        when {
                                            node.invoked -> "Invoked"
                                            node.online -> "Online"
                                            else -> "Offline"
                                        },
                                        modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                                        fontSize = 11.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = badgeColor,
                                    )
                                }
                            }
                        }
                    }
                }

                // Active Runs
                if (runs.isNotEmpty()) {
                    Text(
                        "Verification Runs",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    runs.take(5).forEach { run ->
                        Surface(
                            shape = RoundedCornerShape(15.dp),
                            color = cardBg,
                            border = BorderStroke(1.dp, cardRim),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(run.runId.take(12), fontFamily = FontFamily.Monospace, fontWeight = FontWeight.SemiBold, fontSize = 12.5.sp)
                                    Text("Epoch ${run.epoch} · ${run.phase}", fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = Color(0xFF60A5FA))
                                }
                                if (!run.verifiedRef.isNullOrBlank()) {
                                    Text("✓ ${run.verifiedRef}", fontFamily = FontFamily.Monospace, fontSize = 11.5.sp, color = emerald)
                                } else if (run.phase == "AWAITING_APPROVAL") {
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                                        OutlinedButton(
                                            onClick = {
                                                scope.launch {
                                                    busy = true
                                                    postVerifyApprovalHttp(hostBaseUrl, hostToken, run.runId, run.epoch, run.snapshotOid, "REQUEST_CHANGES")
                                                    refresh(includeRuns = true)
                                                    busy = false
                                                }
                                            },
                                            enabled = !busy,
                                            modifier = Modifier.weight(1f).height(42.dp),
                                        ) { Text("Request Changes", fontSize = 12.sp) }
                                        Button(
                                            onClick = {
                                                scope.launch {
                                                    busy = true
                                                    postVerifyApprovalHttp(hostBaseUrl, hostToken, run.runId, run.epoch, run.snapshotOid, "APPROVE")
                                                    refresh(includeRuns = true)
                                                    busy = false
                                                }
                                            },
                                            enabled = !busy,
                                            colors = ButtonDefaults.buttonColors(containerColor = emerald),
                                            modifier = Modifier.weight(1f).height(42.dp),
                                        ) { Text("Approve", fontSize = 12.5.sp, color = Color.White) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
