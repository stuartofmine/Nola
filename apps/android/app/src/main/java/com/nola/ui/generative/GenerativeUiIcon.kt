package com.nola.ui.generative

import androidx.compose.ui.res.stringResource
import com.nola.R

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.automirrored.filled.Help
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.automirrored.filled.StarHalf
import androidx.compose.material.icons.automirrored.filled.VolumeDown
import androidx.compose.material.icons.automirrored.filled.VolumeMute
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.nola.ui.theme.NolaIcons
import kotlinx.serialization.json.*

/** The pinned catalog names map to native vector artwork, never textual placeholders. */
internal fun catalogIcon(name: String): ImageVector? = when (name) {
    "accountCircle" -> Icons.Filled.AccountCircle
    "add" -> NolaIcons.Plus
    "arrowBack" -> NolaIcons.Back
    "arrowForward" -> Icons.AutoMirrored.Filled.ArrowForward
    "attachFile" -> Icons.Filled.AttachFile
    "calendarToday" -> NolaIcons.Calendar
    "call" -> Icons.Filled.Call
    "camera" -> Icons.Filled.Camera
    "check" -> NolaIcons.Check
    "close" -> NolaIcons.Close
    "delete" -> NolaIcons.Trash
    "download" -> Icons.Filled.FileDownload
    "edit" -> NolaIcons.Edit
    "event" -> NolaIcons.Calendar
    "error" -> NolaIcons.Error
    "fastForward" -> Icons.Filled.FastForward
    "favorite" -> Icons.Filled.Favorite
    "favoriteOff" -> Icons.Filled.FavoriteBorder
    "folder" -> NolaIcons.Folder
    "help" -> Icons.AutoMirrored.Filled.Help
    "home" -> Icons.Filled.Home
    "info" -> NolaIcons.Info
    "locationOn" -> Icons.Filled.LocationOn
    "lock" -> NolaIcons.Lock
    "lockOpen" -> Icons.Filled.LockOpen
    "mail" -> Icons.Filled.Mail
    "menu" -> Icons.Filled.Menu
    "moreVert" -> NolaIcons.More
    "moreHoriz" -> NolaIcons.More
    "notificationsOff" -> Icons.Filled.NotificationsOff
    "notifications" -> NolaIcons.Bell
    "pause" -> Icons.Filled.Pause
    "payment" -> Icons.Filled.Payment
    "person" -> NolaIcons.Person
    "phone" -> Icons.Filled.Phone
    "photo" -> Icons.Filled.Photo
    "play" -> NolaIcons.Play
    "print" -> Icons.Filled.Print
    "refresh" -> NolaIcons.Refresh
    "rewind" -> Icons.Filled.FastRewind
    "search" -> NolaIcons.Search
    "send" -> Icons.AutoMirrored.Filled.Send
    "settings" -> NolaIcons.Settings
    "share" -> NolaIcons.Share
    "shoppingCart" -> Icons.Filled.ShoppingCart
    "skipNext" -> Icons.Filled.SkipNext
    "skipPrevious" -> Icons.Filled.SkipPrevious
    "star" -> Icons.Filled.Star
    "starHalf" -> Icons.AutoMirrored.Filled.StarHalf
    "starOff" -> Icons.Filled.StarBorder
    "stop" -> NolaIcons.Stop
    "upload" -> Icons.Filled.FileUpload
    "visibility" -> NolaIcons.Eye
    "visibilityOff" -> NolaIcons.EyeOff
    "volumeDown" -> Icons.AutoMirrored.Filled.VolumeDown
    "volumeMute" -> Icons.AutoMirrored.Filled.VolumeMute
    "volumeOff" -> Icons.AutoMirrored.Filled.VolumeOff
    "volumeUp" -> Icons.AutoMirrored.Filled.VolumeUp
    "warning" -> NolaIcons.Warning
    else -> null
}

/** Rendering safety budget only; the shared Core remains the protocol validator. */
internal fun iconPath(data: String): Path? {
    if (data.isBlank() || data.toByteArray(Charsets.UTF_8).size > 65_536 ||
        data.count { it.isLetter() && it != 'e' && it != 'E' } > 4_096) return null
    return runCatching {
        PathParser().parsePathString(data).toPath().also {
            val bounds = it.getBounds()
            require(listOf(bounds.left, bounds.top, bounds.right, bounds.bottom).all { coordinate -> coordinate.isFinite() })
        }
    }.getOrNull()
}

@Composable
internal fun GenerativeUiIcon(name: JsonElement?, description: String) {
    val named = (name as? JsonPrimitive)?.contentOrNull
    val vector = named?.let(::catalogIcon)
    val svg = (name as? JsonObject)?.get("svgPath")?.jsonPrimitive?.contentOrNull
    val path = remember(svg) { svg?.let(::iconPath) }
    val accessibility = description.ifBlank { named ?: stringResource(R.string.ui_icon_label) }
    if (vector != null) Icon(vector, contentDescription = accessibility, modifier = Modifier.size(24.dp))
    else if (path != null) {
        val tint = MaterialTheme.colorScheme.onSurface
        Canvas(Modifier.size(24.dp).semantics { contentDescription = accessibility }) {
            scale(size.width / 24f, size.height / 24f, pivot = androidx.compose.ui.geometry.Offset.Zero) { drawPath(path, tint) }
        }
    } else Text(stringResource(R.string.ui_icon_unavailable), color = MaterialTheme.colorScheme.error)
}
