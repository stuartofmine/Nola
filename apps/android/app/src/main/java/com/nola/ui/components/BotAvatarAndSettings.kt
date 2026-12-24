// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.components

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddAPhoto
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.ui.screen.chat.HistoricalPartRuntimeEntryPoint
import dagger.hilt.android.EntryPointAccessors
import java.io.ByteArrayOutputStream
import java.util.Locale
import kotlin.math.max
import kotlin.math.min
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

@Composable
fun NolaBotAvatarBadge(
    name: String,
    avatarColor: String? = null,
    avatarImage: String? = null,
    size: Dp = 40.dp,
    modifier: Modifier = Modifier,
) {
    val bitmap = remember(avatarImage) {
        val raw = avatarImage?.trim().orEmpty()
        if (!raw.startsWith("data:image/")) return@remember null
        val comma = raw.indexOf(',')
        if (comma < 0) return@remember null
        runCatching {
            val bytes = Base64.decode(raw.substring(comma + 1), Base64.DEFAULT)
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
        }.getOrNull()
    }
    val accent = remember(avatarColor) {
        when (avatarColor?.lowercase()) {
            "blue" -> Color(0xFF2563EB)
            "purple", "indigo" -> Color(0xFF4F46E5)
            "green", "emerald" -> Color(0xFF059669)
            "orange", "amber" -> Color(0xFFD97706)
            "red", "pink", "rose" -> Color(0xFFE11D48)
            else -> Color(0xFF0D9488)
        }
    }
    val initial = remember(name) {
        name.trim().firstOrNull()?.uppercase() ?: "B"
    }
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(accent),
        contentAlignment = Alignment.Center,
    ) {
        if (bitmap != null) {
            Image(
                bitmap = bitmap,
                contentDescription = name,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
        } else {
            Text(
                text = initial,
                fontSize = (size.value * 0.44f).sp,
                fontWeight = FontWeight.Bold,
                color = Color.White,
                maxLines = 1,
            )
        }
    }
}

internal fun decodeNormalizedBitmapFromUri(context: Context, uri: Uri, maxDim: Int = 1440): Bitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    context.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sample = 1
    while (bounds.outWidth / sample > maxDim * 2 || bounds.outHeight / sample > maxDim * 2) {
        sample *= 2
    }
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    val raw = context.contentResolver.openInputStream(uri)?.use {
        BitmapFactory.decodeStream(it, null, opts)
    } ?: return null

    val orientation = runCatching {
        context.contentResolver.openInputStream(uri)?.use { stream ->
            ExifInterface(stream).getAttributeInt(
                ExifInterface.TAG_ORIENTATION,
                ExifInterface.ORIENTATION_NORMAL,
            )
        }
    }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)

    val matrix = Matrix()
    when (orientation) {
        ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90f)
        ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180f)
        ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270f)
        ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.postScale(-1f, 1f)
        ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postScale(1f, -1f)
        ExifInterface.ORIENTATION_TRANSPOSE -> {
            matrix.postRotate(90f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_TRANSVERSE -> {
            matrix.postRotate(270f)
            matrix.postScale(-1f, 1f)
        }
        else -> return raw
    }
    val rotated = Bitmap.createBitmap(raw, 0, 0, raw.width, raw.height, matrix, true)
    if (rotated !== raw) raw.recycle()
    return rotated
}

internal fun renderCroppedAvatarDataUrl(
    source: Bitmap,
    scale: Float,
    offsetX: Float,
    offsetY: Float,
    cropSidePx: Float,
    outputSize: Int = 200,
): String {
    val srcW = source.width.toFloat().coerceAtLeast(1f)
    val srcH = source.height.toFloat().coerceAtLeast(1f)
    val baseScale = max(cropSidePx / srcW, cropSidePx / srcH)
    val totalScale = baseScale * scale.coerceIn(1f, 4f)
    val dispW = srcW * totalScale
    val dispH = srcH * totalScale
    val maxOffX = max(0f, (dispW - cropSidePx) / 2f)
    val maxOffY = max(0f, (dispH - cropSidePx) / 2f)
    val clampedX = offsetX.coerceIn(-maxOffX, maxOffX)
    val clampedY = offsetY.coerceIn(-maxOffY, maxOffY)

    val leftInDisp = (dispW - cropSidePx) / 2f - clampedX
    val topInDisp = (dispH - cropSidePx) / 2f - clampedY
    val srcLeft = (leftInDisp / totalScale).toInt().coerceIn(0, source.width - 1)
    val srcTop = (topInDisp / totalScale).toInt().coerceIn(0, source.height - 1)
    val srcSpan = (cropSidePx / totalScale).toInt().coerceIn(1, min(source.width - srcLeft, source.height - srcTop))

    val cropped = Bitmap.createBitmap(source, srcLeft, srcTop, srcSpan, srcSpan)
    val scaled = Bitmap.createScaledBitmap(cropped, outputSize, outputSize, true)
    if (scaled !== cropped) cropped.recycle()

    val out = ByteArrayOutputStream()
    scaled.compress(Bitmap.CompressFormat.JPEG, 86, out)
    scaled.recycle()
    val b64 = Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP)
    return "data:image/jpeg;base64,$b64"
}

@Composable
fun AndroidAvatarCropperDialog(
    sourceBitmap: Bitmap,
    onConfirm: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val isZh = remember { Locale.getDefault().language.startsWith("zh") }
    val density = LocalDensity.current
    val cropSideDp = 260.dp
    val cropSidePx = with(density) { cropSideDp.toPx() }
    val previewSizeDp = 44.dp
    val previewSizePx = with(density) { previewSizeDp.toPx() }

    val imageBitmap = remember(sourceBitmap) { sourceBitmap.asImageBitmap() }
    val srcW = sourceBitmap.width.toFloat().coerceAtLeast(1f)
    val srcH = sourceBitmap.height.toFloat().coerceAtLeast(1f)
    val baseScale = max(cropSidePx / srcW, cropSidePx / srcH)

    var zoom by remember(sourceBitmap) { mutableFloatStateOf(1f) }
    var offsetX by remember(sourceBitmap) { mutableFloatStateOf(0f) }
    var offsetY by remember(sourceBitmap) { mutableFloatStateOf(0f) }

    fun clampOffsets(nextZoom: Float, x: Float, y: Float): Pair<Float, Float> {
        val dispW = srcW * baseScale * nextZoom
        val dispH = srcH * baseScale * nextZoom
        val maxX = max(0f, (dispW - cropSidePx) / 2f)
        val maxY = max(0f, (dispH - cropSidePx) / 2f)
        return x.coerceIn(-maxX, maxX) to y.coerceIn(-maxY, maxY)
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp)
                .clip(RoundedCornerShape(22.dp))
                .background(MaterialTheme.colorScheme.surface)
                .padding(18.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = if (isZh) "裁剪头像" else "Crop Avatar",
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                )
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Filled.Close, contentDescription = null)
                }
            }

            // Interactive crop stage with circular cutout mask
            Box(
                modifier = Modifier
                    .size(cropSideDp)
                    .clip(RoundedCornerShape(16.dp))
                    .background(Color.Black)
                    .pointerInput(sourceBitmap) {
                        detectTransformGestures { _, pan, gestureZoom, _ ->
                            val nextZoom = (zoom * gestureZoom).coerceIn(1f, 4f)
                            val (cx, cy) = clampOffsets(nextZoom, offsetX + pan.x, offsetY + pan.y)
                            zoom = nextZoom
                            offsetX = cx
                            offsetY = cy
                        }
                    },
                contentAlignment = Alignment.Center,
            ) {
                Image(
                    bitmap = imageBitmap,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer {
                            scaleX = zoom
                            scaleY = zoom
                            translationX = offsetX
                            translationY = offsetY
                        },
                )
                Canvas(
                    modifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen),
                ) {
                    val path = Path().apply {
                        fillType = PathFillType.EvenOdd
                        addRect(Rect(0f, 0f, size.width, size.height))
                        addOval(Rect(0f, 0f, size.width, size.height))
                    }
                    drawPath(path, color = Color.Black.copy(alpha = 0.56f))
                    drawCircle(
                        color = Color.White.copy(alpha = 0.85f),
                        radius = size.minDimension / 2f - 1.dp.toPx(),
                        style = Stroke(width = 1.5.dp.toPx()),
                    )
                }
            }

            // Zoom slider + live circular preview
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                // Live circular thumbnail preview reflecting exact pan/zoom
                Box(
                    modifier = Modifier
                        .size(previewSizeDp)
                        .clip(CircleShape)
                        .background(Color.Black)
                        .border(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.35f), CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    val ratio = previewSizePx / cropSidePx
                    Image(
                        bitmap = imageBitmap,
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .fillMaxSize()
                            .graphicsLayer {
                                scaleX = zoom
                                scaleY = zoom
                                translationX = offsetX * ratio
                                translationY = offsetY * ratio
                            },
                    )
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = if (isZh) "双指缩放或拖动调整位置" else "Pinch to zoom or drag to adjust",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Slider(
                        value = zoom,
                        onValueChange = { next ->
                            val clampedZoom = next.coerceIn(1f, 4f)
                            val (cx, cy) = clampOffsets(clampedZoom, offsetX, offsetY)
                            zoom = clampedZoom
                            offsetX = cx
                            offsetY = cy
                        },
                        valueRange = 1f..4f,
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(
                    onClick = {
                        zoom = 1f
                        offsetX = 0f
                        offsetY = 0f
                    },
                    modifier = Modifier.weight(1f),
                ) {
                    Text(if (isZh) "重置" else "Reset")
                }
                NolaActionButton(
                    onClick = {
                        val dataUrl = renderCroppedAvatarDataUrl(
                            source = sourceBitmap,
                            scale = zoom,
                            offsetX = offsetX,
                            offsetY = offsetY,
                            cropSidePx = cropSidePx,
                        )
                        onConfirm(dataUrl)
                    },
                    modifier = Modifier.weight(1.4f),
                ) {
                    Text(if (isZh) "使用头像" else "Use Avatar")
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun AndroidBotSettingsSheet(
    botId: String?,
    availableModelChoices: List<Pair<String, String>>,
    onSaved: () -> Unit,
    onDeleted: () -> Unit = {},
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val isZh = remember { Locale.getDefault().language.startsWith("zh") }
    val scope = rememberCoroutineScope()
    val runtime: AndroidApplicationRuntime? = remember(context) {
        runCatching {
            EntryPointAccessors.fromApplication(
                context.applicationContext,
                HistoricalPartRuntimeEntryPoint::class.java,
            ).applicationRuntime()
        }.getOrNull()
    }

    var loading by remember(botId) { mutableStateOf(botId != null) }
    var saving by remember { mutableStateOf(false) }
    var errorText by remember { mutableStateOf<String?>(null) }

    var name by remember(botId) { mutableStateOf("") }
    var description by remember(botId) { mutableStateOf("") }
    var avatarColor by remember(botId) { mutableStateOf("teal") }
    var avatarImage by remember(botId) { mutableStateOf<String?>(null) }
    var capabilities by remember(botId) { mutableStateOf(JsonObject(emptyMap())) }
    var tagsText by remember(botId) { mutableStateOf("") }
    var modelOverride by remember(botId) { mutableStateOf("") }
    var reasoningEffort by remember(botId) { mutableStateOf("auto") }
    var permissionProfile by remember(botId) { mutableStateOf("workspace_auto") }
    var soulDoc by remember(botId) { mutableStateOf("") }
    var agentsDoc by remember(botId) { mutableStateOf("") }
    var memoryDoc by remember(botId) { mutableStateOf("") }
    var soulLoaded by remember(botId) { mutableStateOf(botId == null) }
    var agentsLoaded by remember(botId) { mutableStateOf(botId == null) }
    var memoryLoaded by remember(botId) { mutableStateOf(botId == null) }
    var soulDirty by remember(botId) { mutableStateOf(false) }
    var agentsDirty by remember(botId) { mutableStateOf(false) }
    var memoryDirty by remember(botId) { mutableStateOf(false) }
    var activeDocTab by remember { mutableStateOf("soul.md") }
    var showModelMenu by remember { mutableStateOf(false) }
    var showDeleteConfirm by remember { mutableStateOf(false) }
    var cropBitmap by remember { mutableStateOf<Bitmap?>(null) }

    DisposableEffect(Unit) {
        onDispose {
            cropBitmap?.let { if (!it.isRecycled) it.recycle() }
            cropBitmap = null
        }
    }

    val imagePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.GetContent(),
    ) { uri: Uri? ->
        if (uri != null) {
            scope.launch {
                val bmp = withContext(Dispatchers.IO) { decodeNormalizedBitmapFromUri(context, uri) }
                if (bmp != null) {
                    cropBitmap = bmp
                } else {
                    errorText = if (isZh) "无法读取该图片" else "Failed to load selected image"
                }
            }
        }
    }

    LaunchedEffect(botId, runtime) {
        if (botId == null || runtime == null) {
            loading = false
            return@LaunchedEffect
        }
        loading = true
        errorText = null
        val loaded = withContext(Dispatchers.IO) {
            runCatching {
                val res = runtime.execute(buildJsonObject {
                    put("type", "bot_get")
                    put("id", botId)
                }) as? JsonObject ?: buildJsonObject {}
                val botObj = (res["bot"] as? JsonObject) ?: res
                val soulRes = runCatching {
                    val d = runtime.execute(buildJsonObject {
                        put("type", "bot_doc_read")
                        put("bot_id", botId)
                        put("doc", "soul.md")
                    }) as? JsonObject
                    d?.str("content").orEmpty()
                }
                val agentsRes = runCatching {
                    val d = runtime.execute(buildJsonObject {
                        put("type", "bot_doc_read")
                        put("bot_id", botId)
                        put("doc", "agents.md")
                    }) as? JsonObject
                    d?.str("content").orEmpty()
                }
                val memoryRes = runCatching {
                    val d = runtime.execute(buildJsonObject {
                        put("type", "bot_doc_read")
                        put("bot_id", botId)
                        put("doc", "memory.md")
                    }) as? JsonObject
                    d?.str("content").orEmpty()
                }
                Triple(botObj, Triple(soulRes, agentsRes, memoryRes), null as String?)
            }.getOrElse { err ->
                Triple(
                    null,
                    Triple(Result.failure<String>(err), Result.failure<String>(err), Result.failure<String>(err)),
                    err.localizedMessage ?: err::class.java.simpleName,
                )
            }
        }
        val (botObj, docs, err) = loaded
        if (botObj != null) {
            name = botObj.str("name").orEmpty()
            description = botObj.str("description").orEmpty()
            avatarColor = botObj.str("avatar_color")?.takeIf { it.isNotBlank() } ?: "teal"
            avatarImage = botObj.str("avatar_image")?.takeIf { it.isNotBlank() }
            capabilities = botObj["capabilities"] as? JsonObject ?: JsonObject(emptyMap())
            val tagsArr = botObj["tags"] as? JsonArray
            tagsText = tagsArr?.mapNotNull { (it as? JsonPrimitive)?.content?.trim()?.takeIf { t -> t.isNotEmpty() } }
                ?.joinToString(", ").orEmpty()
            modelOverride = botObj.str("model_override").orEmpty()
            reasoningEffort = botObj.str("reasoning_effort")?.takeIf { it.isNotBlank() } ?: "auto"
            permissionProfile = botObj.str("permission_profile")?.takeIf { it.isNotBlank() } ?: "workspace_auto"
            soulLoaded = docs.first.isSuccess
            agentsLoaded = docs.second.isSuccess
            memoryLoaded = docs.third.isSuccess
            soulDoc = docs.first.getOrDefault("")
            agentsDoc = docs.second.getOrDefault("")
            memoryDoc = docs.third.getOrDefault("")
            soulDirty = false
            agentsDirty = false
            memoryDirty = false
        }
        if (err != null) errorText = err
        loading = false
    }

    cropBitmap?.let { bmp ->
        AndroidAvatarCropperDialog(
            sourceBitmap = bmp,
            onConfirm = { dataUrl ->
                avatarImage = dataUrl
                if (!bmp.isRecycled) bmp.recycle()
                cropBitmap = null
            },
            onDismiss = {
                if (!bmp.isRecycled) bmp.recycle()
                cropBitmap = null
            },
        )
    }

    if (showDeleteConfirm && botId != null) {
        NolaAlertDialog(
            onDismissRequest = { showDeleteConfirm = false },
            title = { Text(if (isZh) "删除 Bot" else "Delete Bot") },
            text = { Text(if (isZh) "确定删除「$name」吗？该 Bot 的配置和工作区文档将被移除。" else "Delete \"$name\"? Its configuration and workspace docs will be removed.") },
            confirmButton = {
                NolaActionButton(
                    onClick = {
                        showDeleteConfirm = false
                        saving = true
                        scope.launch {
                            val res = withContext(Dispatchers.IO) {
                                runCatching {
                                    runtime?.execute(buildJsonObject {
                                        put("type", "bot_delete")
                                        put("id", botId)
                                    })
                                }
                            }
                            saving = false
                            res.onSuccess {
                                onDeleted()
                                onDismiss()
                            }.onFailure { errorText = it.localizedMessage }
                        }
                    },
                    destructive = true,
                ) { Text(if (isZh) "删除" else "Delete") }
            },
            dismissButton = {
                TextButton(onClick = { showDeleteConfirm = false }) {
                    Text(if (isZh) "取消" else "Cancel")
                }
            },
        )
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        // Keep the expanded anchor stable while the loading indicator becomes a long form.
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = if (botId == null) {
                        if (isZh) "新建长期 Bot" else "New Long-lived Bot"
                    } else {
                        if (isZh) "Bot 设置" else "Bot Settings"
                    },
                    style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold),
                )
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Filled.Close, contentDescription = null)
                }
            }

            if (errorText != null) {
                Text(errorText.orEmpty(), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            }

            if (loading) {
                Box(Modifier.fillMaxWidth().padding(vertical = 32.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.5.dp)
                }
            } else {
                // Avatar picker & preview
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    NolaBotAvatarBadge(
                        name = name.ifBlank { "B" },
                        avatarColor = avatarColor,
                        avatarImage = avatarImage,
                        size = 56.dp,
                    )
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            OutlinedButton(onClick = { imagePicker.launch("image/*") }) {
                                Icon(Icons.Filled.AddAPhoto, contentDescription = null, modifier = Modifier.size(16.dp))
                                Spacer(Modifier.width(6.dp))
                                Text(if (isZh) "选择并裁剪头像" else "Choose & Crop")
                            }
                            if (!avatarImage.isNullOrBlank()) {
                                TextButton(onClick = { avatarImage = null }) {
                                    Text(if (isZh) "移除" else "Remove")
                                }
                            }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            listOf(
                                "teal" to Color(0xFF0D9488),
                                "blue" to Color(0xFF2563EB),
                                "purple" to Color(0xFF4F46E5),
                                "green" to Color(0xFF059669),
                                "orange" to Color(0xFFD97706),
                                "red" to Color(0xFFE11D48),
                            ).forEach { (key, c) ->
                                Box(
                                    Modifier
                                        .size(24.dp)
                                        .clip(CircleShape)
                                        .background(c)
                                        .border(
                                            if (avatarColor == key) 2.5.dp else 0.dp,
                                            MaterialTheme.colorScheme.onSurface,
                                            CircleShape,
                                        )
                                        .clickable { avatarColor = key },
                                )
                            }
                        }
                    }
                }

                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    singleLine = true,
                    label = { Text(if (isZh) "Bot 名称" else "Bot Name") },
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = description,
                    onValueChange = { description = it },
                    minLines = 2,
                    maxLines = 4,
                    label = { Text(if (isZh) "职责与角色定位" else "Role & Responsibilities") },
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = tagsText,
                    onValueChange = { tagsText = it },
                    singleLine = true,
                    label = { Text(if (isZh) "标签（逗号分隔）" else "Tags (comma-separated)") },
                    modifier = Modifier.fillMaxWidth(),
                )

                HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.14f))

                androidx.compose.runtime.key(botId) {
                    BotCapabilitiesEditor(capabilities, { capabilities = it }) {
                        withContext(Dispatchers.IO) {
                            checkNotNull(runtime).execute(buildJsonObject {
                                put("type", "bot_capability_catalog")
                                if (botId != null) put("bot_id", botId)
                            }) as JsonObject
                        }
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.14f))

                // Dedicated Model Selection for this Bot
                Text(
                    text = if (isZh) "专属模型与推理" else "Model & Reasoning",
                    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                )
                Box(modifier = Modifier.fillMaxWidth()) {
                    val selectedLabel = availableModelChoices.firstOrNull { it.first == modelOverride }?.second
                        ?: modelOverride.takeIf { it.isNotBlank() }
                        ?: if (isZh) "跟随默认模型" else "Follow Default Model"
                    OutlinedButton(
                        onClick = { showModelMenu = true },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(selectedLabel, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Icon(Icons.Filled.ExpandMore, contentDescription = null)
                    }
                    DropdownMenu(
                        expanded = showModelMenu,
                        onDismissRequest = { showModelMenu = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text(if (isZh) "跟随默认模型" else "Follow Default Model") },
                            onClick = { modelOverride = ""; showModelMenu = false },
                        )
                        availableModelChoices.forEach { (id, label) ->
                            DropdownMenuItem(
                                text = { Text(label) },
                                onClick = { modelOverride = id; showModelMenu = false },
                            )
                        }
                    }
                }

                // Reasoning effort
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf(
                        "auto" to (if (isZh) "自动推理" else "Auto"),
                        "low" to (if (isZh) "低" else "Low"),
                        "medium" to (if (isZh) "中" else "Medium"),
                        "high" to (if (isZh) "高" else "High"),
                    ).forEach { (key, label) ->
                        FilterChip(
                            selected = reasoningEffort == key,
                            onClick = { reasoningEffort = key },
                            label = { Text(label) },
                            shape = CircleShape,
                            colors = nolaChoiceChipColors(),
                            border = nolaChoiceChipBorder(selected = reasoningEffort == key),
                        )
                    }
                }

                // Tool permission profile
                Text(
                    text = if (isZh) "工具权限策略" else "Tool Permission Profile",
                    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                )
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf(
                        "workspace_auto" to (if (isZh) "工作区自动" else "Workspace Auto"),
                        "cautious" to (if (isZh) "谨慎审批" else "Cautious"),
                        "allow_all" to (if (isZh) "全部允许" else "Allow All"),
                    ).forEach { (key, label) ->
                        FilterChip(
                            selected = permissionProfile == key,
                            onClick = { permissionProfile = key },
                            label = { Text(label) },
                            shape = CircleShape,
                            colors = nolaChoiceChipColors(),
                            border = nolaChoiceChipBorder(selected = permissionProfile == key),
                        )
                    }
                }

                // Workspace Docs (when editing existing Bot)
                if (botId != null) {
                    HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.14f))
                    Text(
                        text = if (isZh) "Bot 独立工作区文档" else "Bot Workspace Docs",
                        style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                    )
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf("soul.md", "agents.md", "memory.md").forEach { doc ->
                            FilterChip(
                                selected = activeDocTab == doc,
                                onClick = { activeDocTab = doc },
                                label = { Text(doc) },
                                shape = CircleShape,
                                colors = nolaChoiceChipColors(),
                                border = nolaChoiceChipBorder(selected = activeDocTab == doc),
                            )
                        }
                    }
                    OutlinedTextField(
                        value = when (activeDocTab) {
                            "agents.md" -> agentsDoc
                            "memory.md" -> memoryDoc
                            else -> soulDoc
                        },
                        onValueChange = { text ->
                            when (activeDocTab) {
                                "agents.md" -> { agentsDoc = text; agentsDirty = true }
                                "memory.md" -> { memoryDoc = text; memoryDirty = true }
                                else -> { soulDoc = text; soulDirty = true }
                            }
                        },
                        minLines = 4,
                        maxLines = 8,
                        label = { Text(activeDocTab) },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }

                Spacer(Modifier.height(4.dp))

                NolaActionButton(
                    onClick = {
                        if (runtime == null || name.trim().isEmpty()) return@NolaActionButton
                        saving = true
                        errorText = null
                        val tags = tagsText.split(',', '，').map { it.trim() }.filter { it.isNotEmpty() }
                        scope.launch {
                            val res = withContext(Dispatchers.IO) {
                                runCatching {
                                    val cmd = buildJsonObject {
                                        put("type", "bot_upsert")
                                        if (botId != null) put("id", botId)
                                        put("name", name.trim())
                                        put("description", description.trim())
                                        put("avatar_color", avatarColor)
                                        put("avatar_image", avatarImage.orEmpty())
                                        put("mobile_accessible", true)
                                        put("capabilities", capabilities)
                                        put("tags", JsonArray(tags.map(::JsonPrimitive)))
                                        put("model_override", modelOverride.trim())
                                        put("reasoning_effort", if (reasoningEffort == "auto") "" else reasoningEffort)
                                        put("permission_profile", permissionProfile)
                                    }
                                    val upsertRes = runtime.execute(cmd) as? JsonObject
                                    val savedBotId = botId ?: (upsertRes?.get("bot") as? JsonObject)
                                        ?.get("id")?.let { (it as? JsonPrimitive)?.content }
                                        ?.takeIf { it.isNotBlank() }
                                    if (savedBotId != null) {
                                        listOf(
                                            Triple("soul.md", soulDoc, soulLoaded && soulDirty),
                                            Triple("agents.md", agentsDoc, agentsLoaded && agentsDirty),
                                            Triple("memory.md", memoryDoc, memoryLoaded && memoryDirty),
                                        ).forEach { (doc, content, shouldWrite) ->
                                            if (shouldWrite || (botId == null && content.isNotBlank())) {
                                                runtime.execute(buildJsonObject {
                                                    put("type", "bot_doc_write")
                                                    put("bot_id", savedBotId)
                                                    put("doc", doc)
                                                    put("content", content)
                                                })
                                            }
                                        }
                                    }
                                }
                            }
                            saving = false
                            res.onSuccess {
                                onSaved()
                                onDismiss()
                            }.onFailure { err ->
                                errorText = err.localizedMessage ?: err::class.java.simpleName
                            }
                        }
                    },
                    enabled = name.trim().isNotEmpty() && !saving,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                ) {
                    if (saving) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                    } else {
                        Text(if (botId == null) (if (isZh) "创建 Bot" else "Create Bot") else (if (isZh) "保存 Bot 设置" else "Save Bot Settings"))
                    }
                }

                if (botId != null) {
                    TextButton(
                        onClick = { showDeleteConfirm = true },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Filled.Delete, contentDescription = null, tint = NolaColors.danger, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(if (isZh) "删除此 Bot" else "Delete Bot", color = NolaColors.danger)
                    }
                }

                Spacer(Modifier.height(16.dp))
            }
        }
    }
}
