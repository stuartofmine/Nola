package com.nola.ui.generative

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.layout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import com.nola.data.local.UiNodeSnapshot
import com.nola.ui.components.*
import com.nola.ui.theme.NolaIcons
import com.nola.ui.screen.chat.NolaFullscreenImageLightbox
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.floatOrNull
import kotlin.math.roundToInt

/** A picture of an interface. Its room is there before it has arrived, so nothing moves. */
@Composable
internal fun GenerativeUiImage(node: UiNodeSnapshot, presentationOnly: Boolean) {
    val number = { name: String -> (node.props[name] as? JsonPrimitive)?.floatOrNull?.takeIf { it.isFinite() && it > 0f } }
    val src = node.layoutText("src", "")
    val caption = node.layoutText("caption", "")
    val alt = node.layoutText("alt", "").ifBlank { caption }
    val ratio = number("ratio") ?: 1.5f
    val width = number("width")
    val shape = RoundedCornerShape(NolaRadius.control)
    Column(if (width == null) Modifier.fillMaxWidth() else Modifier.width(width.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        val frame = Modifier.layout { measurable, constraints ->
            val across = if (constraints.hasBoundedWidth) constraints.maxWidth else constraints.minWidth
            val height = minOf((across / ratio).roundToInt(), 420.dp.roundToPx())
            val placeable = measurable.measure(Constraints.fixed(across, height))
            // The frame decides, also when a row asks for the height beforehand. The picture itself may be taller.
            layout(across, height) { placeable.place(0, 0) }
        }.clip(shape).background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .border(0.75.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.2f), shape)
        if (src.isEmpty()) MissingPicture(alt, width == null, frame)
        else {
            val picture = rememberReplyPicture(src)
            val bitmap = picture.bitmap
            var open by remember(src) { mutableStateOf(false) }
            if (open && bitmap != null) NolaFullscreenImageLightbox(bitmap = bitmap, title = alt) { open = false }
            if (bitmap == null && !picture.loading) MissingPicture(alt, width == null, frame.clickable(role = Role.Button, onClick = picture.retry))
            else Box(frame.then(if (bitmap == null || presentationOnly) Modifier else Modifier.clickable(role = Role.Button) { open = true })) {
                val shown by animateFloatAsState(if (bitmap != null) 1f else 0f, tween(260), label = "picture")
                if (bitmap != null) Image(
                    bitmap.asImageBitmap(), alt.ifBlank { null }, Modifier.fillMaxSize().alpha(shown),
                    contentScale = if (node.layoutText("fit", "cover") == "contain") ContentScale.Fit else ContentScale.Crop,
                )
            }
        }
        if (caption.isNotBlank()) Text(caption, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun MissingPicture(alt: String, named: Boolean, modifier: Modifier) {
    Column(modifier.padding(10.dp).semantics { contentDescription = alt }, Arrangement.spacedBy(6.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
        Icon(NolaIcons.Image, null, Modifier.size(20.dp), MaterialTheme.colorScheme.onSurfaceVariant)
        if (named && alt.isNotBlank()) Text(alt, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}
