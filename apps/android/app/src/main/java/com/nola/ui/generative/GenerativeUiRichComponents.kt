package com.nola.ui.generative

import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaTextField
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nola.R
import com.nola.data.local.UiNodeSnapshot
import com.nola.ui.components.NolaColors
import com.nola.ui.theme.NolaIcons
import kotlinx.serialization.json.*
import java.util.Locale
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlin.math.sin

private data class TableColumnSpec(val key: String, val label: String, val align: String, val sortable: Boolean)
private data class ChartPoint(val label: String, val value: Double, val color: Color)
private data class SemanticTonePalette(
    val accent: Color,
    val fill: Color,
    val border: Color,
    val ink: Color,
    val gradientStart: Color,
    val gradientEnd: Color,
)

// Unified Editorial Muted 6-Color Data Palette
private val chartPaletteLight = listOf(
    Color(0xFF4F6BED), Color(0xFF2A9D8F), Color(0xFFD98A2B),
    Color(0xFF8B6CE0), Color(0xFFD4666A), Color(0xFF64748B),
)
private val chartPaletteDark = listOf(
    Color(0xFF7C9BFF), Color(0xFF5CCBB8), Color(0xFFEDB361),
    Color(0xFFB296FF), Color(0xFFEE8C90), Color(0xFF94A3B8),
)

private fun JsonElement?.asDisplayString(): String = when (this) {
    null, is JsonNull -> ""
    is JsonPrimitive -> contentOrNull.orEmpty()
    else -> toString()
}

private fun JsonElement?.asFiniteDoubleOrNull(): Double? {
    val primitive = this as? JsonPrimitive ?: return null
    return (primitive.doubleOrNull ?: primitive.contentOrNull?.trim()?.toDoubleOrNull())?.takeIf(Double::isFinite)
}

private fun JsonObject.firstString(vararg keys: String): String? =
    keys.firstNotNullOfOrNull { (this[it] as? JsonPrimitive)?.contentOrNull }

private fun UiNodeSnapshot.richText(name: String): String = (props[name] as? JsonPrimitive)?.contentOrNull.orEmpty()
private fun UiNodeSnapshot.richFlag(name: String, default: Boolean): Boolean = (props[name] as? JsonPrimitive)?.booleanOrNull ?: default
private fun UiNodeSnapshot.richNumber(name: String, default: Double): Double = props[name].asFiniteDoubleOrNull() ?: default

private fun parseHexColorOrNull(raw: String?): Color? {
    val trimmed = raw?.trim().orEmpty()
    if (!trimmed.startsWith("#")) return null
    val normalized = when (trimmed.length) {
        4 -> "#${trimmed[1]}${trimmed[1]}${trimmed[2]}${trimmed[2]}${trimmed[3]}${trimmed[3]}"
        7, 9 -> trimmed
        else -> return null
    }
    return runCatching { Color(android.graphics.Color.parseColor(normalized)) }.getOrNull()
}

private fun formatChartValue(value: Double, unit: String): String {
    if (!value.isFinite()) return "0$unit"
    val formatted = when {
        abs(value) >= 100.0 -> java.text.NumberFormat.getInstance().apply { maximumFractionDigits = 1 }.format(value)
        else -> java.text.NumberFormat.getInstance().apply { maximumFractionDigits = 2 }.format(value)
    }
    return if (unit.isEmpty()) formatted else "$formatted$unit"
}

private fun tonePalette(
    accent: Color, fillAlpha: Float, borderAlpha: Float, ink: Color,
    gradientStart: Color = accent, gradientEnd: Color = accent,
) = SemanticTonePalette(accent, accent.copy(alpha = fillAlpha), accent.copy(alpha = borderAlpha), ink, gradientStart, gradientEnd)

@Composable
private fun resolveSemanticTone(tone: String): SemanticTonePalette {
    val dark = NolaColors.isDark
    return when (tone.lowercase(Locale.ROOT)) {
        "accent", "info" -> if (dark) tonePalette(Color(0xFF7C9BFF), 0.13f, 0.28f, Color(0xFFA6BCFF), Color(0xFF6482F5), Color(0xFF7C9BFF))
        else tonePalette(Color(0xFF4F6BED), 0.085f, 0.24f, Color(0xFF3950B8), Color(0xFF4F6BED), Color(0xFF6B84F5))
        "success" -> if (dark) tonePalette(Color(0xFF5CCBB8), 0.13f, 0.28f, Color(0xFF8BE0D1), Color(0xFF42B8A4), Color(0xFF5CCBB8))
        else tonePalette(Color(0xFF2A9D8F), 0.085f, 0.24f, Color(0xFF1E7368), Color(0xFF2A9D8F), Color(0xFF45B7A8))
        "warning" -> if (dark) tonePalette(Color(0xFFEDB361), 0.13f, 0.28f, Color(0xFFF5CC8E), Color(0xFFDC9E48), Color(0xFFEDB361))
        else tonePalette(Color(0xFFD98A2B), 0.09f, 0.26f, Color(0xFF9A5C12), Color(0xFFD98A2B), Color(0xFFE7A24C))
        "danger", "error" -> if (dark) tonePalette(Color(0xFFEE8C90), 0.13f, 0.28f, Color(0xFFF6B0B3), Color(0xFFD97276), Color(0xFFEE8C90))
        else tonePalette(Color(0xFFD4666A), 0.085f, 0.24f, Color(0xFFA83E43), Color(0xFFD4666A), Color(0xFFE38387))
        else -> {
            val ink = MaterialTheme.colorScheme.onSurfaceVariant
            if (dark) tonePalette(Color(0xFF94A3B8), 0.12f, 0.26f, ink, Color(0xFF6482F5), Color(0xFF7C9BFF))
            else tonePalette(Color(0xFF64748B), 0.08f, 0.22f, ink, Color(0xFF4F6BED), Color(0xFF6B84F5))
        }
    }
}

@Composable
private fun RichCard(
    color: Color = MaterialTheme.colorScheme.surface,
    border: BorderStroke = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (NolaColors.isDark) 0.72f else 0.85f)),
    content: @Composable () -> Unit,
) {
    Surface(modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(NolaRadius.md), color = color, border = border, content = content)
}

/** A chosen option is tinted, so it does not look like the main button next to it. */
@Composable
internal fun GenerativeUiOption(text: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val tone = resolveSemanticTone("accent")
    com.nola.ui.components.NolaChoiceFilterChip(
        selected, onClick, enabled = enabled,
        label = { Text(text, style = MaterialTheme.typography.bodySmall, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal) },
        colors = com.nola.ui.components.nolaChoiceChipColors().copy(
            selectedContainerColor = tone.fill, selectedLabelColor = tone.ink, disabledSelectedContainerColor = tone.fill,
        ),
        border = if (selected) BorderStroke(1.25.dp, tone.accent.copy(alpha = if (enabled) 0.7f else 0.3f))
            else com.nola.ui.components.nolaChoiceChipBorder(enabled, false),
    )
}

@Composable
private fun TonePill(
    text: String,
    palette: SemanticTonePalette,
    horizontalPadding: Dp = 10.dp,
    verticalPadding: Dp = 3.5.dp,
    letterSpacing: Boolean = false,
) {
    Surface(shape = CircleShape, color = palette.fill, border = BorderStroke(1.dp, palette.border)) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = if (letterSpacing) 0.15.sp else MaterialTheme.typography.labelSmall.letterSpacing,
            color = palette.ink, maxLines = 1, softWrap = false, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(horizontal = horizontalPadding, vertical = verticalPadding),
        )
    }
}

@Composable
internal fun GenerativeUiTable(node: UiNodeSnapshot) {
    val tableSortable = node.richFlag("sortable", true)
    val searchable = node.richFlag("searchable", false)
    val compact = node.richFlag("compact", false)
    val caption = node.richText("caption").ifBlank { node.richText("title") }
    val rawColumns = node.props["columns"] ?: node.props["headers"] ?: node.props["header"] ?: node.props["cols"]

    val columns = remember(rawColumns, node.props["rows"], tableSortable) {
        val parsed = (rawColumns as? JsonArray).orEmpty().mapIndexedNotNull { index, item ->
            when (item) {
                is JsonObject -> {
                    val key = item.firstString("key", "dataIndex", "accessorKey", "accessor", "field", "id", "name", "label", "title", "header") ?: index.toString()
                    val label = item.firstString("label", "title", "header", "name") ?: key
                    val align = item.firstString("align").orEmpty()
                    val colSortable = (item["sortable"] as? JsonPrimitive)?.booleanOrNull ?: true
                    TableColumnSpec(key, label, align, tableSortable && colSortable)
                }
                is JsonPrimitive -> {
                    val text = item.contentOrNull.orEmpty()
                    TableColumnSpec(text.ifEmpty { index.toString() }, text, "left", tableSortable)
                }
                else -> null
            }
        }
        parsed.ifEmpty {
            ((node.props["rows"] as? JsonArray)?.firstOrNull() as? JsonObject)?.keys
                ?.map { TableColumnSpec(it, it, "left", tableSortable) }.orEmpty()
        }
    }

    val rawRows = remember(node.props["rows"], columns) {
        (node.props["rows"] as? JsonArray).orEmpty().map { row ->
            when (row) {
                is JsonObject -> columns.map { row[it.key] }
                is JsonArray -> columns.indices.map { row.getOrNull(it) }
                else -> List(columns.size) { null }
            }
        }
    }

    // Preserve sort and search state across streaming revisions (Anti Snap-back).
    var sortColumnIndex by remember(node.instance_id) { mutableStateOf<Int?>(null) }
    var sortAscending by remember(node.instance_id) { mutableStateOf(true) }
    var searchQuery by remember(node.instance_id) { mutableStateOf("") }
    val activeSortIndex = sortColumnIndex?.takeIf { it in columns.indices && columns[it].sortable }

    val displayedRows = remember(rawRows, searchQuery, activeSortIndex, sortAscending) {
        val needle = searchQuery.trim().lowercase(Locale.ROOT)
        val filtered = if (needle.isEmpty()) rawRows else rawRows.filter { row ->
            row.any { it.asDisplayString().lowercase(Locale.ROOT).contains(needle) }
        }
        if (activeSortIndex == null) filtered else filtered.sortedWith { left, right ->
            val l = left.getOrNull(activeSortIndex)
            val r = right.getOrNull(activeSortIndex)
            val lNum = l.asFiniteDoubleOrNull()
            val rNum = r.asFiniteDoubleOrNull()
            val cmp = if (lNum != null && rNum != null) lNum.compareTo(rNum)
            else l.asDisplayString().lowercase(Locale.ROOT).compareTo(r.asDisplayString().lowercase(Locale.ROOT))
            if (sortAscending) cmp else -cmp
        }
    }

    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (caption.isNotBlank()) {
            Text(caption, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (searchable) {
            NolaTextField(
                value = searchQuery,
                onValueChange = { searchQuery = it },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                placeholder = { Text(stringResource(R.string.common_search)) },
                leadingIcon = { Icon(NolaIcons.Search, null, Modifier.size(18.dp)) },
                trailingIcon = if (searchQuery.isNotEmpty()) ({
                    IconButton(onClick = { searchQuery = "" }) {
                        Icon(NolaIcons.Close, stringResource(R.string.notifications_clear_search), Modifier.size(18.dp))
                    }
                }) else null,
            )
        }

        if (columns.isNotEmpty()) {
            val isDark = NolaColors.isDark
            val headerVPad = if (compact) 7.dp else 9.dp
            val rowVPad = if (compact) 8.dp else 11.dp
            val hPad = if (compact) 10.dp else 12.dp
            val minColWidth = if (compact) 104.dp else 128.dp
            val headerBg = MaterialTheme.colorScheme.surfaceContainerLow
            val stripeBg = MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.035f else 0.022f)
            val dividerColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (isDark) 0.55f else 0.65f)
            val accentTone = resolveSemanticTone("accent")

            RichCard {
                BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                    val colWidth = maxOf(minColWidth, maxWidth / columns.size)
                    Box(modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
                        Column {
                            Row(modifier = Modifier.background(headerBg), verticalAlignment = Alignment.CenterVertically) {
                                columns.forEachIndexed { colIndex, column ->
                                    val isSorted = activeSortIndex == colIndex
                                    val arrangement = when (column.align.lowercase(Locale.ROOT)) {
                                        "center" -> Arrangement.Center
                                        "right", "end" -> Arrangement.End
                                        else -> Arrangement.Start
                                    }
                                    Row(
                                        modifier = Modifier.width(colWidth)
                                            .then(if (column.sortable) Modifier.clickable {
                                                if (sortColumnIndex == colIndex) sortAscending = !sortAscending
                                                else { sortColumnIndex = colIndex; sortAscending = true }
                                            } else Modifier)
                                            .padding(horizontal = hPad, vertical = headerVPad),
                                        horizontalArrangement = arrangement,
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Text(
                                            text = column.label,
                                            style = MaterialTheme.typography.labelMedium,
                                            fontWeight = FontWeight.SemiBold,
                                            letterSpacing = 0.15.sp,
                                            color = if (isSorted) accentTone.ink else MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        if (isSorted) {
                                            Spacer(Modifier.width(4.dp))
                                            Icon(
                                                imageVector = if (sortAscending) NolaIcons.ChevronUp else NolaIcons.ChevronDown,
                                                contentDescription = null, tint = accentTone.accent, modifier = Modifier.size(15.dp),
                                            )
                                        }
                                    }
                                }
                            }
                            HorizontalDivider(thickness = 1.dp, color = dividerColor)
                            if (displayedRows.isEmpty()) {
                                Box(
                                    modifier = Modifier.width(colWidth * columns.size).padding(horizontal = hPad, vertical = 16.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(stringResource(R.string.chat_no_search_results), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            } else {
                                displayedRows.forEachIndexed { rowIndex, row ->
                                    Row(
                                        modifier = Modifier.background(if (rowIndex % 2 == 1) stripeBg else Color.Transparent),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        columns.forEachIndexed { colIndex, column ->
                                            val textAlign = when (column.align.lowercase(Locale.ROOT)) {
                                                "center" -> TextAlign.Center
                                                "right", "end" -> TextAlign.End
                                                else -> TextAlign.Start
                                            }
                                            Text(
                                                text = row.getOrNull(colIndex).asDisplayString(),
                                                style = if (compact) MaterialTheme.typography.bodySmall else MaterialTheme.typography.bodyMedium,
                                                color = MaterialTheme.colorScheme.onSurface,
                                                textAlign = textAlign,
                                                modifier = Modifier.width(colWidth).padding(horizontal = hPad, vertical = rowVPad),
                                            )
                                        }
                                    }
                                    if (rowIndex < displayedRows.lastIndex) {
                                        HorizontalDivider(thickness = 1.dp, color = dividerColor.copy(alpha = if (isDark) 0.35f else 0.45f))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

    }
}

@Composable
internal fun GenerativeUiChart(node: UiNodeSnapshot) {
    val chartType = node.richText("chartType").ifEmpty { node.richText("type") }.lowercase(Locale.ROOT).ifEmpty { "bar" }
    val title = node.richText("title")
    val unit = node.richText("unit")
    val showLegend = node.richFlag("showLegend", chartType == "pie" || chartType == "donut")
    val isDark = NolaColors.isDark
    val palette = if (isDark) chartPaletteDark else chartPaletteLight
    // Only slices need colours to tell them apart. Bars and lines are one series.
    val colorAt = { index: Int -> palette[if (chartType == "pie" || chartType == "donut") index % palette.size else 0] }

    val points = remember(node.props["series"], node.props["labels"], node.props["values"], isDark) {
        val fromSeries = (node.props["series"] as? JsonArray).orEmpty().mapIndexedNotNull { index, item ->
            val obj = item as? JsonObject ?: return@mapIndexedNotNull null
            val value = obj["value"].asFiniteDoubleOrNull() ?: return@mapIndexedNotNull null
            val label = obj.firstString("label").orEmpty().ifEmpty { "#${index + 1}" }
            ChartPoint(label, value, parseHexColorOrNull(obj.firstString("color")) ?: colorAt(index))
        }
        fromSeries.ifEmpty {
            val rawLabels = (node.props["labels"] as? JsonArray).orEmpty()
            (node.props["values"] as? JsonArray).orEmpty().mapIndexedNotNull { index, item ->
                val value = item.asFiniteDoubleOrNull() ?: return@mapIndexedNotNull null
                val label = (rawLabels.getOrNull(index) as? JsonPrimitive)?.contentOrNull.orEmpty().ifEmpty { "#${index + 1}" }
                ChartPoint(label, value, colorAt(index))
            }
        }
    }

    RichCard {
        Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (title.isNotBlank()) {
                Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
            }
            if (points.isNotEmpty()) {
                when (chartType) {
                    "line" -> LineChartBody(points, unit)
                    "pie" -> PieDonutChartBody(points, unit, isDonut = false)
                    "donut" -> PieDonutChartBody(points, unit, isDonut = true)
                    else -> BarChartBody(points, unit)
                }
                if (showLegend && chartType != "pie" && chartType != "donut") {
                    ChartLegend(points, unit, includePercent = false)
                }
            }
        }
    }
}

private fun DrawScope.drawChartGridLines(
    steps: Int, topY: Float, plotHeight: Float, startX: Float, endX: Float,
    gridColor: Color, solidLast: Boolean = false,
) {
    val dash = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx()), 0f)
    for (step in 0..steps) {
        val y = topY + plotHeight * (step / steps.toFloat())
        drawLine(
            color = gridColor,
            start = Offset(startX, y),
            end = Offset(endX, y),
            strokeWidth = 1.dp.toPx(),
            pathEffect = if (solidLast && step == steps) null else dash,
        )
    }
}

@Composable
private fun ChartAxisLabels(
    points: List<ChartPoint>,
    modifier: Modifier = Modifier,
    horizontalArrangement: Arrangement.Horizontal = Arrangement.SpaceBetween,
) {
    Row(modifier = modifier.fillMaxWidth(), horizontalArrangement = horizontalArrangement) {
        points.forEach { point ->
            Text(
                text = point.label,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@Composable
private fun BarChartBody(points: List<ChartPoint>, unit: String) {
    val isDark = NolaColors.isDark
    val maxVal = points.maxOfOrNull { it.value.coerceAtLeast(0.0) }?.takeIf { it > 0.0 } ?: 1.0
    val gridColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (isDark) 0.45f else 0.55f)
    val baselineColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (isDark) 0.65f else 0.78f)
    val barShape = RoundedCornerShape(topStart = 6.dp, topEnd = 6.dp)

    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(modifier = Modifier.fillMaxWidth().height(172.dp)) {
            Canvas(modifier = Modifier.fillMaxSize()) {
                val topInset = 22.dp.toPx()
                val plotHeight = (size.height - topInset).coerceAtLeast(1f)
                drawChartGridLines(steps = 3, topY = topInset, plotHeight = plotHeight, startX = 0f, endX = size.width, gridColor = gridColor)
                val baseY = size.height - 0.5.dp.toPx()
                drawLine(baselineColor, Offset(0f, baseY), Offset(size.width, baseY), strokeWidth = 1.dp.toPx())
            }
            Row(
                modifier = Modifier.fillMaxSize().padding(horizontal = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.Bottom,
            ) {
                points.forEach { point ->
                    val fraction = (point.value.coerceAtLeast(0.0) / maxVal).toFloat().coerceIn(0f, 1f)
                    val barFraction = fraction.coerceAtLeast(if (point.value > 0.0) 0.04f else 0f)
                    Column(
                        modifier = Modifier.weight(1f).fillMaxHeight(),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.Bottom,
                    ) {
                        Text(
                            text = formatChartValue(point.value, unit),
                            style = MaterialTheme.typography.labelSmall,
                            fontWeight = FontWeight.Medium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            textAlign = TextAlign.Center,
                        )
                        Spacer(Modifier.height(4.dp))
                        Box(modifier = Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.BottomCenter) {
                            Box(
                                modifier = Modifier.fillMaxWidth(0.72f).fillMaxHeight(barFraction).clip(barShape).background(
                                    Brush.verticalGradient(listOf(point.color, point.color.copy(alpha = if (isDark) 0.60f else 0.72f))),
                                ),
                            )
                        }
                    }
                }
            }
        }
        ChartAxisLabels(points, modifier = Modifier.padding(horizontal = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp))
    }
}

@Composable
private fun LineChartBody(points: List<ChartPoint>, unit: String) {
    val isDark = NolaColors.isDark
    val minVal = points.minOf { it.value }
    val maxVal = points.maxOf { it.value }
    val range = (maxVal - minVal).takeIf { it > 1e-9 } ?: 1.0
    val lineColor = points.first().color
    val gridColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (isDark) 0.45f else 0.55f)
    val surfaceColor = MaterialTheme.colorScheme.surface

    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(formatChartValue(maxVal, unit), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(formatChartValue(minVal, unit), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Canvas(modifier = Modifier.fillMaxWidth().height(160.dp)) {
            val padX = 12.dp.toPx()
            val padY = 12.dp.toPx()
            val chartWidth = (size.width - padX * 2f).coerceAtLeast(1f)
            val chartHeight = (size.height - padY * 2f).coerceAtLeast(1f)
            drawChartGridLines(steps = 3, topY = padY, plotHeight = chartHeight, startX = padX, endX = size.width - padX, gridColor = gridColor, solidLast = true)

            val coords = points.mapIndexed { index, point ->
                val x = if (points.size == 1) padX + chartWidth / 2f else padX + chartWidth * (index.toFloat() / (points.size - 1))
                val normalizedY = if (maxVal == minVal) 0.5f else ((point.value - minVal) / range).toFloat()
                Offset(x, padY + chartHeight * (1f - normalizedY))
            }

            if (coords.size >= 2) {
                val linePath = Path().apply {
                    moveTo(coords.first().x, coords.first().y)
                    for (i in 1 until coords.size) {
                        val prev = coords[i - 1]; val curr = coords[i]
                        val midX = (prev.x + curr.x) / 2f
                        cubicTo(midX, prev.y, midX, curr.y, curr.x, curr.y)
                    }
                }
                val fillPath = Path().apply {
                    addPath(linePath)
                    lineTo(coords.last().x, padY + chartHeight)
                    lineTo(coords.first().x, padY + chartHeight)
                    close()
                }
                drawPath(
                    path = fillPath,
                    brush = Brush.verticalGradient(
                        colors = listOf(lineColor.copy(alpha = if (isDark) 0.24f else 0.18f), lineColor.copy(alpha = if (isDark) 0.06f else 0.03f), Color.Transparent),
                        startY = padY, endY = padY + chartHeight,
                    ),
                )
                drawPath(linePath, lineColor, style = Stroke(width = 2.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
            }

            val outerRadius = 4.5.dp.toPx()
            val innerRadius = 2.dp.toPx()
            coords.forEachIndexed { index, center ->
                drawCircle(points[index].color, outerRadius, center)
                drawCircle(surfaceColor, innerRadius, center)
            }
        }
        ChartAxisLabels(points)
    }
}

@Composable
private fun PieDonutChartBody(points: List<ChartPoint>, unit: String, isDonut: Boolean) {
    val positivePoints = points.filter { it.value > 0.0 }
    val total = positivePoints.sumOf { it.value }.takeIf { it > 0.0 } ?: 1.0
    val surfaceColor = MaterialTheme.colorScheme.surface

    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(modifier = Modifier.size(164.dp), contentAlignment = Alignment.Center) {
            Canvas(modifier = Modifier.fillMaxSize()) {
                val diameter = size.minDimension
                val topLeft = Offset((size.width - diameter) / 2f, (size.height - diameter) / 2f)
                val arcSize = Size(diameter, diameter)
                val center = Offset(size.width / 2f, size.height / 2f)
                var startAngle = -90f
                positivePoints.forEach { point ->
                    val sweep = ((point.value / total) * 360.0).toFloat()
                    drawArc(point.color, startAngle, sweep, useCenter = true, topLeft = topLeft, size = arcSize)
                    startAngle += sweep
                }
                if (positivePoints.size > 1) {
                    val radius = diameter / 2f + 1.dp.toPx()
                    val stroke = 2.dp.toPx()
                    var angle = -90f
                    positivePoints.forEach { point ->
                        val rad = Math.toRadians(angle.toDouble())
                        drawLine(surfaceColor, center, Offset(center.x + (radius * cos(rad)).toFloat(), center.y + (radius * sin(rad)).toFloat()), stroke)
                        angle += ((point.value / total) * 360.0).toFloat()
                    }
                }
                if (isDonut) drawCircle(surfaceColor, diameter * 0.31f, center)
            }
            if (isDonut) {
                Text(
                    text = formatChartValue(positivePoints.sumOf { it.value }, unit),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        ChartLegend(points, unit, includePercent = true)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChartLegend(points: List<ChartPoint>, unit: String, includePercent: Boolean) {
    val total = points.filter { it.value > 0.0 }.sumOf { it.value }.takeIf { it > 0.0 } ?: 1.0
    FlowRow(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        points.forEach { point ->
            val pct = if (includePercent && point.value > 0.0) " (${((point.value / total) * 100.0).roundToInt()}%)" else ""
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(modifier = Modifier.size(10.dp).clip(CircleShape).background(point.color))
                Text("${point.label}: ${formatChartValue(point.value, unit)}$pct", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
internal fun GenerativeUiMetric(node: UiNodeSnapshot) {
    val label = node.richText("label").ifEmpty { node.richText("title") }
    val value = node.props["value"].asDisplayString()
    val unit = node.richText("unit")
    val delta = node.richText("delta")
    val trend = node.richText("trend").lowercase(Locale.ROOT)
    val caption = node.richText("caption")
    val trendTone = resolveSemanticTone(when (trend) { "up" -> "success"; "down" -> "danger"; else -> "neutral" })
    val trendPrefix = when (trend) { "up" -> "↑ "; "down" -> "↓ "; else -> "" }

    RichCard {
        Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (label.isNotBlank()) {
                Text(label, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium, letterSpacing = 0.2.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(value, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                if (unit.isNotBlank()) {
                    Text(unit, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            // The change has a line of its own, so it also fits when two stand side by side.
            if (delta.isNotBlank() || caption.isNotBlank()) Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                if (delta.isNotBlank()) TonePill("$trendPrefix$delta", trendTone, horizontalPadding = 8.dp, verticalPadding = 3.dp)
                if (caption.isNotBlank()) Text(caption, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
internal fun GenerativeUiBadge(node: UiNodeSnapshot) {
    val tone = node.richText("tone").lowercase(Locale.ROOT).ifEmpty { "neutral" }
    TonePill(node.richText("text"), resolveSemanticTone(tone), letterSpacing = true)
}

@Composable
internal fun GenerativeUiProgress(node: UiNodeSnapshot) {
    val value = node.richNumber("value", 0.0)
    val max = node.richNumber("max", 100.0)
    val label = node.richText("label")
    val showPercent = node.richFlag("showPercent", true)
    val tonePalette = resolveSemanticTone(node.richText("tone").lowercase(Locale.ROOT).ifEmpty { "accent" })
    val targetFraction = if (max > 0.0 && value.isFinite() && max.isFinite()) (value / max).toFloat().coerceIn(0f, 1f) else 0f
    val animatedFraction by animateFloatAsState(targetFraction, tween(350), label = "generative_ui_progress")
    val trackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = if (NolaColors.isDark) 0.10f else 0.08f)

    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(7.dp)) {
        if (label.isNotBlank() || showPercent) {
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                if (label.isNotBlank()) {
                    Text(label, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
                } else Spacer(Modifier.weight(1f))
                if (showPercent) {
                    Text("${(targetFraction * 100f).roundToInt()}%", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, color = tonePalette.ink)
                }
            }
        }
        Box(modifier = Modifier.fillMaxWidth().height(7.dp).clip(CircleShape).background(trackColor)) {
            Box(
                modifier = Modifier.fillMaxHeight().fillMaxWidth(animatedFraction).clip(CircleShape)
                    .background(Brush.horizontalGradient(listOf(tonePalette.gradientStart, tonePalette.gradientEnd))),
            )
        }
    }
}

@Composable
internal fun GenerativeUiAccordion(node: UiNodeSnapshot, content: @Composable () -> Unit) {
    val title = node.richText("title")
    val subtitle = node.richText("subtitle")
    val defaultExpanded = node.richFlag("defaultExpanded", false)
    // Preserve expanded state across streaming revisions (Anti Snap-back).
    var expanded by remember(node.instance_id) { mutableStateOf(defaultExpanded) }
    val chevronRotation by animateFloatAsState(if (expanded) 180f else 0f, tween(220), label = "generative_ui_accordion_chevron")
    val headerBg = if (expanded) MaterialTheme.colorScheme.surfaceContainerLow.copy(alpha = 0.72f) else Color.Transparent

    RichCard {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier.fillMaxWidth().background(headerBg).clickable { expanded = !expanded }.padding(horizontal = 16.dp, vertical = 13.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                    if (subtitle.isNotBlank()) {
                        Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                Icon(NolaIcons.ChevronDown, null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp).rotate(chevronRotation))
            }
            AnimatedVisibility(visible = expanded) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    HorizontalDivider(thickness = 1.dp, color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (NolaColors.isDark) 0.50f else 0.60f))
                    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { content() }
                }
            }
        }
    }
}

@Composable
internal fun GenerativeUiCallout(node: UiNodeSnapshot) {
    val title = node.richText("title")
    val text = node.richText("text")
    val tone = node.richText("tone").lowercase(Locale.ROOT).ifEmpty { "info" }
    val tonePalette = resolveSemanticTone(tone)
    val icon = when (tone) {
        "success" -> NolaIcons.CheckCircle
        "warning" -> NolaIcons.Warning
        "danger", "error" -> NolaIcons.Error
        else -> NolaIcons.Info
    }

    RichCard(color = tonePalette.fill, border = BorderStroke(1.dp, tonePalette.border)) {
        Row(
            modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Min).padding(12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Box(modifier = Modifier.width(3.dp).fillMaxHeight().clip(CircleShape).background(tonePalette.accent))
            Icon(icon, null, tint = tonePalette.accent, modifier = Modifier.padding(top = 1.dp).size(19.dp))
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (title.isNotBlank()) {
                    Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                }
                if (text.isNotBlank()) {
                    Text(inlineMarkdown(text), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}
