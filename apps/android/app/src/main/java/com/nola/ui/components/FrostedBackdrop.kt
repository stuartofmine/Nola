package com.nola.ui.components

import android.os.Build
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlurEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TileMode
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.layer.GraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.unit.dp

/** One source and one floating control. Never capture the control in its own backdrop. */
internal class FrostedBackdrop(
    private val source: GraphicsLayer,
    private val sample: GraphicsLayer,
    private val canvas: Color,
) {
    private var sourceBounds: LayoutCoordinates? = null
    private var controlBounds: LayoutCoordinates? = null

    val content = Modifier.onPlaced { sourceBounds = it }.drawWithContent {
        source.record { this@drawWithContent.drawContent() }
        drawLayer(source)
    }

    // The caller clips to its shape and paints the foreground after the glass.
    val glass = Modifier.onPlaced { controlBounds = it }.drawWithContent {
        val from = sourceBounds
        val to = controlBounds
        if (from?.isAttached == true && to?.isAttached == true && !source.isReleased) {
            val offset = from.localPositionOf(to, androidx.compose.ui.geometry.Offset.Zero)
            val radius = 8.dp.toPx()
            if (sample.renderEffect == null) sample.renderEffect = BlurEffect(radius, radius, TileMode.Clamp)
            // Only the small control gets an offscreen blur pass.
            sample.record {
                // The source layer contains transparent gaps between glyphs.
                // Composite them against the canvas before blurring.
                drawRect(canvas)
                translate(-offset.x, -offset.y) { drawLayer(source) }
            }
            drawLayer(sample)
        }
        drawContent()
    }
}

@Composable
internal fun rememberFrostedBackdrop(visible: Boolean): FrostedBackdrop? {
    if (!visible || Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return null
    val source = rememberGraphicsLayer()
    val sample = rememberGraphicsLayer()
    val canvas = MaterialTheme.colorScheme.background
    return remember(source, sample, canvas) { FrostedBackdrop(source, sample, canvas) }
}
