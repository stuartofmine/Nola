package com.nola.ui.generative

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.IntrinsicMeasurable
import androidx.compose.ui.layout.IntrinsicMeasureScope
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Measurable
import androidx.compose.ui.layout.MeasurePolicy
import androidx.compose.ui.layout.MeasureResult
import androidx.compose.ui.layout.MeasureScope
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.nola.data.local.UiNodeSnapshot
import com.nola.data.local.UiSnapshot
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.floatOrNull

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
/** Tabs and tables only learn their size while they are laid out, so their height cannot be asked before. */
private fun containsLateSize(rootIds: List<String>, snapshot: UiSnapshot): Boolean {
    val visited = HashSet<String>()
    val stack = ArrayDeque(rootIds)
    while (stack.isNotEmpty()) {
        val id = stack.removeLast()
        if (!visited.add(id)) continue
        val node = snapshot.nodes[id] ?: continue
        if (node.component == "Tabs" || node.component == "Table") return true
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

/** What Core settled for a child of a row (`settle_rows`). A child without it keeps its own size. */
private class RowRoom(val share: Float, val least: Dp, val hug: Boolean)

private fun UiNodeSnapshot.rowRoom(snapshot: UiSnapshot): RowRoom? {
    val number = { name: String -> (props[name] as? JsonPrimitive)?.floatOrNull?.takeIf { it.isFinite() && it > 0f } }
    val share = number("share") ?: return if (containsLateSize(listOf(instance_id), snapshot)) RowRoom(1f, 160.dp, false) else null
    return RowRoom(share, (number("minWidth") ?: 0f).dp, (props["hug"] as? JsonPrimitive)?.booleanOrNull == true)
}

/** Native layout of an already resolved Core child slot. No binding or protocol evaluation. */
@Composable
internal fun GenerativeUiLayout(node: UiNodeSnapshot, snapshot: UiSnapshot, child: @Composable (String) -> Unit) {
    val horizontal = node.component == "Row" || node.component == "List" && node.layoutText("direction", "vertical") == "horizontal"
    val justify = node.layoutText("justify", "start")
    val ids = node.slots["children"].orEmpty()
    val align = node.layoutText("align", if (horizontal) "center" else "stretch")
    val gap = node.layoutGapDp(12)
    if (horizontal) {
        val rooms = ids.map { id -> snapshot.nodes[id]?.rowRoom(snapshot) }
        val stretch = align == "stretch" && !containsLateSize(ids, snapshot)
        Layout(
            content = { ids.forEach { id -> key(id) { Box(propagateMinConstraints = true) { child(id) } } } },
            measurePolicy = remember(rooms.map { Triple(it?.share, it?.least, it?.hug) }, gap, justify, align, stretch) { GenerativeUiRowPolicy(rooms, gap, justify, align, stretch) },
        )
    } else {
        val colArrangement = if (justify == "start") Arrangement.spacedBy(gap) else verticalArrangement(justify)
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

/** A wrapping row with the same steps as `flex-wrap` on the Web: fill a line, then share what is left of it. */
private class GenerativeUiRowPolicy(
    private val rooms: List<RowRoom?>, private val gap: Dp, private val justify: String, private val align: String, private val stretch: Boolean,
) : MeasurePolicy {
    private class Line(val items: List<Int>, val widths: IntArray)

    private fun Density.lines(measurables: List<IntrinsicMeasurable>, width: Int): List<Line> {
        val space = gap.roundToPx()
        val natural = IntArray(measurables.size) { i ->
            val room = rooms.getOrNull(i)
            if (room == null || room.hug) measurables[i].maxIntrinsicWidth(Constraints.Infinity).coerceAtMost(width) else width
        }
        val basis = IntArray(measurables.size) { i -> rooms.getOrNull(i)?.let { minOf(it.least.roundToPx(), natural[i]) } ?: natural[i] }
        val lines = ArrayList<List<Int>>()
        var line = ArrayList<Int>(); var used = 0
        for (i in measurables.indices) {
            if (line.isNotEmpty() && used + space + basis[i] > width) { lines += line; line = ArrayList(); used = 0 }
            used += basis[i] + if (line.isEmpty()) 0 else space
            line += i
        }
        if (line.isNotEmpty()) lines += line
        return lines.map { items ->
            val widths = IntArray(items.size) { basis[items[it]] }
            var open = items.indices.filter { rooms.getOrNull(items[it]) != null }
            while (open.isNotEmpty()) {
                val free = (width - space * (items.size - 1) - items.indices.sumOf { if (it in open) basis[items[it]] else widths[it] }).coerceAtLeast(0)
                val total = open.sumOf { rooms[items[it]]!!.share.toDouble() }
                val grown = open.associateWith { basis[items[it]] + (free * rooms[items[it]]!!.share / total).toInt() }
                val full = grown.filter { (at, size) -> size > natural[items[at]] }.keys
                (full.ifEmpty { open }).forEach { widths[it] = minOf(grown.getValue(it), natural[items[it]]) }
                if (full.isEmpty()) break
                open = open - full
            }
            Line(items, widths)
        }
    }

    override fun MeasureScope.measure(measurables: List<Measurable>, constraints: Constraints): MeasureResult {
        val width = if (constraints.hasBoundedWidth) constraints.maxWidth else maxOf(constraints.minWidth, maxIntrinsicWidth(measurables, Constraints.Infinity))
        val space = gap.roundToPx()
        val lines = lines(measurables, width)
        val placed = lines.map { line ->
            val least = if (stretch) line.items.indices.maxOf { measurables[line.items[it]].minIntrinsicHeight(line.widths[it]) } else 0
            line.items.mapIndexed { at, i -> measurables[i].measure(Constraints(minWidth = line.widths[at], maxWidth = line.widths[at], minHeight = least)) }
        }
        val used = placed.map { row -> row.sumOf { it.width } + space * (row.size - 1) }
        val fills = justify != "start" || rooms.any { it != null && !it.hug }
        val across = if (fills) width else (used.maxOrNull() ?: 0).coerceIn(constraints.minWidth, width)
        val heights = placed.map { row -> row.maxOf { it.height } }
        return layout(across, (heights.sum() + space * (lines.size - 1).coerceAtLeast(0)).coerceAtLeast(constraints.minHeight)) {
            var y = 0
            placed.forEachIndexed { index, row ->
                val rest = (across - used[index]).coerceAtLeast(0)
                val (start, extra) = when (justify) {
                    "center" -> rest / 2 to 0
                    "end" -> rest to 0
                    "spaceBetween" -> 0 to if (row.size > 1) rest / (row.size - 1) else 0
                    "spaceAround" -> rest / row.size / 2 to rest / row.size
                    "spaceEvenly" -> rest / (row.size + 1) to rest / (row.size + 1)
                    else -> 0 to 0
                }
                var x = start
                row.forEach { item ->
                    val spare = heights[index] - item.height
                    item.placeRelative(x, y + when (align) { "center" -> spare / 2; "end" -> spare; else -> 0 })
                    x += item.width + space + extra
                }
                y += heights[index] + space
            }
        }
    }

    override fun IntrinsicMeasureScope.maxIntrinsicWidth(measurables: List<IntrinsicMeasurable>, height: Int): Int =
        measurables.sumOf { it.maxIntrinsicWidth(Constraints.Infinity) } + gap.roundToPx() * (measurables.size - 1).coerceAtLeast(0)
    override fun IntrinsicMeasureScope.minIntrinsicWidth(measurables: List<IntrinsicMeasurable>, height: Int): Int =
        measurables.indices.maxOfOrNull { i -> rooms.getOrNull(i)?.least?.roundToPx() ?: measurables[i].minIntrinsicWidth(Constraints.Infinity) } ?: 0
    override fun IntrinsicMeasureScope.minIntrinsicHeight(measurables: List<IntrinsicMeasurable>, width: Int): Int = heightFor(measurables, width)
    override fun IntrinsicMeasureScope.maxIntrinsicHeight(measurables: List<IntrinsicMeasurable>, width: Int): Int = heightFor(measurables, width)

    private fun IntrinsicMeasureScope.heightFor(measurables: List<IntrinsicMeasurable>, width: Int): Int {
        val lines = lines(measurables, if (width == Constraints.Infinity) maxIntrinsicWidth(measurables, Constraints.Infinity) else width)
        return lines.sumOf { line -> line.items.indices.maxOf { measurables[line.items[it]].minIntrinsicHeight(line.widths[it]) } } + gap.roundToPx() * (lines.size - 1).coerceAtLeast(0)
    }
}
