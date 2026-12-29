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
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaRadius

/** The continuous corner that macOS and iOS draw for `RoundedCornerStyle.continuous`,
 * so the same radius token looks the same on every platform. The curve begins
 * 1.53 radii before the corner. A surface too small for that uses circular arcs. */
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
        if (maxOf(tl, tr, br, bl) * EXTENT * 2f > size.minDimension) {
            return Outline.Rounded(RoundRect(0f, 0f, w, h, CornerRadius(tl), CornerRadius(tr), CornerRadius(br), CornerRadius(bl)))
        }
        return Outline.Generic(Path().apply {
            // `along` runs with the edge toward the corner, `away` leaves it.
            fun corner(x: Float, y: Float, r: Float, ax: Float, ay: Float, bx: Float, by: Float) {
                fun px(along: Float, away: Float) = x - ax * along * r + bx * away * r
                fun py(along: Float, away: Float) = y - ay * along * r + by * away * r
                lineTo(px(EXTENT, 0f), py(EXTENT, 0f))
                cubicTo(px(1.08849f, 0f), py(1.08849f, 0f), px(.86841f, 0f), py(.86841f, 0f), px(.63149f, .07491f), py(.63149f, .07491f))
                cubicTo(px(.37282f, .16906f), py(.37282f, .16906f), px(.16906f, .37282f), py(.16906f, .37282f), px(.07491f, .63149f), py(.07491f, .63149f))
                cubicTo(px(0f, .86841f), py(0f, .86841f), px(0f, 1.08849f), py(0f, 1.08849f), px(0f, EXTENT), py(0f, EXTENT))
            }
            moveTo(tl * EXTENT, 0f)
            corner(w, 0f, tr, 1f, 0f, 0f, 1f)
            corner(w, h, br, 0f, 1f, -1f, 0f)
            corner(0f, h, bl, -1f, 0f, 0f, -1f)
            corner(0f, 0f, tl, 0f, -1f, 1f, 0f)
            close()
        })
    }

    private companion object { const val EXTENT = 1.52866f }
}

/** Flat content stays on the reading plane; only explicit floating surfaces lift. */
@Composable
fun Modifier.nolaSurface(radius: Dp = NolaRadius.card, raised: Boolean = false,
                         fill: Color = MaterialTheme.colorScheme.surface,
                         border: Color = Color.Unspecified): Modifier {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val resolvedBorder = if (border != Color.Unspecified) border
        else if (raised) NolaColors.glassBorder else NolaColors.hairlineBorder
    val shape = remember(radius) { NolaContinuousShape(radius) }
    val elevation = when {
        raised -> shadow(if (isDark) 10.dp else 8.dp, shape, clip = false,
            ambientColor = Color.Black.copy(alpha = if (isDark) .45f else .08f),
            spotColor = Color.Black.copy(alpha = if (isDark) .45f else .08f))
        else -> this
    }
    val surface = elevation.background(fill, shape)
    return if (resolvedBorder == Color.Transparent) surface.clip(shape)
        else surface.border(0.75.dp, resolvedBorder, shape).clip(shape)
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
        if (radius >= 999.dp) androidx.compose.foundation.shape.RoundedCornerShape(NolaRadius.pill)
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
