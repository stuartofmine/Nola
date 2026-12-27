// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Rect
import android.media.ExifInterface
import android.net.Uri
import android.util.Base64
import android.util.LruCache
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.nola.R
import java.io.ByteArrayOutputStream
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal val botAccentColors = linkedMapOf(
    "red" to Color(0xFFC63746), "orange" to Color(0xFFC05011), "yellow" to Color(0xFF997009),
    "green" to Color(0xFF178255), "teal" to Color(0xFF0F8080), "blue" to Color(0xFF2563EB),
    "purple" to Color(0xFF7144C6), "pink" to Color(0xFFBD357D),
)

private fun botAccentColor(key: String?): Color {
    val normalized = when (val value = key?.lowercase()) {
        "indigo" -> "purple"
        "emerald" -> "green"
        "amber" -> "orange"
        "rose" -> "pink"
        else -> value
    }
    return botAccentColors[normalized] ?: botAccentColors.getValue("teal")
}

private object BotAvatarCache : LruCache<String, Bitmap>(4 * 1024 * 1024) {
    override fun sizeOf(key: String, value: Bitmap) = key.length * 2 + value.allocationByteCount

    fun thumbnail(url: String): Bitmap? {
        get(url)?.let { return it }
        val comma = url.indexOf(',')
        if (comma < 0 || !url.startsWith("data:image/")) return null
        return try {
            val bytes = Base64.decode(url.substring(comma + 1), Base64.DEFAULT)
            val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
            if (opts.outWidth <= 0 || opts.outHeight <= 0) return null
            opts.inSampleSize = imageSample(max(opts.outWidth, opts.outHeight), 256)
            opts.inJustDecodeBounds = false
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)?.also { put(url, it) }
        } catch (_: IllegalArgumentException) {
            null
        }
    }
}

private fun imageSample(longestSide: Int, limit: Int): Int {
    var sample = 1
    while (longestSide / sample > limit) sample *= 2
    return sample
}

@Composable
fun NolaBotAvatarBadge(
    name: String,
    avatarColor: String? = null,
    avatarImage: String? = null,
    size: Dp = 40.dp,
    modifier: Modifier = Modifier,
) {
    val url = avatarImage?.takeIf { it.length in 1..512 * 1024 }
    var bitmap by remember(url) { mutableStateOf(url?.let { BotAvatarCache.get(it) }) }
    LaunchedEffect(url) {
        if (url != null && bitmap == null) {
            bitmap = withContext(Dispatchers.Default) { BotAvatarCache.thumbnail(url) }
        }
    }
    val initial = remember(name) {
        val trimmed = name.trim()
        if (trimmed.isEmpty()) "B" else trimmed.substring(0, trimmed.offsetByCodePoints(0, 1)).uppercase()
    }
    Box(
        modifier = modifier.size(size).clip(CircleShape).background(botAccentColor(avatarColor)),
        contentAlignment = Alignment.Center,
    ) {
        val badge = bitmap
        if (badge != null) {
            Image(
                bitmap = remember(badge) { badge.asImageBitmap() },
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
        } else {
            Text(initial, fontSize = (size.value * 0.44f).sp, fontWeight = FontWeight.Bold, color = Color.White, maxLines = 1)
        }
    }
}

internal fun decodeNormalizedBitmapFromUri(context: Context, uri: Uri, maxDim: Int = 1440): Bitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    context.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val sample = imageSample(max(bounds.outWidth, bounds.outHeight), maxDim)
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

/** Source-space crop shared by the gesture surface, live preview, and JPEG export. */
private data class AvatarCrop(val zoom: Float = 1f, val center: Offset = Offset(0.5f, 0.5f)) {
    fun move(bitmap: Bitmap, scale: Float, pan: Offset = Offset.Zero, focus: Offset = Offset.Zero): AvatarCrop {
        val newZoom = (zoom * scale).coerceIn(1f, 4f)
        val shortest = min(bitmap.width, bitmap.height).toFloat()
        val span = shortest / newZoom
        val next = center + focus * (shortest / zoom - span) - pan * span
        val half = span / 2f
        return AvatarCrop(
            newZoom,
            Offset(next.x.coerceIn(half, bitmap.width - half), next.y.coerceIn(half, bitmap.height - half)),
        )
    }

    fun source(bitmap: Bitmap): Rect {
        val side = (min(bitmap.width, bitmap.height) / zoom).roundToInt().coerceAtLeast(1)
        val x = (center.x - side / 2f).roundToInt().coerceIn(0, bitmap.width - side)
        val y = (center.y - side / 2f).roundToInt().coerceIn(0, bitmap.height - side)
        return Rect(x, y, x + side, y + side)
    }
}

private fun renderCroppedAvatarDataUrl(source: Bitmap, region: Rect): String {
    val target = Bitmap.createBitmap(200, 200, Bitmap.Config.ARGB_8888)
    try {
        val canvas = android.graphics.Canvas(target)
        canvas.drawColor(android.graphics.Color.WHITE)
        canvas.drawBitmap(source, region, Rect(0, 0, target.width, target.height), Paint(Paint.FILTER_BITMAP_FLAG))
        val bytes = ByteArrayOutputStream()
        check(target.compress(Bitmap.CompressFormat.JPEG, 86, bytes))
        return "data:image/jpeg;base64," + Base64.encodeToString(bytes.toByteArray(), Base64.NO_WRAP)
    } finally {
        target.recycle()
    }
}

@Composable
private fun AvatarPreview(bitmap: Bitmap, region: Rect, label: String, modifier: Modifier, mask: Boolean = false) {
    val paint = remember { Paint(Paint.FILTER_BITMAP_FLAG) }
    Canvas(modifier.background(Color.White).semantics { contentDescription = label }) {
        drawContext.canvas.nativeCanvas.drawBitmap(
            bitmap, region, Rect(0, 0, size.width.roundToInt(), size.height.roundToInt()), paint,
        )
        if (mask) {
            val path = Path().apply {
                fillType = PathFillType.EvenOdd
                val bounds = androidx.compose.ui.geometry.Rect(Offset.Zero, size)
                addRect(bounds)
                addOval(bounds)
            }
            drawPath(path, color = Color.Black.copy(alpha = 0.56f))
            drawCircle(Color.White, radius = size.minDimension / 2f - 1.dp.toPx(), style = Stroke(1.5.dp.toPx()))
        }
    }
}

@Composable
internal fun AndroidAvatarCropperDialog(sourceBitmap: Bitmap, onConfirm: (String) -> Unit, onDismiss: () -> Unit) {
    val botCopy = rememberBotEditorStrings()
    val scope = rememberCoroutineScope()
    val initial = remember(sourceBitmap) { AvatarCrop(center = Offset(sourceBitmap.width / 2f, sourceBitmap.height / 2f)) }
    var crop by remember(initial) { mutableStateOf(initial) }
    val region = crop.source(sourceBitmap)
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    Dialog(
        onDismissRequest = { if (!busy) onDismiss() },
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(20.dp).clip(RoundedCornerShape(22.dp))
                .background(MaterialTheme.colorScheme.surface).verticalScroll(rememberScrollState()).padding(18.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(botCopy("crop"), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                IconButton(enabled = !busy, onClick = onDismiss) {
                    Icon(Icons.Filled.Close, stringResource(R.string.common_close))
                }
            }
            AvatarPreview(
                sourceBitmap, region, botCopy("cropArea"),
                Modifier.sizeIn(maxWidth = 300.dp, maxHeight = 300.dp).aspectRatio(1f).clip(RoundedCornerShape(16.dp))
                    .pointerInput(sourceBitmap, busy) {
                        if (busy) return@pointerInput
                        detectTransformGestures { centroid, pan, zoom, _ ->
                            val side = min(size.width, size.height).toFloat().coerceAtLeast(1f)
                            crop = crop.move(sourceBitmap, zoom, pan / side, centroid / side - Offset(0.5f, 0.5f))
                        }
                    },
                mask = true,
            )
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                AvatarPreview(sourceBitmap, region, botCopy("preview"), Modifier.size(48.dp).clip(CircleShape))
                Column(Modifier.weight(1f)) {
                    Text(botCopy("cropHint"), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Slider(
                        value = crop.zoom,
                        onValueChange = { crop = crop.move(sourceBitmap, it / crop.zoom) },
                        modifier = Modifier.semantics { contentDescription = botCopy("zoom") },
                        enabled = !busy,
                        valueRange = 1f..4f,
                    )
                }
            }
            if (failed) Text(botCopy("photoFailed"), color = MaterialTheme.colorScheme.error)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton(onClick = { crop = initial }, enabled = !busy) { Text(botCopy("reset")) }
                NolaActionButton(
                    modifier = Modifier.weight(1f),
                    enabled = !busy,
                    onClick = {
                        if (busy) return@NolaActionButton
                        busy = true
                        scope.launch {
                            try {
                                onConfirm(withContext(Dispatchers.Default) { renderCroppedAvatarDataUrl(sourceBitmap, region) })
                            } catch (cancelled: CancellationException) {
                                throw cancelled
                            } catch (_: Exception) {
                                failed = true
                            } finally {
                                busy = false
                            }
                        }
                    },
                ) { Text(botCopy("useAvatar")) }
            }
        }
    }
}
