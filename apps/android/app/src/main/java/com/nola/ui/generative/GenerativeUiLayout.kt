package com.nola.ui.generative

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.nola.data.local.UiNodeSnapshot
import com.nola.data.local.UiSnapshot
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull

internal fun horizontalArrangement(justify: String): Arrangement.Horizontal = when (justify) {
    "center" -> Arrangement.Center
    "end" -> Arrangement.End
    "spaceBetween" -> Arrangement.SpaceBetween
    "spaceAround" -> Arrangement.SpaceAround
    "spaceEvenly" -> Arrangement.SpaceEvenly
    else -> Arrangement.Start
}
internal fun verticalArrangement(justify: String): Arrangement.Vertical = when (justify) {
    "center" -> Arrangement.Center
    "end" -> Arrangement.Bottom
    "spaceBetween" -> Arrangement.SpaceBetween
    "spaceAround" -> Arrangement.SpaceAround
    "spaceEvenly" -> Arrangement.SpaceEvenly
    else -> Arrangement.Top
}
internal fun UiNodeSnapshot.layoutText(property: String, default: String): String =
    (props[property] as? JsonPrimitive)?.contentOrNull ?: default
internal fun UiNodeSnapshot.layoutWeight(): Double? =
    (props["weight"] as? JsonPrimitive)?.doubleOrNull?.takeIf { it.isFinite() && it > 0.0 }

internal fun normalizedLayoutWeights(
    nodes: List<UiNodeSnapshot?>,
    stretch: Boolean,
    equalizeMetrics: Boolean = false,
): List<Float?> {
    val values = nodes.map { node ->
        node?.layoutWeight() ?: if (stretch || (equalizeMetrics && node?.component == "Metric")) 1.0 else null
    }
    val maximum = values.filterNotNull().maxOrNull() ?: return values.map { null }
    // Ratios preserve proportions without overflowing Compose's Float accumulator.
    return values.map { value -> value?.let { (it / maximum).toFloat().coerceAtLeast(Float.MIN_VALUE) } }
}

internal fun containsTabsDescendant(rootIds: List<String>, snapshot: UiSnapshot): Boolean {
    val visited = HashSet<String>()
    val stack = ArrayDeque(rootIds)
    while (stack.isNotEmpty()) {
        val id = stack.removeLast()
        if (!visited.add(id)) continue
        val node = snapshot.nodes[id] ?: continue
        if (node.component == "Tabs") return true
        node.slots.values.forEach { slotChildren ->
            slotChildren.forEach { childId ->
                if (childId !in visited) stack.addLast(childId)
            }
        }
    }
    return false
}

internal fun UiNodeSnapshot.layoutGapDp(defaultDp: Int): androidx.compose.ui.unit.Dp {
    val raw = props["gap"] as? JsonPrimitive ?: return defaultDp.dp
    raw.doubleOrNull?.takeIf { it.isFinite() && it >= 0.0 }?.let { return it.coerceIn(0.0, 64.0).dp }
    return when (raw.contentOrNull?.trim()?.lowercase()) {
        "none", "0" -> 0.dp
        "xs" -> 6.dp
        "sm" -> 8.dp
        "md" -> 14.dp
        "lg" -> 20.dp
        "xl" -> 26.dp
        else -> defaultDp.dp
    }
}

/** Native layout of an already resolved Core child slot. No binding or protocol evaluation. */
@Composable
internal fun GenerativeUiLayout(node: UiNodeSnapshot, snapshot: UiSnapshot, child: @Composable (String) -> Unit) {
    val horizontal = node.component == "Row" || node.component == "List" && node.layoutText("direction", "vertical") == "horizontal"
    val justify = node.layoutText("justify", "start")
    val ids = node.slots["children"].orEmpty()
    val childNodes = ids.map(snapshot.nodes::get)
    val defaultAlign = if (horizontal && childNodes.any { it?.component != "Metric" && it?.component != "Card" }) "center" else "stretch"
    val align = node.layoutText("align", defaultAlign)
    val hasMetrics = horizontal && childNodes.any { it?.component == "Metric" }
    val weights = normalizedLayoutWeights(childNodes, justify == "stretch", equalizeMetrics = horizontal)
    if (horizontal) {
        val gapDp = node.layoutGapDp(if (hasMetrics) 10 else 8)
        val useIntrinsicHeight = align == "stretch" && !containsTabsDescendant(ids, snapshot)
        val rowModifier = if (useIntrinsicHeight) Modifier.fillMaxWidth().height(IntrinsicSize.Min) else Modifier.fillMaxWidth()
        val rowArrangement = if (justify == "start") {
            Arrangement.spacedBy(gapDp)
        } else {
            horizontalArrangement(justify)
        }
        Row(rowModifier,
            horizontalArrangement = rowArrangement,
            verticalAlignment = when (align) { "center" -> Alignment.CenterVertically; "end" -> Alignment.Bottom; else -> Alignment.Top }) {
            ids.forEachIndexed { index, id -> key(id) {
                val weight = weights[index]
                var modifier: Modifier = Modifier
                if (weight != null) modifier = modifier.weight(weight)
                if (useIntrinsicHeight) modifier = modifier.fillMaxHeight()
                Box(modifier, propagateMinConstraints = true) { child(id) }
            } }
        }
    } else {
        val gapDp = node.layoutGapDp(12)
        val colArrangement = if (justify == "start") Arrangement.spacedBy(gapDp) else verticalArrangement(justify)
        Column(Modifier.fillMaxWidth(), verticalArrangement = colArrangement,
            horizontalAlignment = when (align) { "center" -> Alignment.CenterHorizontally; "end" -> Alignment.End; else -> Alignment.Start }) {
            ids.forEach { id -> key(id) {
                var modifier: Modifier = Modifier
                if (align == "stretch") modifier = modifier.fillMaxWidth()
                Box(modifier, propagateMinConstraints = true) { child(id) }
            } }
        }
    }
}
