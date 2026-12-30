// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.adaptive

import android.app.Activity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import androidx.window.layout.WindowLayoutInfo

enum class WindowWidthBucket {
    Compact,
    Medium,
    Expanded,
}

@Immutable
sealed interface FoldablePosture {
    data object Flat : FoldablePosture

    data class Book(
        val hingeLeftDp: Dp,
        val hingeRightDp: Dp,
        val hingeWidthDp: Dp,
    ) : FoldablePosture

    data class Tabletop(
        val hingeTopDp: Dp,
        val hingeBottomDp: Dp,
        val hingeHeightDp: Dp,
    ) : FoldablePosture
}

@Immutable
data class FoldableWindowState(
    val widthBucket: WindowWidthBucket = WindowWidthBucket.Compact,
    val posture: FoldablePosture = FoldablePosture.Flat,
    val widthDp: Dp = 412.dp,
    val heightDp: Dp = 915.dp,
) {
    val isDualPane: Boolean
        get() = posture is FoldablePosture.Book || widthDp >= 720.dp

    val isTabletop: Boolean
        get() = posture is FoldablePosture.Tabletop

    val isNarrowCover: Boolean
        get() = widthDp < 360.dp

    fun leftPaneWidthDp(availableWidthDp: Dp, fallbackFraction: Float = 0.36f, minDp: Dp = 260.dp, maxDp: Dp = 360.dp): Dp {
        val book = posture as? FoldablePosture.Book
        if (book != null && book.hingeLeftDp >= 220.dp && book.hingeLeftDp <= availableWidthDp - 240.dp) {
            return book.hingeLeftDp
        }
        return (availableWidthDp * fallbackFraction).coerceIn(minDp, maxDp.coerceAtMost(availableWidthDp * 0.45f))
    }

    fun hingeSpacerWidthDp(): Dp = when (val p = posture) {
        is FoldablePosture.Book -> p.hingeWidthDp.coerceAtLeast(1.dp)
        else -> 1.dp
    }

    fun hingeSpacerHeightDp(): Dp = when (val p = posture) {
        is FoldablePosture.Tabletop -> p.hingeHeightDp.coerceAtLeast(1.dp)
        else -> 0.dp
    }
}

val LocalFoldableWindowState = compositionLocalOf { FoldableWindowState() }

@Composable
fun rememberFoldableWindowState(activity: Activity?): FoldableWindowState {
    val config = LocalConfiguration.current
    val density = LocalDensity.current
    var layoutInfo by remember(activity) { mutableStateOf<WindowLayoutInfo?>(null) }

    LaunchedEffect(activity) {
        if (activity == null) return@LaunchedEffect
        WindowInfoTracker.getOrCreate(activity)
            .windowLayoutInfo(activity)
            .collect { info -> layoutInfo = info }
    }

    val widthDp = config.screenWidthDp.dp
    val heightDp = config.screenHeightDp.dp
    val bucket = when {
        config.screenWidthDp < 600 -> WindowWidthBucket.Compact
        config.screenWidthDp < 840 -> WindowWidthBucket.Medium
        else -> WindowWidthBucket.Expanded
    }

    val posture = remember(layoutInfo, density, widthDp, heightDp) {
        val feature = layoutInfo?.displayFeatures?.filterIsInstance<FoldingFeature>()?.firstOrNull()
        if (feature == null) {
            FoldablePosture.Flat
        } else {
            val bounds = feature.bounds
            val isSeparating = feature.isSeparating || feature.state == FoldingFeature.State.HALF_OPENED
            when {
                isSeparating && feature.orientation == FoldingFeature.Orientation.VERTICAL -> {
                    val left = with(density) { bounds.left.toDp() }
                    val right = with(density) { bounds.right.toDp() }
                    val width = with(density) { bounds.width().toDp() }
                    FoldablePosture.Book(hingeLeftDp = left, hingeRightDp = right, hingeWidthDp = width)
                }
                isSeparating && feature.orientation == FoldingFeature.Orientation.HORIZONTAL -> {
                    val top = with(density) { bounds.top.toDp() }
                    val bottom = with(density) { bounds.bottom.toDp() }
                    val height = with(density) { bounds.height().toDp() }
                    FoldablePosture.Tabletop(hingeTopDp = top, hingeBottomDp = bottom, hingeHeightDp = height)
                }
                else -> FoldablePosture.Flat
            }
        }
    }

    return remember(bucket, posture, widthDp, heightDp) {
        FoldableWindowState(
            widthBucket = bucket,
            posture = posture,
            widthDp = widthDp,
            heightDp = heightDp,
        )
    }
}
