package com.nola.ui.generative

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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Warning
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
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nola.R
import com.nola.data.local.UiNodeSnapshot
import com.nola.ui.components.NolaColors
import kotlinx.serialization.json.*
import java.util.Locale
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlin.math.sin

private data class TableColumnSpec(
    val key: String,
    val label: String,
    val align: String,
    val sortable: Boolean,
)

private data class ChartPoint(
    val label: String,
    val value: Double,
    val color: Color,
)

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
    Color(0xFF4F6BED), // Indigo Slate
    Color(0xFF2A9D8F), // Sage Teal
    Color(0xFFD98A2B), // Warm Amber
    Color(0xFF8B6CE0), // Dusty Plum
    Color(0xFFD4666A), // Terracotta Rose
    Color(0xFF64748B), // Cool Steel
)

private val chartPaletteDark = listOf(
    Color(0xFF7C9BFF), // Soft Periwinkle
    Color(0xFF5CCBB8), // Soft Mint Teal
    Color(0xFFEDB361), // Soft Honey Amber
    Color(0xFFB296FF), // Soft Lavender
    Color(0xFFEE8C90), // Soft Coral Rose
    Color(0xFF94A3B8), // Soft Slate
)

private fun JsonElement?.asDisplayString(): String = when (this) {
    null, is JsonNull -> ""
    is JsonPrimitive -> contentOrNull.orEmpty()
    else -> toString()
}

private fun JsonElement?.asFiniteDoubleOrNull(): Double? {
    val primitive = this as? JsonPrimitive ?: return null
    val parsed = primitive.doubleOrNull ?: primitive.contentOrNull?.trim()?.toDoubleOrNull()
    return parsed?.takeIf { it.isFinite() }
}

private fun UiNodeSnapshot.richText(name: String): String =
    (props[name] as? JsonPrimitive)?.contentOrNull.orEmpty()

private fun UiNodeSnapshot.richFlag(name: String, default: Boolean): Boolean =
    (props[name] as? JsonPrimitive)?.booleanOrNull ?: default

private fun UiNodeSnapshot.richNumber(name: String, default: Double): Double =
    props[name].asFiniteDoubleOrNull() ?: default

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
    val formatted = if (abs(value - value.roundToInt()) < 1e-6 && abs(value) < 1e12) {
        value.roundToInt().toString()
    } else if (abs(value) >= 100.0) {
        String.format(Locale.US, "%.1f", value)
    } else {
        String.format(Locale.US, "%.2f", value).trimEnd('0').trimEnd('.')
    }
    return if (unit.isEmpty()) formatted else "$formatted$unit"
}

@Composable
private fun resolveSemanticTone(tone: String): SemanticTonePalette {
    val isDark = NolaColors.isDark
    return when (tone.lowercase(Locale.ROOT)) {
        "accent", "info" -> if (isDark) {
            val accent = Color(0xFF7C9BFF) // Soft Periwinkle
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.13f),
                border = accent.copy(alpha = 0.28f),
                ink = Color(0xFFA6BCFF),
                gradientStart = Color(0xFF6482F5),
                gradientEnd = accent,
            )
        } else {
            val accent = Color(0xFF4F6BED) // Indigo Slate
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.085f),
                border = accent.copy(alpha = 0.24f),
                ink = Color(0xFF3950B8),
                gradientStart = accent,
                gradientEnd = Color(0xFF6B84F5),
            )
        }
        "success" -> if (isDark) {
            val accent = Color(0xFF5CCBB8) // Soft Mint Teal
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.13f),
                border = accent.copy(alpha = 0.28f),
                ink = Color(0xFF8BE0D1),
                gradientStart = Color(0xFF42B8A4),
                gradientEnd = accent,
            )
        } else {
            val accent = Color(0xFF2A9D8F) // Sage Teal
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.085f),
                border = accent.copy(alpha = 0.24f),
                ink = Color(0xFF1E7368),
                gradientStart = accent,
                gradientEnd = Color(0xFF45B7A8),
            )
        }
        "warning" -> if (isDark) {
            val accent = Color(0xFFEDB361) // Soft Honey Amber
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.13f),
                border = accent.copy(alpha = 0.28f),
                ink = Color(0xFFF5CC8E),
                gradientStart = Color(0xFFDC9E48),
                gradientEnd = accent,
            )
        } else {
            val accent = Color(0xFFD98A2B) // Warm Amber
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.09f),
                border = accent.copy(alpha = 0.26f),
                ink = Color(0xFF9A5C12),
                gradientStart = accent,
                gradientEnd = Color(0xFFE7A24C),
            )
        }
        "danger", "error" -> if (isDark) {
            val accent = Color(0xFFEE8C90) // Soft Coral Rose
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.13f),
                border = accent.copy(alpha = 0.28f),
                ink = Color(0xFFF6B0B3),
                gradientStart = Color(0xFFD97276),
                gradientEnd = accent,
            )
        } else {
            val accent = Color(0xFFD4666A) // Terracotta Rose
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.085f),
                border = accent.copy(alpha = 0.24f),
                ink = Color(0xFFA83E43),
                gradientStart = accent,
                gradientEnd = Color(0xFFE38387),
            )
        }
        else -> if (isDark) {
            val accent = Color(0xFF94A3B8) // Soft Slate
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.12f),
                border = accent.copy(alpha = 0.26f),
                ink = MaterialTheme.colorScheme.onSurfaceVariant,
                gradientStart = Color(0xFF6482F5),
                gradientEnd = Color(0xFF7C9BFF),
            )
        } else {
            val accent = Color(0xFF64748B) // Cool Steel
            SemanticTonePalette(
                accent = accent,
                fill = accent.copy(alpha = 0.08f),
                border = accent.copy(alpha = 0.22f),
                ink = MaterialTheme.colorScheme.onSurfaceVariant,
                gradientStart = Color(0xFF4F6BED),
                gradientEnd = Color(0xFF6B84F5),
            )
        }
    }
}

@Composable
private fun cardHairlineBorder(): BorderStroke {
    val alpha = if (NolaColors.isDark) 0.72f else 0.85f
    return BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = alpha))
}

@Composable
internal fun GenerativeUiTable(node: UiNodeSnapshot) {
    val tableSortable = node.richFlag("sortable", true)
    val searchable = node.richFlag("searchable", false)
    val compact = node.richFlag("compact", false)
    val caption = node.richText("caption")

    val columns = remember(node.props["columns"], tableSortable) {
        (node.props["columns"] as? JsonArray).orEmpty().mapIndexedNotNull { index, item ->
            when (item) {
                is JsonObject -> {
                    val key = (item["key"] as? JsonPrimitive)?.contentOrNull
                        ?: (item["label"] as? JsonPrimitive)?.contentOrNull
                        ?: index.toString()
                    val label = (item["label"] as? JsonPrimitive)?.contentOrNull ?: key
                    val align = (item["align"] as? JsonPrimitive)?.contentOrNull.orEmpty()
                    val colSortable = (item["sortable"] as? JsonPrimitive)?.booleanOrNull ?: true
                    TableColumnSpec(
                        key = key,
                        label = label,
                        align = align,
                        sortable = tableSortable && colSortable,
                    )
                }
                is JsonPrimitive -> {
                    val text = item.contentOrNull.orEmpty()
                    TableColumnSpec(
                        key = text.ifEmpty { index.toString() },
                        label = text,
                        align = "left",
                        sortable = tableSortable,
                    )
                }
                else -> null
            }
        }
    }

    val rawRows = remember(node.props["rows"], columns) {
        (node.props["rows"] as? JsonArray).orEmpty().map { rowElement ->
            when (rowElement) {
                is JsonObject -> columns.map { col -> rowElement[col.key] }
                is JsonArray -> columns.indices.map { idx -> rowElement.getOrNull(idx) }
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
        val filtered = if (needle.isEmpty()) {
            rawRows
        } else {
            rawRows.filter { row ->
                row.any { cell -> cell.asDisplayString().lowercase(Locale.ROOT).contains(needle) }
            }
        }
        if (activeSortIndex == null) {
            filtered
        } else {
            filtered.sortedWith { leftRow, rightRow ->
                val leftCell = leftRow.getOrNull(activeSortIndex)
                val rightCell = rightRow.getOrNull(activeSortIndex)
                val leftNum = leftCell.asFiniteDoubleOrNull()
                val rightNum = rightCell.asFiniteDoubleOrNull()
                val cmp = if (leftNum != null && rightNum != null) {
                    leftNum.compareTo(rightNum)
                } else {
                    leftCell.asDisplayString().lowercase(Locale.ROOT)
                        .compareTo(rightCell.asDisplayString().lowercase(Locale.ROOT))
                }
                if (sortAscending) cmp else -cmp
            }
        }
    }

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (searchable) {
            OutlinedTextField(
                value = searchQuery,
                onValueChange = { searchQuery = it },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                placeholder = { Text(stringResource(R.string.common_search)) },
                leadingIcon = {
                    Icon(
                        imageVector = Icons.Filled.Search,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                    )
                },
                trailingIcon = if (searchQuery.isNotEmpty()) {
                    {
                        IconButton(onClick = { searchQuery = "" }) {
                            Icon(
                                imageVector = Icons.Filled.Close,
                                contentDescription = stringResource(R.string.notifications_clear_search),
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                } else null,
            )
        }

        if (columns.isNotEmpty()) {
            val isDark = NolaColors.isDark
            val headerVerticalPadding = if (compact) 7.dp else 9.dp
            val rowVerticalPadding = if (compact) 8.dp else 11.dp
            val horizontalPadding = if (compact) 10.dp else 12.dp
            val minColWidth = if (compact) 104.dp else 128.dp
            val headerBg = MaterialTheme.colorScheme.surfaceContainerLow
            val stripeBg = MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDark) 0.035f else 0.022f)
            val dividerColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (isDark) 0.55f else 0.65f)
            val accentTone = resolveSemanticTone("accent")

            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
                color = MaterialTheme.colorScheme.surface,
                border = cardHairlineBorder(),
            ) {
                BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                    val colWidth = maxOf(minColWidth, maxWidth / columns.size)
                    val scrollState = rememberScrollState()
                    Box(modifier = Modifier.fillMaxWidth().horizontalScroll(scrollState)) {
                        Column {
                            Row(
                                modifier = Modifier.background(headerBg),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                columns.forEachIndexed { colIndex, column ->
                                    val isSorted = activeSortIndex == colIndex
                                    val arrangement = when (column.align.lowercase(Locale.ROOT)) {
                                        "center" -> Arrangement.Center
                                        "right", "end" -> Arrangement.End
                                        else -> Arrangement.Start
                                    }
                                    Row(
                                        modifier = Modifier
                                            .width(colWidth)
                                            .then(
                                                if (column.sortable) {
                                                    Modifier.clickable {
                                                        if (sortColumnIndex == colIndex) {
                                                            sortAscending = !sortAscending
                                                        } else {
                                                            sortColumnIndex = colIndex
                                                            sortAscending = true
                                                        }
                                                    }
                                                } else {
                                                    Modifier
                                                }
                                            )
                                            .padding(horizontal = horizontalPadding, vertical = headerVerticalPadding),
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
                                                imageVector = if (sortAscending) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown,
                                                contentDescription = null,
                                                tint = accentTone.accent,
                                                modifier = Modifier.size(15.dp),
                                            )
                                        }
                                    }
                                }
                            }
                            HorizontalDivider(thickness = 1.dp, color = dividerColor)
                            if (displayedRows.isEmpty()) {
                                Box(
                                    modifier = Modifier
                                        .width(colWidth * columns.size)
                                        .padding(horizontal = horizontalPadding, vertical = 16.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        text = stringResource(R.string.chat_no_search_results),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            } else {
                                displayedRows.forEachIndexed { rowIndex, row ->
                                    Row(
                                        modifier = Modifier.background(
                                            if (rowIndex % 2 == 1) stripeBg else Color.Transparent
                                        ),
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
                                                modifier = Modifier
                                                    .width(colWidth)
                                                    .padding(horizontal = horizontalPadding, vertical = rowVerticalPadding),
                                            )
                                        }
                                    }
                                    if (rowIndex < displayedRows.lastIndex) {
                                        HorizontalDivider(
                                            thickness = 1.dp,
                                            color = dividerColor.copy(alpha = if (isDark) 0.35f else 0.45f),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if (caption.isNotBlank()) {
            Text(
                text = caption,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GenerativeUiChart(node: UiNodeSnapshot) {
    val chartType = node.richText("chartType").ifEmpty { node.richText("type") }.lowercase(Locale.ROOT).ifEmpty { "bar" }
    val title = node.richText("title")
    val unit = node.richText("unit")
    val showLegend = node.richFlag("showLegend", chartType == "pie" || chartType == "donut")
    val isDark = NolaColors.isDark
    val palette = if (isDark) chartPaletteDark else chartPaletteLight

    val points = remember(node.props["series"], node.props["labels"], node.props["values"], isDark) {
        val fromSeries = (node.props["series"] as? JsonArray).orEmpty().mapIndexedNotNull { index, item ->
            val obj = item as? JsonObject ?: return@mapIndexedNotNull null
            val label = (obj["label"] as? JsonPrimitive)?.contentOrNull.orEmpty()
            val value = obj["value"].asFiniteDoubleOrNull() ?: return@mapIndexedNotNull null
            val explicitColor = parseHexColorOrNull((obj["color"] as? JsonPrimitive)?.contentOrNull)
            ChartPoint(
                label = label.ifEmpty { "#${index + 1}" },
                value = value,
                color = explicitColor ?: palette[index % palette.size],
            )
        }
        if (fromSeries.isNotEmpty()) {
            fromSeries
        } else {
            val rawLabels = (node.props["labels"] as? JsonArray).orEmpty()
            val rawValues = (node.props["values"] as? JsonArray).orEmpty()
            rawValues.mapIndexedNotNull { index, item ->
                val value = item.asFiniteDoubleOrNull() ?: return@mapIndexedNotNull null
                val label = (rawLabels.getOrNull(index) as? JsonPrimitive)?.contentOrNull.orEmpty()
                ChartPoint(
                    label = label.ifEmpty { "#${index + 1}" },
                    value = value,
                    color = palette[index % palette.size],
                )
            }
        }
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surface,
        border = cardHairlineBorder(),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (title.isNotBlank()) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            }

            if (points.isNotEmpty()) {
                when (chartType) {
                    "line" -> LineChartBody(points = points, unit = unit)
                    "pie" -> PieDonutChartBody(points = points, unit = unit, isDonut = false)
                    "donut" -> PieDonutChartBody(points = points, unit = unit, isDonut = true)
                    else -> BarChartBody(points = points, unit = unit)
                }

                if (showLegend && chartType != "pie" && chartType != "donut") {
                    ChartLegend(points = points, unit = unit, includePercent = false)
                }
            }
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

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(172.dp),
        ) {
            Canvas(modifier = Modifier.fillMaxSize()) {
                val topInset = 22.dp.toPx()
                val plotHeight = (size.height - topInset).coerceAtLeast(1f)
                val dashEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx()), 0f)
                for (step in 0..2) {
                    val y = topInset + plotHeight * (step / 3f)
                    drawLine(
                        color = gridColor,
                        start = Offset(0f, y),
                        end = Offset(size.width, y),
                        strokeWidth = 1.dp.toPx(),
                        pathEffect = dashEffect,
                    )
                }
                drawLine(
                    color = baselineColor,
                    start = Offset(0f, size.height - 0.5.dp.toPx()),
                    end = Offset(size.width, size.height - 0.5.dp.toPx()),
                    strokeWidth = 1.dp.toPx(),
                )
            }
            Row(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(horizontal = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.Bottom,
            ) {
                points.forEach { point ->
                    val fraction = (point.value.coerceAtLeast(0.0) / maxVal).toFloat().coerceIn(0f, 1f)
                    val barFraction = fraction.coerceAtLeast(if (point.value > 0.0) 0.04f else 0f)
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxHeight(),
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
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .weight(1f),
                            contentAlignment = Alignment.BottomCenter,
                        ) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth(0.72f)
                                    .fillMaxHeight(barFraction)
                                    .clip(barShape)
                                    .background(
                                        Brush.verticalGradient(
                                            colors = listOf(
                                                point.color,
                                                point.color.copy(alpha = if (isDark) 0.60f else 0.72f),
                                            ),
                                        ),
                                    ),
                            )
                        }
                    }
                }
            }
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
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

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = formatChartValue(maxVal, unit),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = formatChartValue(minVal, unit),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(160.dp),
        ) {
            val padX = 12.dp.toPx()
            val padY = 12.dp.toPx()
            val chartWidth = (size.width - padX * 2f).coerceAtLeast(1f)
            val chartHeight = (size.height - padY * 2f).coerceAtLeast(1f)
            val dashEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx()), 0f)

            for (step in 0..3) {
                val y = padY + chartHeight * (step / 3f)
                drawLine(
                    color = gridColor,
                    start = Offset(padX, y),
                    end = Offset(size.width - padX, y),
                    strokeWidth = 1.dp.toPx(),
                    pathEffect = if (step < 3) dashEffect else null,
                )
            }

            val coords = points.mapIndexed { index, point ->
                val x = if (points.size == 1) {
                    padX + chartWidth / 2f
                } else {
                    padX + chartWidth * (index.toFloat() / (points.size - 1).toFloat())
                }
                val normalizedY = if (maxVal == minVal) 0.5f else ((point.value - minVal) / range).toFloat()
                val y = padY + chartHeight * (1f - normalizedY)
                Offset(x, y)
            }

            if (coords.size >= 2) {
                val linePath = Path().apply {
                    moveTo(coords.first().x, coords.first().y)
                    for (i in 1 until coords.size) {
                        val prev = coords[i - 1]
                        val curr = coords[i]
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
                        colors = listOf(
                            lineColor.copy(alpha = if (isDark) 0.24f else 0.18f),
                            lineColor.copy(alpha = if (isDark) 0.06f else 0.03f),
                            Color.Transparent,
                        ),
                        startY = padY,
                        endY = padY + chartHeight,
                    ),
                )
                drawPath(
                    path = linePath,
                    color = lineColor,
                    style = Stroke(
                        width = 2.5.dp.toPx(),
                        cap = StrokeCap.Round,
                        join = StrokeJoin.Round,
                    ),
                )
            }

            val outerRadius = 4.5.dp.toPx()
            val innerRadius = 2.dp.toPx()
            coords.forEachIndexed { index, center ->
                val dotColor = points[index].color
                drawCircle(color = dotColor, radius = outerRadius, center = center)
                drawCircle(color = surfaceColor, radius = innerRadius, center = center)
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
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
}

@OptIn(ExperimentalLayoutApi::class)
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
        Box(
            modifier = Modifier.size(164.dp),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(modifier = Modifier.fillMaxSize()) {
                val diameter = size.minDimension
                val topLeft = Offset((size.width - diameter) / 2f, (size.height - diameter) / 2f)
                val arcSize = Size(diameter, diameter)
                val center = Offset(size.width / 2f, size.height / 2f)
                var startAngle = -90f
                positivePoints.forEach { point ->
                    val sweep = ((point.value / total) * 360.0).toFloat()
                    drawArc(
                        color = point.color,
                        startAngle = startAngle,
                        sweepAngle = sweep,
                        useCenter = true,
                        topLeft = topLeft,
                        size = arcSize,
                    )
                    startAngle += sweep
                }
                if (positivePoints.size > 1) {
                    val separatorRadius = diameter / 2f + 1.dp.toPx()
                    val separatorStroke = 2.dp.toPx()
                    var boundaryAngle = -90f
                    positivePoints.forEach { point ->
                        val radians = Math.toRadians(boundaryAngle.toDouble())
                        val edgePoint = Offset(
                            x = center.x + (separatorRadius * cos(radians)).toFloat(),
                            y = center.y + (separatorRadius * sin(radians)).toFloat(),
                        )
                        drawLine(
                            color = surfaceColor,
                            start = center,
                            end = edgePoint,
                            strokeWidth = separatorStroke,
                        )
                        boundaryAngle += ((point.value / total) * 360.0).toFloat()
                    }
                }
                if (isDonut) {
                    drawCircle(
                        color = surfaceColor,
                        radius = diameter * 0.31f,
                        center = center,
                    )
                }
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
        ChartLegend(points = points, unit = unit, includePercent = true)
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
            val pct = if (includePercent && point.value > 0.0) {
                " (${((point.value / total) * 100.0).roundToInt()}%)"
            } else {
                ""
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(10.dp)
                        .clip(CircleShape)
                        .background(point.color),
                )
                Text(
                    text = "${point.label}: ${formatChartValue(point.value, unit)}$pct",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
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

    val trendTone = resolveSemanticTone(
        when (trend) {
            "up" -> "success"
            "down" -> "danger"
            else -> "neutral"
        }
    )
    val trendPrefix = when (trend) {
        "up" -> "↑ "
        "down" -> "↓ "
        else -> ""
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surface,
        border = cardHairlineBorder(),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (label.isNotBlank()) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    letterSpacing = 0.2.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = value,
                    style = MaterialTheme.typography.headlineMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                if (unit.isNotBlank()) {
                    Text(
                        text = unit,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.Medium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (delta.isNotBlank()) {
                    Surface(
                        shape = CircleShape,
                        color = trendTone.fill,
                        border = BorderStroke(1.dp, trendTone.border),
                    ) {
                        Text(
                            text = "$trendPrefix$delta",
                            style = MaterialTheme.typography.labelSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = trendTone.ink,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        )
                    }
                }
            }
            if (caption.isNotBlank()) {
                Text(
                    text = caption,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
internal fun GenerativeUiBadge(node: UiNodeSnapshot) {
    val text = node.richText("text")
    val tone = node.richText("tone").lowercase(Locale.ROOT).ifEmpty { "neutral" }
    val tonePalette = resolveSemanticTone(tone)

    Surface(
        shape = CircleShape,
        color = tonePalette.fill,
        border = BorderStroke(1.dp, tonePalette.border),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.15.sp,
            color = tonePalette.ink,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 3.5.dp),
        )
    }
}

@Composable
internal fun GenerativeUiProgress(node: UiNodeSnapshot) {
    val value = node.richNumber("value", 0.0)
    val max = node.richNumber("max", 100.0)
    val label = node.richText("label")
    val showPercent = node.richFlag("showPercent", true)
    val tone = node.richText("tone").lowercase(Locale.ROOT).ifEmpty { "accent" }

    val targetFraction = if (max > 0.0 && value.isFinite() && max.isFinite()) {
        (value / max).toFloat().coerceIn(0f, 1f)
    } else {
        0f
    }
    val animatedFraction by animateFloatAsState(
        targetValue = targetFraction,
        animationSpec = tween(durationMillis = 350),
        label = "generative_ui_progress",
    )
    val tonePalette = resolveSemanticTone(tone)
    val trackColor = MaterialTheme.colorScheme.onSurface.copy(alpha = if (NolaColors.isDark) 0.10f else 0.08f)

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        if (label.isNotBlank() || showPercent) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (label.isNotBlank()) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.Medium,
                        color = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Spacer(Modifier.weight(1f))
                }
                if (showPercent) {
                    Text(
                        text = "${(targetFraction * 100f).roundToInt()}%",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = tonePalette.ink,
                    )
                }
            }
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(7.dp)
                .clip(CircleShape)
                .background(trackColor),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxHeight()
                    .fillMaxWidth(animatedFraction)
                    .clip(CircleShape)
                    .background(
                        Brush.horizontalGradient(
                            colors = listOf(tonePalette.gradientStart, tonePalette.gradientEnd),
                        ),
                    ),
            )
        }
    }
}

@Composable
internal fun GenerativeUiAccordion(
    node: UiNodeSnapshot,
    content: @Composable () -> Unit,
) {
    val title = node.richText("title")
    val subtitle = node.richText("subtitle")
    val defaultExpanded = node.richFlag("defaultExpanded", false)
    // Preserve expanded state across streaming revisions (Anti Snap-back).
    var expanded by remember(node.instance_id) { mutableStateOf(defaultExpanded) }
    val chevronRotation by animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = tween(durationMillis = 220),
        label = "generative_ui_accordion_chevron",
    )
    val headerBg = if (expanded) {
        MaterialTheme.colorScheme.surfaceContainerLow.copy(alpha = 0.72f)
    } else {
        Color.Transparent
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surface,
        border = cardHairlineBorder(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(headerBg)
                    .clickable { expanded = !expanded }
                    .padding(horizontal = 16.dp, vertical = 13.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    if (subtitle.isNotBlank()) {
                        Text(
                            text = subtitle,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                Icon(
                    imageVector = Icons.Filled.KeyboardArrowDown,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(20.dp).rotate(chevronRotation),
                )
            }
            AnimatedVisibility(visible = expanded) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    HorizontalDivider(
                        thickness = 1.dp,
                        color = MaterialTheme.colorScheme.outlineVariant.copy(
                            alpha = if (NolaColors.isDark) 0.50f else 0.60f,
                        ),
                    )
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        content()
                    }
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
        "success" -> Icons.Filled.CheckCircle
        "warning" -> Icons.Filled.Warning
        "danger", "error" -> Icons.Filled.Error
        else -> Icons.Filled.Info
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = tonePalette.fill,
        border = BorderStroke(1.dp, tonePalette.border),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(IntrinsicSize.Min)
                .padding(horizontal = 12.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .fillMaxHeight()
                    .clip(CircleShape)
                    .background(tonePalette.accent),
            )
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tonePalette.accent,
                modifier = Modifier
                    .padding(top = 1.dp)
                    .size(19.dp),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (title.isNotBlank()) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
                if (text.isNotBlank()) {
                    Text(
                        text = text,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}
