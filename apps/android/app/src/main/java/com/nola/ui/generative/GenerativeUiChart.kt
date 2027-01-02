package com.nola.ui.generative

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.local.UiNodeSnapshot
import com.nola.ui.components.NolaColors
import kotlinx.serialization.json.*
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.roundToInt

/** What Core settled for a chart (`a2ui_chart.rs`). This file only draws it. */
private class ChartPlot(val names: List<String>, val series: List<ChartSeries>, val colors: List<Color>?, val ticks: List<Double>, private val prefix: String, private val suffix: String) {
    fun amount(value: Double): String = (if (value < 0) "-" else "") + prefix + java.text.NumberFormat.getInstance().apply { maximumFractionDigits = if (abs(value) >= 100) 1 else 2 }.format(abs(value)) + suffix
}
private class ChartSeries(val name: String, val color: Color, val values: List<Double?>)

// The same colors for data as on the Mac and the Web.
private val dataColorsLight = listOf(Color(0xFF4F6BED), Color(0xFF2A9D8F), Color(0xFFD98A2B), Color(0xFF8B6CE0), Color(0xFFD4666A), Color(0xFF64748B))
private val dataColorsDark = listOf(Color(0xFF7C9BFF), Color(0xFF5CCBB8), Color(0xFFEDB361), Color(0xFFB296FF), Color(0xFFEE8C90), Color(0xFF94A3B8))

private fun chartPlot(node: UiNodeSnapshot, dark: Boolean): ChartPlot? {
    val palette = if (dark) dataColorsDark else dataColorsLight
    fun paint(value: JsonElement?): Color = (value as? JsonPrimitive)?.let { own ->
        own.intOrNull?.let { palette[(it - 1).mod(palette.size)] } ?: runCatching { Color(android.graphics.Color.parseColor(own.content)) }.getOrNull()
    } ?: palette[0]
    fun number(value: JsonElement?) = (value as? JsonPrimitive)?.doubleOrNull?.takeIf(Double::isFinite)
    fun words(value: JsonElement?) = (value as? JsonPrimitive)?.contentOrNull.orEmpty()
    val plot = node.props["plot"] as? JsonObject
    if (plot == null) {
        // A computer with an earlier version of Nola sends only the points.
        val points = (node.props["series"] as? JsonArray).orEmpty().mapNotNull { item -> (item as? JsonObject)?.let { fields -> number(fields["value"])?.let { words(fields["label"]) to it } } }
        if (points.isEmpty()) return null
        val values = points.map { it.second }
        return ChartPlot(points.map { it.first }, listOf(ChartSeries("", palette[0], values)), points.indices.map { palette[it % palette.size] }.takeIf { node.layoutText("chartType", "bar") in listOf("pie", "donut") },
            listOf(minOf(0.0, values.min()), maxOf(0.0, values.max()).takeIf { it > values.min() } ?: (values.min() + 1)), "", node.layoutText("unit", ""))
    }
    val series = (plot["series"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.map { one ->
        ChartSeries(words(one["name"]), paint(one["color"]), (one["values"] as? JsonArray).orEmpty().map(::number))
    }
    return ChartPlot((plot["names"] as? JsonArray).orEmpty().map(::words), series, (plot["colors"] as? JsonArray)?.map(::paint), (plot["ticks"] as? JsonArray).orEmpty().mapNotNull(::number).ifEmpty { listOf(0.0, 1.0) }, words(plot["prefix"]), words(plot["suffix"])).takeIf { series.isNotEmpty() }
}

@Composable
internal fun GenerativeUiChart(node: UiNodeSnapshot) {
    val kind = node.layoutText("chartType", "bar")
    val title = node.layoutText("title", "")
    val caption = node.layoutText("caption", "")
    val round = kind == "pie" || kind == "donut"
    val dark = NolaColors.isDark
    val plot = remember(node.props, dark) { chartPlot(node, dark) }
    val legend = (node.props["showLegend"] as? JsonPrimitive)?.booleanOrNull ?: (round || (plot?.series?.size ?: 0) > 1)
    var picked by remember(plot?.names?.size) { mutableStateOf<Int?>(null) }

    RichCard {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            // What was touched is read up here, where no finger covers it. Without a title its line is there beforehand, so nothing moves.
            if (title.isNotBlank() || plot != null && !round) Row(Modifier.fillMaxWidth().heightIn(min = 20.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                picked?.takeIf { plot != null && !round }?.let { at ->
                    Text(plot!!.names.getOrNull(at).orEmpty(), Modifier.widthIn(max = 120.dp), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    plot.series.take(3).forEach { one -> one.values.getOrNull(at)?.let { ChartMark(one.color, plot.amount(it), strong = true) } }
                }
            }
            val total = plot?.series?.firstOrNull()?.values.orEmpty().sumOf { maxOf(0.0, it ?: 0.0) }
            if (plot == null || round && total <= 0) {
                Text(stringResource(R.string.a2ui_chart_empty), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else if (round) {
                RoundChart(plot, total, ring = kind == "donut")
                if (legend) ChartLegend(plot.names.mapIndexed { i, name ->
                    val value = maxOf(0.0, plot.series[0].values.getOrNull(i) ?: 0.0)
                    plot.sliceColor(i) to "$name: ${plot.amount(value)} (${(value / total * 100).roundToInt()}%)"
                })
            } else {
                PlaneChart(plot, line = kind == "line", picked) { picked = if (picked == it) null else it }
                if (legend && plot.series.size > 1) ChartLegend(plot.series.map { it.color to it.name })
            }
            if (caption.isNotBlank()) Text(caption, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

private fun ChartPlot.sliceColor(at: Int) = colors?.getOrNull(at) ?: series[0].color

@Composable
private fun PlaneChart(plot: ChartPlot, line: Boolean, picked: Int?, onPick: (Int) -> Unit) {
    val measurer = rememberTextMeasurer()
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val small = MaterialTheme.typography.labelSmall.copy(color = muted)
    val strong = small.copy(fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface)
    val grid = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (NolaColors.isDark) 0.45f else 0.55f)
    val surface = MaterialTheme.colorScheme.surface
    val ticks = remember(plot, small) { plot.ticks.map { measurer.measure(plot.amount(it), small) } }
    val count = plot.names.size.coerceAtLeast(1)
    val words = remember(plot) { plot.names.mapIndexed { i, name -> name + ": " + plot.series.joinToString { one -> one.values.getOrNull(i)?.let { plot.amount(it) }.orEmpty() } }.joinToString("; ") }
    val axis = (ticks.maxOfOrNull { it.size.width } ?: 0) + with(androidx.compose.ui.platform.LocalDensity.current) { 8.dp.toPx() }
    Canvas(Modifier.fillMaxWidth().height(204.dp).semantics { contentDescription = words }.pointerInput(plot, axis) {
        detectTapGestures { at ->
            val room = size.width - axis
            val index = if (line && count > 1) ((at.x - axis) / (room / (count - 1))).roundToInt() else ((at.x - axis) / (room / count)).toInt()
            onPick(index.coerceIn(0, count - 1))
        }
    }) {
        val top = 18.dp.toPx(); val bottom = size.height - 24.dp.toPx(); val room = size.width - axis
        val low = plot.ticks.first(); val span = (plot.ticks.last() - low).takeIf { it > 0 } ?: 1.0
        fun y(value: Double) = bottom - ((value - low) / span).toFloat() * (bottom - top)
        plot.ticks.forEachIndexed { i, tick ->
            drawLine(if (tick == 0.0) grid.copy(alpha = 1f) else grid, Offset(axis, y(tick)), Offset(size.width, y(tick)), 1.dp.toPx(), pathEffect = if (tick == 0.0) null else PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx())))
            drawText(ticks[i], topLeft = Offset(axis - 8.dp.toPx() - ticks[i].size.width, y(tick) - ticks[i].size.height / 2))
        }
        val cell = room / count
        val middle = { i: Int -> if (line) (if (count > 1) axis + 6.dp.toPx() + (room - 12.dp.toPx()) * i / (count - 1) else axis + room / 2) else axis + cell * (i + 0.5f) }
        picked?.takeIf { it < count }?.let { i ->
            if (line) drawLine(muted.copy(alpha = 0.5f), Offset(middle(i), top), Offset(middle(i), bottom), 1.dp.toPx())
            else drawRoundRect(muted.copy(alpha = 0.08f), Offset(middle(i) - cell / 2, top), Size(cell, bottom - top), CornerRadius(6.dp.toPx()))
        }
        if (line) plot.series.forEach { drawSeries(it, middle, ::y, filled = plot.series.size == 1, surface) }
        else drawBars(plot, cell, middle, ::y, measurer.let { m -> { value: Double, bold: Boolean -> m.measure(plot.amount(value), if (bold) strong else small) } }, picked)
        drawNames(plot.names, cell, middle, bottom + 7.dp.toPx(), small) { name, width -> measurer.measure(name, small, TextOverflow.Ellipsis, maxLines = 1, constraints = Constraints(maxWidth = width.coerceAtLeast(1))) }
    }
}

/** When the names do not fit side by side, only every second or third is written. */
private fun DrawScope.drawNames(names: List<String>, cell: Float, middle: (Int) -> Float, y: Float, style: TextStyle, measure: (String, Int) -> TextLayoutResult) {
    val limit = maxOf(cell, 64.dp.toPx()).toInt()
    val shown = names.map { measure(it, limit) }
    val step = ceil((shown.maxOfOrNull { it.size.width } ?: 0).plus(6.dp.toPx()) / cell).toInt().coerceAtLeast(1)
    var free = 0f
    for (i in shown.indices step step) {
        val width = shown[i].size.width
        val x = (middle(i) - width / 2).coerceIn(0f, (size.width - width).coerceAtLeast(0f))
        if (x < free) continue
        drawText(shown[i], style.color, Offset(x, y)); free = x + width + 6.dp.toPx()
    }
}

private fun DrawScope.drawBars(plot: ChartPlot, cell: Float, middle: (Int) -> Float, y: (Double) -> Float, measure: (Double, Boolean) -> TextLayoutResult, picked: Int?) {
    val several = plot.series.size
    val gap = if (several > 1) 3.dp.toPx() else 0f
    val width = ((cell - minOf(cell * 0.4f, 28.dp.toPx()) - gap * (several - 1)) / several).coerceIn(2.dp.toPx(), if (several > 1) 30.dp.toPx() else 44.dp.toPx())
    val labels = plot.series.singleOrNull()?.values?.mapIndexed { i, value -> value?.let { measure(it, i == picked) } }?.takeIf { all -> all.all { it == null || it.size.width < cell } }
    plot.names.indices.forEach { i ->
        val start = middle(i) - (width * several + gap * (several - 1)) / 2
        plot.series.forEachIndexed { at, one ->
            val value = one.values.getOrNull(i) ?: return@forEachIndexed
            val color = if (several == 1) plot.sliceColor(i) else one.color
            val edge = y(value); val zero = y(0.0)
            val from = minOf(edge, zero); val height = abs(edge - zero).coerceAtLeast(if (value == 0.0) 0f else 2.dp.toPx())
            val left = start + at * (width + gap)
            val round = CornerRadius(minOf(6.dp.toPx(), width / 2)); val flat = CornerRadius.Zero
            val shape = Path().apply {
                addRoundRect(if (value < 0) RoundRect(left, from, left + width, from + height, flat, flat, round, round) else RoundRect(left, from, left + width, from + height, round, round, flat, flat))
            }
            drawPath(shape, Brush.verticalGradient(listOf(color, color.copy(alpha = 0.78f)), from, from + height))
            labels?.get(i)?.let { text -> drawText(text, topLeft = Offset(left + (width - text.size.width) / 2, if (value < 0) from + height + 2.dp.toPx() else from - text.size.height - 2.dp.toPx())) }
        }
    }
}

private fun DrawScope.drawSeries(one: ChartSeries, middle: (Int) -> Float, y: (Double) -> Float, filled: Boolean, surface: Color) {
    val points = one.values.mapIndexedNotNull { i, value -> value?.let { Offset(middle(i), y(it)) } }
    if (points.size > 1) {
        val path = Path().apply { points.forEachIndexed { i, p -> if (i == 0) moveTo(p.x, p.y) else lineTo(p.x, p.y) } }
        if (filled) {
            val area = Path().apply { addPath(path); lineTo(points.last().x, y(0.0)); lineTo(points.first().x, y(0.0)); close() }
            drawPath(area, Brush.verticalGradient(listOf(one.color.copy(alpha = 0.20f), one.color.copy(alpha = 0.01f)), points.minOf { it.y }, maxOf(y(0.0), points.minOf { it.y } + 1)))
        }
        drawPath(path, one.color, style = Stroke(2.25.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
    val dense = points.size > 24
    if (!dense) points.forEach { drawCircle(surface, 5.dp.toPx(), it); drawCircle(one.color, 3.75.dp.toPx(), it) }
}

@Composable
private fun RoundChart(plot: ChartPlot, total: Double, ring: Boolean) {
    val values = plot.names.indices.map { maxOf(0.0, plot.series[0].values.getOrNull(it) ?: 0.0) }
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        Canvas(Modifier.size(164.dp)) {
            val thick = if (ring) size.minDimension * 0.2f else size.minDimension / 2
            val inset = thick / 2
            // A narrow gap between two slices, in degrees at half their depth.
            val gap = if (values.count { it > 0 } > 1) Math.toDegrees((2.dp.toPx() / (size.minDimension / 2 - inset)).toDouble()).toFloat() else 0f
            var at = -90f
            values.forEachIndexed { i, value ->
                val sweep = (value / total * 360).toFloat()
                if (value > 0) drawArc(plot.sliceColor(i), at + gap / 2, (sweep - gap).coerceAtLeast(0.5f), false, Offset(inset, inset), Size(size.width - thick, size.height - thick), style = Stroke(thick))
                at += sweep
            }
        }
        if (ring) Text(plot.amount(total), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface, maxLines = 1)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChartLegend(items: List<Pair<Color, String>>) {
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        items.forEach { (color, text) -> ChartMark(color, text) }
    }
}

@Composable
private fun ChartMark(color: Color, text: String, strong: Boolean = false) = Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
    Box(Modifier.size(8.dp).clip(CircleShape).background(color))
    Text(text, style = MaterialTheme.typography.labelSmall, fontWeight = if (strong) FontWeight.SemiBold else null, maxLines = 1,
        color = if (strong) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
}
