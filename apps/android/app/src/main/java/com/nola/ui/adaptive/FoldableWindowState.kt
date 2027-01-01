// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.adaptive

import android.app.Activity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogWindowProvider
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import androidx.window.layout.WindowMetricsCalculator
import kotlinx.coroutines.flow.map

/** A fold from the top to the bottom of the window. It has a width where a hinge covers the screen. */
@Immutable
data class WindowFold(val left: Dp, val right: Dp, val bent: Boolean)

/** What the window gives to the pages. */
@Immutable
data class FoldableWindowState(
    val widthDp: Dp = 412.dp,
    val heightDp: Dp = 915.dp,
    val folds: List<WindowFold> = emptyList(),
) {
    /**
     * Two columns follow from the size alone: a page does not change under the hands when the
     * screen bends. A phone held sideways is wide too, but too low for two columns.
     */
    val isDualPane: Boolean get() = widthDp >= 640.dp && heightDp >= 480.dp

    val isNarrowCover: Boolean get() = widthDp < 360.dp

    /** The list and the line beside it, in a page that reaches the far edge of the window. */
    fun listPane(pageWidth: Dp, rtl: Boolean): Pair<Dp, Dp> {
        folds.forEach { fold ->
            val list = if (rtl) pageWidth - fold.right else fold.left - (widthDp - pageWidth)
            val line = (fold.right - fold.left).coerceAtLeast(1.dp)
            if (list in 240.dp..420.dp && pageWidth - list - line >= 300.dp) return list to line
        }
        return (pageWidth * 0.36f).coerceIn(260.dp, 360.dp) to 1.dp
    }

    /** The side of a bent screen where a dialog stands: its width, and its center as seen from the middle of the window. */
    fun dialogSide(rtl: Boolean): Pair<Dp, Dp>? {
        val fold = folds.lastOrNull { it.bent } ?: return null
        val (from, to) = if (rtl) 0.dp to fold.left else fold.right to widthDp
        return (to - from to (from + to - widthDp) / 2).takeIf { (width) -> width >= 300.dp }
    }
}

val LocalFoldableWindowState = compositionLocalOf { FoldableWindowState() }

@Composable
fun rememberFoldableWindowState(activity: Activity): FoldableWindowState {
    val density = LocalDensity.current
    // A half-open screen has the size of an open one, so it changes the folds and not the configuration.
    val features by remember(activity) {
        WindowInfoTracker.getOrCreate(activity).windowLayoutInfo(activity).map { it.displayFeatures.filterIsInstance<FoldingFeature>() }
    }.collectAsState(emptyList())
    val configuration = LocalConfiguration.current
    return remember(features, density, configuration) {
        val window = WindowMetricsCalculator.getOrCreate().computeCurrentWindowMetrics(activity).bounds
        with(density) {
            FoldableWindowState(window.width().toDp(), window.height().toDp(), features
                .filter { it.orientation == FoldingFeature.Orientation.VERTICAL }
                .map { WindowFold(it.bounds.left.toDp(), it.bounds.right.toDp(), it.isSeparating) })
        }
    }
}

/** A list beside its page. The line between them lies on the fold where there is one. */
@Composable
fun NolaTwoPanes(tag: String, list: @Composable () -> Unit, page: @Composable () -> Unit) {
    val window = LocalFoldableWindowState.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    BoxWithConstraints(Modifier.fillMaxSize().testTag(tag)) {
        val (listWidth, line) = window.listPane(maxWidth, rtl)
        Row(Modifier.fillMaxSize()) {
            Box(Modifier.width(listWidth).fillMaxHeight()) { list() }
            Box(Modifier.width(line).fillMaxHeight().background(MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f)))
            Box(Modifier.weight(1f).fillMaxHeight()) { page() }
        }
    }
}

/** Put in a dialog, it moves the dialog to one side of a bent screen. */
@Composable
internal fun KeepDialogOffFold() {
    val window = (LocalView.current.parent as? DialogWindowProvider)?.window ?: return
    val side = LocalFoldableWindowState.current.dialogSide(LocalLayoutDirection.current == LayoutDirection.Rtl)
    val shift = with(LocalDensity.current) { (side?.second ?: 0.dp).roundToPx() }
    SideEffect { if (window.attributes.x != shift) window.attributes = window.attributes.apply { x = shift } }
}
