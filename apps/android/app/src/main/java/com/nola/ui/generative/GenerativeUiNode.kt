package com.nola.ui.generative

import androidx.compose.ui.res.stringResource
import com.nola.R

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.material3.TabRowDefaults.tabIndicatorOffset
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import com.nola.data.local.*
import kotlinx.serialization.json.*

private val GENERATIVE_UI_CONTAINER_COMPONENTS = setOf("Card", "Row", "Column", "List")
private const val MAX_REVEALED_GENERATIVE_NODES = 256
private val revealedGenerativeNodes = object : LinkedHashMap<String, Boolean>(64, 0.75f, true) {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Boolean>?): Boolean =
        size > MAX_REVEALED_GENERATIVE_NODES
}

/** All props/slots are resolved by Core. This component has no protocol runtime. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GenerativeUiNode(
    id: String,
    snapshot: UiSnapshot,
    enabled: Boolean,
    value: (String, String, JsonElement?) -> JsonElement?,
    edit: (String, String, JsonElement) -> Unit,
    dispatch: (UiActionRef) -> Unit,
    present: (String) -> Unit,
    depth: Int = 0,
    presentationOnly: Boolean = false,
    composition: (String, Boolean) -> Unit = { _, _ -> },
    actionsEnabled: Boolean = enabled,
) {
    if (depth > 32) return
    val node = snapshot.nodes[id] ?: return
    val interactive = !presentationOnly && enabled && snapshot.phase == UiSurfacePhase.Ready && !node.flag("disabled", false)
    val editable = interactive && node.bindings.containsKey("value")
    val current = value(id, "value", node.props["value"])
    val label = node.text("label").ifEmpty { node.text("ariaLabel") }
    val child: @Composable (String) -> Unit = { childId ->
        key(childId) { GenerativeUiNode(childId, snapshot, enabled, value, edit, dispatch, present, depth + 1, presentationOnly, composition, actionsEnabled) }
    }
    val slot: @Composable (String) -> Unit = { name -> node.slots[name].orEmpty().forEach { child(it) } }
    val labelSlot: @Composable (String) -> Unit = { name ->
        node.slots[name].orEmpty().forEach { childId -> key(childId) {
            GenerativeUiNode(childId, snapshot, false, value, edit, {}, {}, depth + 1, true)
        } }
    }
    val revealKey = "${snapshot.identity.surface_id}:$id"
    val shouldAnimateReveal = remember(revealKey, presentationOnly, node.component) {
        if (presentationOnly || node.component in GENERATIVE_UI_CONTAINER_COMPONENTS) {
            false
        } else {
            synchronized(revealedGenerativeNodes) {
                if (revealedGenerativeNodes.containsKey(revealKey)) {
                    false
                } else {
                    revealedGenerativeNodes[revealKey] = true
                    true
                }
            }
        }
    }
    val nodeModifier = if (shouldAnimateReveal) {
        val revealProgress = remember(revealKey) { Animatable(0f) }
        LaunchedEffect(revealKey) {
            if (revealProgress.value < 1f) {
                revealProgress.animateTo(
                    targetValue = 1f,
                    animationSpec = tween(
                        durationMillis = 380,
                        easing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f),
                    ),
                )
            }
        }
        if (revealProgress.value < 1f) {
            val revealOffsetPx = with(LocalDensity.current) { 5.dp.toPx() }
            Modifier.graphicsLayer {
                val t = revealProgress.value
                alpha = 0.08f + 0.92f * t
                translationY = revealOffsetPx * (1f - t)
            }
        } else {
            Modifier
        }
    } else {
        Modifier
    }
    Column(modifier = nodeModifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        when (node.component) {
            "Text" -> {
                val variant = node.text("variant")
                val fontWeight = when (node.text("weight").lowercase()) {
                    "bold" -> FontWeight.Bold
                    "semibold", "semi-bold" -> FontWeight.SemiBold
                    "medium" -> FontWeight.Medium
                    "normal", "regular" -> FontWeight.Normal
                    else -> null
                }
                val textStyle = when (variant) {
                    "h1" -> MaterialTheme.typography.headlineLarge
                    "h2" -> MaterialTheme.typography.headlineMedium
                    "title" -> MaterialTheme.typography.titleLarge
                    "heading", "h3" -> MaterialTheme.typography.titleMedium
                    "subtitle" -> MaterialTheme.typography.titleSmall
                    "h4", "h5", "h6" -> MaterialTheme.typography.titleSmall
                    "caption" -> MaterialTheme.typography.bodySmall
                    else -> MaterialTheme.typography.bodyLarge
                }
                val textColor = when (variant) {
                    "subtitle", "caption", "h6" -> MaterialTheme.colorScheme.onSurfaceVariant
                    else -> Color.Unspecified
                }
                val defaultWeight = when (variant) {
                    "title", "heading", "h3" -> FontWeight.SemiBold
                    else -> null
                }
                Text(
                    text = node.text("text"),
                    style = textStyle,
                    fontWeight = fontWeight ?: defaultWeight,
                    color = textColor,
                )
            }
            "Icon" -> GenerativeUiIcon(node.props["name"], node.text("ariaLabel"))
            "Row", "Column", "List" -> GenerativeUiLayout(node, snapshot, child)
            "Card" -> Surface(shape = MaterialTheme.shapes.medium,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
                Column(Modifier.fillMaxWidth().padding(16.dp)) { slot("child") }
            }
            "Divider" -> HorizontalDivider()
            "Button" -> if (presentationOnly) labelSlot("child") else {
                val actionable = interactive && actionsEnabled && node.actions["action"] != null && node.validation_errors.isEmpty()
                val clicked = { node.actions["action"]?.let(dispatch); Unit }
                val modifier = Modifier.heightIn(min = 48.dp)
                when (node.text("variant")) {
                    "primary" -> Button(
                        enabled = actionable,
                        onClick = clicked,
                        shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                        colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                        border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = actionable),
                        elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                        modifier = modifier,
                    ) { labelSlot("child") }
                    "borderless" -> TextButton(enabled = actionable, onClick = clicked, modifier = modifier) { labelSlot("child") }
                    else -> Button(
                        enabled = actionable,
                        onClick = clicked,
                        shape = com.nola.ui.components.NolaDialogTokens.optionShape,
                        colors = com.nola.ui.components.nolaOptionButtonColors(),
                        border = com.nola.ui.components.nolaOptionButtonBorder(),
                        elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                        modifier = modifier,
                    ) { labelSlot("child") }
                }
            }
            "TextField" -> {
                val variant = node.text("variant")
                val committed = (current as? JsonPrimitive)?.contentOrNull.orEmpty()
                // Preserve the editing text; Core owns value validation.
                var text by remember(id) { mutableStateOf(TextFieldValue(committed)) }
                LaunchedEffect(committed) {
                    if (text.composition == null && committed != text.text) {
                        text = TextFieldValue(committed, TextRange(text.selection.start.coerceAtMost(committed.length),
                            text.selection.end.coerceAtMost(committed.length)))
                    }
                }
                DisposableEffect(id) { onDispose { composition(id, false) } }
                OutlinedTextField(
                    value = text,
                    enabled = editable,
                    label = label.takeIf { it.isNotEmpty() }?.let { { Text(it) } },
                    placeholder = node.text("placeholder").takeIf { it.isNotEmpty() }?.let { { Text(it) } },
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                    singleLine = variant != "longText",
                    visualTransformation = if (variant == "obscured") PasswordVisualTransformation() else VisualTransformation.None,
                    keyboardOptions = KeyboardOptions(keyboardType = if (variant == "number") KeyboardType.Decimal else KeyboardType.Text),
                    onValueChange = { next ->
                        text = next
                        // v0.9.1 keeps numeric text fields as strings too.
                        composition(id, next.composition != null)
                        if (next.composition == null) edit(id, "value", JsonPrimitive(next.text))
                    })
            }
            "CheckBox" -> {
                val checked = (current as? JsonPrimitive)?.booleanOrNull ?: false
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .toggleable(
                            value = checked,
                            enabled = editable,
                            role = Role.Checkbox,
                            onValueChange = { edit(id, "value", JsonPrimitive(it)) },
                        ),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Checkbox(
                        checked = checked,
                        enabled = editable,
                        onCheckedChange = null,
                        colors = com.nola.ui.components.nolaCheckboxColors(),
                    )
                    Text(label, modifier = Modifier.padding(12.dp))
                }
            }
            "Slider" -> {
                val minimum = node.number("min", 0.0).toFloat()
                val maximum = node.number("max", 100.0).toFloat()
                if (minimum.isFinite() && maximum.isFinite() && minimum < maximum) {
                    val sliderValue = ((current as? JsonPrimitive)?.floatOrNull ?: minimum).coerceIn(minimum, maximum)
                    val formattedValue = if (sliderValue % 1f == 0f) sliderValue.toInt().toString() else "%.1f".format(sliderValue)
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (label.isNotEmpty()) {
                            Text(label, modifier = Modifier.weight(1f))
                        } else {
                            Spacer(Modifier.weight(1f))
                        }
                        Text(
                            formattedValue,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Slider(enabled = editable,
                        value = sliderValue,
                        onValueChange = { edit(id, "value", JsonPrimitive(it)) },
                        valueRange = minimum..maximum,
                        steps = (node.number("steps", 0.0).toInt() - 1).coerceIn(0, 10000),
                        modifier = Modifier.semantics { contentDescription = label })
                }
            }
            "ChoicePicker" -> {
                if (label.isNotEmpty()) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                val isMultiple = node.text("variant") == "multipleSelection"
                val isScalarBound = current is JsonPrimitive && current !is JsonNull
                val selected = when (current) {
                    is JsonArray -> current.toList()
                    is JsonPrimitive -> if (current.contentOrNull.isNullOrEmpty()) emptyList() else listOf(current)
                    else -> emptyList()
                }
                val isDark = com.nola.ui.components.NolaColors.isDark
                val accentColor = if (isDark) Color(0xFF7C9BFF) else Color(0xFF4F6BED)
                val accentSoft = accentColor.copy(alpha = if (isDark) 0.18f else 0.12f)
                val hairlineBorder = MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (isDark) 0.72f else 0.85f)

                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    (node.props["options"] as? JsonArray).orEmpty().forEachIndexed { index, option ->
                        val fields = option as? JsonObject
                        val optionValue = fields?.get("value") ?: (option as? JsonPrimitive)
                        val optionLabel = (fields?.get("label") as? JsonPrimitive)?.contentOrNull
                            ?: (optionValue as? JsonPrimitive)?.contentOrNull.orEmpty()
                        if (optionValue != null) key(index) {
                            val optionText = (optionValue as? JsonPrimitive)?.contentOrNull
                            val isSelected = selected.any { existing ->
                                existing == optionValue ||
                                    (optionText != null && (existing as? JsonPrimitive)?.contentOrNull == optionText)
                            }
                            FilterChip(
                                selected = isSelected,
                                enabled = editable,
                                onClick = {
                                    if (isMultiple) {
                                        val next = selected.toMutableList()
                                        val existingIdx = next.indexOfFirst { existing ->
                                            existing == optionValue ||
                                                (optionText != null && (existing as? JsonPrimitive)?.contentOrNull == optionText)
                                        }
                                        if (existingIdx >= 0) next.removeAt(existingIdx) else next.add(optionValue)
                                        edit(id, "value", JsonArray(next))
                                    } else {
                                        if (isScalarBound) {
                                            edit(id, "value", optionValue)
                                        } else {
                                            edit(id, "value", JsonArray(listOf(optionValue)))
                                        }
                                    }
                                },
                                label = {
                                    Text(
                                        text = optionLabel,
                                        style = MaterialTheme.typography.bodySmall,
                                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                                    )
                                },
                                shape = CircleShape,
                                colors = FilterChipDefaults.filterChipColors(
                                    containerColor = MaterialTheme.colorScheme.surface,
                                    labelColor = MaterialTheme.colorScheme.onSurface,
                                    selectedContainerColor = accentSoft,
                                    selectedLabelColor = accentColor,
                                    disabledContainerColor = MaterialTheme.colorScheme.surface.copy(alpha = 0.5f),
                                    disabledLabelColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.45f),
                                    disabledSelectedContainerColor = accentSoft.copy(alpha = 0.5f),
                                ),
                                border = FilterChipDefaults.filterChipBorder(
                                    enabled = editable,
                                    selected = isSelected,
                                    borderColor = hairlineBorder,
                                    selectedBorderColor = accentColor,
                                    borderWidth = 1.dp,
                                    selectedBorderWidth = 1.dp,
                                ),
                            )
                        }
                    }
                }
            }
            "DateTimeInput" -> GenerativeUiDateInput(label,
                (current as? JsonPrimitive)?.contentOrNull.orEmpty(),
                node.flag("enableDate", false), node.flag("enableTime", false), editable,
                min = node.text("min").ifBlank { null },
                max = node.text("max").ifBlank { null },
                changed = { edit(id, "value", JsonPrimitive(it)) })
            "Tabs" -> {
                val titles = (node.props["tab_titles"] as? JsonArray).orEmpty()
                var selected by remember(id) { mutableIntStateOf(0) }
                if (titles.isNotEmpty()) {
                    val selectedIndex = selected.coerceIn(titles.indices)
                    ScrollableTabRow(
                        selectedTabIndex = selectedIndex,
                        containerColor = MaterialTheme.colorScheme.surface,
                        contentColor = MaterialTheme.colorScheme.onSurface,
                        indicator = { tabPositions ->
                            if (selectedIndex in tabPositions.indices) {
                                TabRowDefaults.SecondaryIndicator(
                                    modifier = Modifier.tabIndicatorOffset(tabPositions[selectedIndex]),
                                    color = if (com.nola.ui.components.NolaColors.isDark) {
                                        MaterialTheme.colorScheme.onSurfaceVariant
                                    } else {
                                        MaterialTheme.colorScheme.primary
                                    },
                                )
                            }
                        },
                    ) {
                        titles.forEachIndexed { index, title ->
                            Tab(selected = selectedIndex == index, onClick = { selected = index },
                                text = { Text((title as? JsonPrimitive)?.contentOrNull.orEmpty()) })
                        }
                    }
                    slot("tab:$selectedIndex")
                }
            }
            "Modal" -> if (presentationOnly) labelSlot("trigger") else TextButton(
                enabled = interactive, onClick = { present(id) }, modifier = Modifier.heightIn(min = 48.dp)
            ) { labelSlot("trigger") }
            "Table" -> GenerativeUiTable(node)
            "Chart" -> GenerativeUiChart(node)
            "Metric" -> GenerativeUiMetric(node)
            "Badge" -> GenerativeUiBadge(node)
            "Progress" -> GenerativeUiProgress(node)
            "Accordion" -> GenerativeUiAccordion(node) { slot("child") }
            "Callout" -> GenerativeUiCallout(node)
            else -> Text(stringResource(R.string.ui_component_unavailable, node.component), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        node.validation_errors.forEach { message -> Text(message, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
    }
}

private fun UiNodeSnapshot.text(name: String): String = (props[name] as? JsonPrimitive)?.contentOrNull.orEmpty()
private fun UiNodeSnapshot.flag(name: String, default: Boolean): Boolean = (props[name] as? JsonPrimitive)?.booleanOrNull ?: default
private fun UiNodeSnapshot.number(name: String, default: Double): Double = (props[name] as? JsonPrimitive)?.doubleOrNull ?: default
