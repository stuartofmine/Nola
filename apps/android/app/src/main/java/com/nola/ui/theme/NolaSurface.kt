package com.nola.ui.theme

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CornerBasedShape
import androidx.compose.foundation.shape.CornerSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import com.nola.ui.components.NolaColors

/** Two tangent cubic segments per corner, with zero curvature at each straight
 * edge and matching curvature at their midpoint. No circular-arc/line kink. */
class NolaContinuousShape(
    topStart: CornerSize, topEnd: CornerSize, bottomEnd: CornerSize, bottomStart: CornerSize
) : CornerBasedShape(topStart, topEnd, bottomEnd, bottomStart) {
    constructor(radius: Dp) : this(CornerSize(radius), CornerSize(radius), CornerSize(radius), CornerSize(radius))

    override fun copy(topStart: CornerSize, topEnd: CornerSize, bottomEnd: CornerSize, bottomStart: CornerSize) =
        NolaContinuousShape(topStart, topEnd, bottomEnd, bottomStart)

    override fun createOutline(size: Size, topStart: Float, topEnd: Float, bottomEnd: Float,
                               bottomStart: Float, layoutDirection: LayoutDirection): Outline {
        val rtl = layoutDirection == LayoutDirection.Rtl
        val tl = if (rtl) topEnd else topStart
        val tr = if (rtl) topStart else topEnd
        val br = if (rtl) bottomStart else bottomEnd
        val bl = if (rtl) bottomEnd else bottomStart
        val w = size.width; val h = size.height
        return Outline.Generic(Path().apply {
            moveTo(tl, 0f); lineTo(w - tr, 0f)
            cubicTo(w - tr * .55f, 0f, w - tr * .2f, 0f, w - tr * .1f, tr * .1f)
            cubicTo(w, tr * .2f, w, tr * .55f, w, tr)
            lineTo(w, h - br)
            cubicTo(w, h - br * .55f, w, h - br * .2f, w - br * .1f, h - br * .1f)
            cubicTo(w - br * .2f, h, w - br * .55f, h, w - br, h)
            lineTo(bl, h)
            cubicTo(bl * .55f, h, bl * .2f, h, bl * .1f, h - bl * .1f)
            cubicTo(0f, h - bl * .2f, 0f, h - bl * .55f, 0f, h - bl)
            lineTo(0f, tl)
            cubicTo(0f, tl * .55f, 0f, tl * .2f, tl * .1f, tl * .1f)
            cubicTo(tl * .2f, 0f, tl * .55f, 0f, tl, 0f)
            close()
        })
    }
}

/** Flat content stays on the reading plane; only explicit floating surfaces lift. */
@Composable
fun Modifier.nolaSurface(radius: Dp = 20.dp, raised: Boolean = false,
                         fill: Color = MaterialTheme.colorScheme.surface,
                         border: Color = Color.Unspecified): Modifier {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val resolvedBorder = if (border != Color.Unspecified) border
        else if (raised) NolaColors.glassBorder else NolaColors.glassBorder
    val shape = remember(radius) { NolaContinuousShape(radius) }
    val elevation = when {
        raised -> shadow(if (isDark) 10.dp else 8.dp, shape, clip = false,
            ambientColor = Color.Black.copy(alpha = if (isDark) .45f else .08f),
            spotColor = Color.Black.copy(alpha = if (isDark) .45f else .08f))
        !isDark -> shadow(3.dp, shape, clip = false,
            ambientColor = Color.Black.copy(alpha = .045f),
            spotColor = Color.Black.copy(alpha = .045f))
        else -> this
    }
    return elevation.background(fill, shape).border(1.dp, resolvedBorder, shape).clip(shape)
}

/** Floating Liquid-Glass chrome surface with translucent fill, vertical sheen, specular rim, and soft elevation. */
@Composable
fun Modifier.nolaGlassSurface(
    radius: Dp = 26.dp,
    strong: Boolean = true,
    border: Color = Color.Unspecified,
): Modifier {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val fill = if (strong) NolaColors.glassStrongFill else NolaColors.glassFill
    val sheenBrush = remember(isDark) {
        androidx.compose.ui.graphics.Brush.verticalGradient(
            colors = if (isDark) {
                listOf(Color.Transparent, Color.Transparent)
            } else {
                listOf(Color.White.copy(alpha = 0.42f), Color.White.copy(alpha = 0.04f))
            },
        )
    }
    val rimBrush = remember(isDark) {
        androidx.compose.ui.graphics.Brush.verticalGradient(
            colors = if (isDark) {
                listOf(Color.White.copy(alpha = 0.11f), Color.White.copy(alpha = 0.11f))
            } else {
                listOf(Color.White.copy(alpha = 0.92f), Color.Black.copy(alpha = 0.08f))
            },
        )
    }
    val shape = remember(radius) {
        if (radius >= 999.dp) androidx.compose.foundation.shape.RoundedCornerShape(999.dp)
        else NolaContinuousShape(radius)
    }
    val base = this
        .shadow(
            elevation = if (isDark) 12.dp else 8.dp,
            shape = shape,
            clip = false,
            ambientColor = Color.Black.copy(alpha = if (isDark) 0.50f else 0.08f),
            spotColor = Color.Black.copy(alpha = if (isDark) 0.50f else 0.08f),
        )
        .background(fill, shape)
        .background(sheenBrush, shape)
        .border(1.dp, rimBrush, shape)
    return (if (border != Color.Unspecified) base.border(1.dp, border, shape) else base).clip(shape)
}
