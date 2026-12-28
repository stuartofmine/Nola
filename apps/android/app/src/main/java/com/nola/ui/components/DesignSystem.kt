package com.nola.ui.components

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.mapSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import com.nola.R
import com.nola.ui.theme.NolaContinuousShape
import com.nola.ui.theme.nolaSurface

// Design Tokens — matching iOS DesignSystem.swift
val TextStyle.tabular: TextStyle get() = copy(fontFeatureSettings = "tnum")

internal val nolaAccentColors = linkedMapOf(
    "red" to Color(0xFFC63746), "orange" to Color(0xFFC05011), "yellow" to Color(0xFF997009),
    "green" to Color(0xFF178255), "teal" to Color(0xFF0F8080), "blue" to Color(0xFF2563EB),
    "purple" to Color(0xFF7144C6), "pink" to Color(0xFFBD357D),
)

/** Keep all tap targets intact and rows balanced as the editor changes width. */
@Composable
internal fun NolaAccentPicker(
    selected: String,
    enabled: Boolean,
    tag: String,
    label: @Composable (String) -> String,
    onSelect: (String) -> Unit,
) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val touch = 48.dp
        val count = nolaAccentColors.size
        val capacity = (maxWidth / touch).toInt().coerceIn(1, count)
        val columns = (capacity downTo 1).first { count % it == 0 }
        val rows = remember(columns) { nolaAccentColors.entries.chunked(columns) }
        Column(Modifier.fillMaxWidth().selectableGroup()) {
            for (row in rows) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    for ((id, color) in row) key(id) {
                        val name = label(id)
                        val active = selected == id
                        val interaction = remember { MutableInteractionSource() }
                        val progress by animateFloatAsState(
                            if (active) 1f else 0f, nolaTween(NolaMotion.controlState), label = "accent selection",
                        )
                        Box(
                            Modifier.size(touch).testTag("$tag.$id").clip(CircleShape)
                                .semantics { contentDescription = name }
                                .selectable(
                                    selected = active, enabled = enabled, role = Role.RadioButton,
                                    interactionSource = interaction, indication = null,
                                ) { if (!active) onSelect(id) },
                            contentAlignment = Alignment.Center,
                        ) {
                            Box(
                                Modifier.size(38.dp).nolaTactilePress(interaction)
                                    .border(2.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = progress), CircleShape)
                                    .padding(4.dp).background(color, CircleShape),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    Icons.Filled.Check, null, tint = if (color.luminance() > 0.3f) Color.Black else Color.White,
                                    modifier = Modifier.size(18.dp).graphicsLayer {
                                        alpha = progress
                                        scaleX = 0.8f + 0.2f * progress
                                        scaleY = scaleX
                                    },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

object NolaColors {
    val isDark: Boolean @Composable get() = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val chatBackground: Color @Composable get() = MaterialTheme.colorScheme.background
    val primary: Color @Composable get() = MaterialTheme.colorScheme.primary
    val primaryLight: Color @Composable get() = MaterialTheme.colorScheme.primaryContainer
    val accent: Color @Composable get() = MaterialTheme.colorScheme.primary
    val success: Color @Composable get() = if (isDark) Color(0xFF58C98A) else Color(0xFF166E43)
    val warning: Color @Composable get() = MaterialTheme.colorScheme.tertiary
    val danger: Color @Composable get() = MaterialTheme.colorScheme.error
    val info: Color @Composable get() = if (isDark) Color(0xFF6CA8FF) else Color(0xFF2563EB)

    val inkMutedLight = Color(0xFF565660)
    val inkMutedDark = Color(0xFFA8A8B4)
    val inkMuted: Color @Composable get() = if (isDark) inkMutedDark else inkMutedLight
    val bgLight = Color(0xFFF6F6F8)
    val bgDark = Color(0xFF000000)
    val chrome: Color @Composable get() = if (isDark) Color(0xFF1A1A1E) else Color(0xFFEFEFF2)
    val userBubble: Color @Composable get() = if (isDark) Color(0xFF2C2C2E) else Color(0xFFE8E8ED)
    val userBubbleBorder: Color @Composable get() = if (isDark) Color(0xFF3E3E44) else Color(0xFFE5E5EA)
    val userBubbleText: Color @Composable get() = if (isDark) Color(0xFFF5F5F7) else Color(0xFF18181B)
    val userBubbleMention: Color @Composable get() = if (isDark) Color(0xFF94C4FF) else Color(0xFF1D4ED8)
    val surfaceElevated: Color @Composable get() = MaterialTheme.colorScheme.surfaceContainerHigh
    val rowFill: Color @Composable get() = MaterialTheme.colorScheme.surfaceVariant
    val mutedFill: Color @Composable get() = MaterialTheme.colorScheme.surfaceContainer
    val borderLight: Color @Composable get() = MaterialTheme.colorScheme.outlineVariant
    val borderStrong: Color @Composable get() = MaterialTheme.colorScheme.outline

    val glassBrush: Brush @Composable get() = Brush.verticalGradient(listOf(glassStrongFill, glassFill))
    val glassFill: Color @Composable get() = if (isDark) Color(0xA81C1C20) else Color(0xB8FFFFFF)
    val glassStrongFill: Color @Composable get() = if (isDark) Color(0xC418181C) else Color(0xD4FFFFFF)
    val glassBorder: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.16f) else Color.Black.copy(alpha = 0.085f)
    val hairlineBorder: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.11f) else Color.Black.copy(alpha = 0.075f)
    val composerBorderUnfocused: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.15f) else Color.Black.copy(alpha = 0.09f)
    val composerBorderFocused: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.30f) else Color.Black.copy(alpha = 0.24f)
    val composerDisabledFill: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.10f) else MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f)
    val segmentTrack: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.055f) else MaterialTheme.colorScheme.surfaceContainer
    val segmentSelected: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.11f) else MaterialTheme.colorScheme.surface
    val navSelectionPill: Color @Composable get() = if (isDark) Color(0xFF2A2A2D) else Color(0xFFE8E8ED)
    val sideNavSelectionPill: Color @Composable get() = if (isDark) Color(0xFF2A2A2D) else Color(0xFFE8E8ED)
}

@JvmInline
value class NolaHaptics(private val view: View) {
    fun selection() { view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK) }
    fun send() { if (!view.performHapticFeedback(HapticFeedbackConstants.CONTEXT_CLICK)) primaryAction() }
    fun primaryAction() { view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY) }
    fun success() {
        view.performHapticFeedback(
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) HapticFeedbackConstants.CONFIRM
            else HapticFeedbackConstants.VIRTUAL_KEY
        )
    }
    fun warning() {
        view.performHapticFeedback(
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) HapticFeedbackConstants.REJECT
            else HapticFeedbackConstants.LONG_PRESS
        )
    }
}

@Composable
fun rememberNolaHaptics(): NolaHaptics {
    val view = LocalView.current
    return remember(view) { NolaHaptics(view) }
}

object NolaSpacing { val xs = 4.dp; val sm = 8.dp; val md = 12.dp; val lg = 16.dp; val mxl = 20.dp; val xl = 24.dp; val xxl = 32.dp }

object NolaRadius {
    val xs = 6.dp; val sm = 8.dp; val control = 10.dp; val md = 12.dp
    val panel = 16.dp; val lg = 16.dp; val xl = 20.dp; val card = 20.dp
    val message = 22.dp; val floating = 26.dp; val pill = 999.dp
}

object NolaSize {
    val iconSmall = 28.dp; val iconMedium = 32.dp; val iconLarge = 40.dp
    val rowCompact = 48.dp; val rowStandard = 56.dp
}

object NolaMotion {
    const val fast = 100; const val base = 180; const val slow = 220
    const val controlState = 160; const val disclosure = 180; const val reasoning = 220
    const val streamReveal = 120; const val messageEntrance = 190; const val maximumVisualBacklog = 320
    const val tactileControlScale = 0.94f; const val tactileRowScale = 0.98f; const val tactilePressedAlpha = 0.88f
    const val tactileSpringDamping = 0.72f; const val tactileSpringStiffness = 550f
    val reasoningEasing = CubicBezierEasing(0.25f, 0.1f, 0.25f, 1f)
    val emphasizedEasing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)
    val easing: Easing = emphasizedEasing
    val disclosureEasing = CubicBezierEasing(0.20f, 0.74f, 0.24f, 1f)
    val streamRevealEasing = CubicBezierEasing(0.16f, 0.76f, 0.22f, 1f)
}

internal fun resolveTactilePressTargets(
    pressed: Boolean,
    pressedScale: Float = NolaMotion.tactileControlScale,
    pressedAlpha: Float = NolaMotion.tactilePressedAlpha,
): Pair<Float, Float> = if (pressed) pressedScale to pressedAlpha else 1f to 1f

@Composable
fun Modifier.nolaTactilePress(
    interactionSource: MutableInteractionSource,
    pressedScale: Float = NolaMotion.tactileControlScale,
    pressedAlpha: Float = NolaMotion.tactilePressedAlpha,
): Modifier {
    val pressed by interactionSource.collectIsPressedAsState()
    val (targetScale, targetAlpha) = resolveTactilePressTargets(pressed, pressedScale, pressedAlpha)
    val spec = spring<Float>(NolaMotion.tactileSpringDamping, NolaMotion.tactileSpringStiffness)
    val scale by animateFloatAsState(targetScale, spec, label = "nola-tactile-press-scale")
    val alphaVal by animateFloatAsState(targetAlpha, spec, label = "nola-tactile-press-alpha")
    return graphicsLayer { scaleX = scale; scaleY = scale; alpha = alphaVal }
}

fun <T> nolaTween(durationMs: Int, easing: Easing = NolaMotion.easing): TweenSpec<T> = tween(durationMs, easing = easing)

internal fun <T> disclosureTween(reasoning: Boolean): TweenSpec<T> =
    if (reasoning) nolaTween(NolaMotion.reasoning, NolaMotion.reasoningEasing)
    else nolaTween(NolaMotion.disclosure, NolaMotion.disclosureEasing)

/** The same glyph rotates with the body instead of swapping at the first frame. */
@Composable
fun NolaDisclosureChevron(
    expanded: Boolean,
    modifier: Modifier = Modifier,
    contentDescription: String? = null,
    reasoning: Boolean = false,
) {
    val rotation by animateFloatAsState(if (expanded) 180f else 0f, disclosureTween(reasoning), label = "reply-disclosure-chevron")
    Icon(
        Icons.Filled.ExpandMore, contentDescription = contentDescription,
        modifier = modifier.graphicsLayer { rotationZ = rotation },
        tint = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

fun nolaDisclosureEnter(reasoning: Boolean = false): EnterTransition =
    fadeIn(disclosureTween(reasoning)) + expandVertically(disclosureTween(reasoning), expandFrom = Alignment.Top)

fun nolaDisclosureExit(reasoning: Boolean = false): ExitTransition =
    fadeOut(disclosureTween(reasoning)) + shrinkVertically(disclosureTween(reasoning), shrinkTowards = Alignment.Top)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NolaTopAppBar(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onBack: (() -> Unit)? = null,
    titleStyle: TextStyle? = null,
    windowInsets: WindowInsets = WindowInsets(0),
    actions: @Composable RowScope.() -> Unit = {},
) {
    TopAppBar(
        modifier = modifier,
        windowInsets = windowInsets,
        colors = TopAppBarDefaults.topAppBarColors(
            containerColor = MaterialTheme.colorScheme.background,
            titleContentColor = MaterialTheme.colorScheme.onBackground,
            navigationIconContentColor = MaterialTheme.colorScheme.primary,
            actionIconContentColor = MaterialTheme.colorScheme.primary,
        ),
        title = {
            Column {
                Text(title, style = titleStyle ?: MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (!subtitle.isNullOrBlank()) {
                    Text(subtitle, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        },
        navigationIcon = {
            if (onBack != null) {
                IconButton(onClick = onBack, modifier = Modifier.size(48.dp)) {
                    Icon(painterResource(R.drawable.nola_back), stringResource(R.string.common_back), modifier = Modifier.size(20.dp))
                }
            }
        },
        actions = actions,
    )
}

@Composable
fun nolaPageGutter(): Dp = if (LocalConfiguration.current.screenWidthDp < 360) 16.dp else 20.dp

@Composable
internal fun NolaRootPageTitle(title: String, modifier: Modifier = Modifier, actions: @Composable RowScope.() -> Unit = {}) {
    Row(modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(
            title, Modifier.weight(1f).semantics { heading() },
            style = MaterialTheme.typography.headlineSmall.copy(fontSize = 23.sp, lineHeight = 30.sp, fontWeight = FontWeight.SemiBold),
            color = MaterialTheme.colorScheme.onBackground,
        )
        actions()
    }
}

@Composable
fun NolaPage(
    modifier: Modifier = Modifier,
    scrollKey: Any? = null,
    topPadding: Dp = NolaSpacing.xl,
    savedScrollOffsets: MutableMap<String, Int>? = null,
    fillViewport: Boolean = false,
    content: @Composable ColumnScope.() -> Unit,
) {
    val keyName = scrollKey?.toString() ?: "nola-page-default"
    val savedOffsets = savedScrollOffsets ?: rememberSaveable(
        saver = mapSaver(save = { it.toMap() }, restore = { it.mapValues { (_, v) -> v as Int }.toMutableMap() })
    ) { mutableMapOf() }
    val scrollState = remember(keyName) { ScrollState(savedOffsets[keyName] ?: 0) }
    LaunchedEffect(keyName, scrollState) { snapshotFlow { scrollState.value }.collect { savedOffsets[keyName] = it } }
    DisposableEffect(keyName, scrollState) { onDispose { savedOffsets[keyName] = scrollState.value } }
    BoxWithConstraints(modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        val viewportHeight = maxHeight
        Column(
            modifier = Modifier
                .align(Alignment.TopCenter)
                .widthIn(max = 720.dp)
                .fillMaxWidth()
                .verticalScroll(scrollState)
                .let { if (fillViewport) it.heightIn(min = viewportHeight) else it }
                .displayCutoutPadding()
                .padding(horizontal = nolaPageGutter())
                .padding(top = topPadding, bottom = 20.dp),
            verticalArrangement = if (fillViewport) Arrangement.SpaceBetween else Arrangement.spacedBy(NolaSpacing.mxl),
            content = content,
        )
    }
}

@Composable
fun NolaPageHeader(
    icon: ImageVector? = null,
    title: String,
    subtitle: String? = null,
    modifier: Modifier = Modifier,
    compactTrailing: Boolean = false,
    trailing: @Composable (() -> Unit)? = null,
) {
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val stackAction = !compactTrailing && trailing != null && (maxWidth < 360.dp || LocalDensity.current.fontScale >= 1.5f)
        Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                if (icon != null) {
                    Box(
                        Modifier
                            .size(38.dp)
                            .nolaSurface(radius = 12.dp, border = NolaColors.hairlineBorder),
                        contentAlignment = Alignment.Center,
                    ) { Icon(icon, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface) }
                    Spacer(Modifier.width(NolaSpacing.md))
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
                    Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
                    if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (!stackAction) trailing?.invoke()
            }
            if (stackAction) Box(Modifier.align(Alignment.End)) { trailing?.invoke() }
        }
    }
}

@Composable
fun NolaCard(modifier: Modifier = Modifier, plain: Boolean = true, content: @Composable ColumnScope.() -> Unit) {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val cardBorder = if (isDark) Color.White.copy(alpha = 0.105f) else Color.Black.copy(alpha = 0.075f)
    Box(
        modifier = modifier
            .fillMaxWidth()
            .nolaSurface(radius = 20.dp, raised = !plain, border = cardBorder)
            .padding(16.dp),
    ) { Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.md), content = content) }
}

@Composable
fun NolaCardCompact(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val cardBorder = if (isDark) Color.White.copy(alpha = 0.105f) else Color.Black.copy(alpha = 0.075f)
    Box(
        modifier
            .fillMaxWidth()
            .nolaSurface(radius = 18.dp, border = cardBorder)
            .padding(14.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm), content = content)
    }
}

@Composable
fun NolaDivider(modifier: Modifier = Modifier) {
    HorizontalDivider(modifier.padding(vertical = NolaSpacing.md), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
}

@Composable
fun NolaBadge(text: String, icon: ImageVector? = null, tint: Color = MaterialTheme.colorScheme.primary, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(NolaRadius.pill))
            .background(tint.copy(alpha = 0.12f))
            .border(1.dp, tint.copy(alpha = 0.24f), RoundedCornerShape(NolaRadius.pill))
            .padding(horizontal = 9.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) { Icon(icon, null, Modifier.size(12.dp), tint = tint); Spacer(Modifier.width(4.dp)) }
        Text(text, style = MaterialTheme.typography.labelSmall.tabular, color = tint)
    }
}

@Composable
fun NolaIconBadge(
    icon: ImageVector,
    modifier: Modifier = Modifier,
    size: Dp = NolaSize.iconSmall,
    tint: Color = MaterialTheme.colorScheme.primary,
    backgroundTint: Color = tint.copy(alpha = 0.12f),
) {
    Box(modifier.size(size).clip(CircleShape).background(backgroundTint), contentAlignment = Alignment.Center) {
        Icon(icon, null, Modifier.size(size * 0.45f), tint = tint)
    }
}

@Composable
fun NolaSectionTitle(icon: ImageVector? = null, title: String, modifier: Modifier = Modifier, action: (@Composable () -> Unit)? = null) {
    Row(
        modifier.fillMaxWidth().padding(top = 6.dp, bottom = 2.dp, start = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(7.dp)
                .background(MaterialTheme.colorScheme.onSurfaceVariant, CircleShape),
        )
        Text(
            title,
            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f).semantics { heading() },
        )
        action?.invoke()
    }
}

@Composable
internal fun NolaSetupRow(
    icon: ImageVector, title: String, detail: String?, modifier: Modifier = Modifier,
    trailing: @Composable () -> Unit = {
        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    },
) {
    Row(
        modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).padding(NolaSpacing.lg),
        horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (LocalDensity.current.fontScale < 1.6f) {
            Box(
                Modifier.background(NolaColors.segmentTrack, RoundedCornerShape(NolaRadius.md)).padding(10.dp),
            ) { Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface) }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onSurface)
            if (!detail.isNullOrBlank()) {
                Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        trailing()
    }
}

@Composable
internal fun NolaEmptyAction(
    text: String, icon: androidx.compose.ui.graphics.painter.Painter, onClick: () -> Unit,
    modifier: Modifier = Modifier, enabled: Boolean = true,
) {
    val interaction = remember { MutableInteractionSource() }
    Button(
        onClick = onClick, enabled = enabled, interactionSource = interaction, shape = CircleShape,
        border = nolaPrimaryButtonBorder(enabled), colors = nolaPrimaryButtonColors(), elevation = nolaFlatButtonElevation(),
        modifier = modifier.heightIn(min = 48.dp).nolaTactilePress(interaction, NolaMotion.tactileRowScale),
    ) {
        Icon(icon, null, Modifier.size(18.dp))
        Spacer(Modifier.width(NolaSpacing.sm))
        Text(text, style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center)
    }
}

@Composable
fun NolaEmptyState(icon: ImageVector, title: String, message: String? = null, modifier: Modifier = Modifier, action: (@Composable () -> Unit)? = null) {
    Column(modifier.fillMaxWidth().padding(NolaSpacing.xxl), horizontalAlignment = Alignment.CenterHorizontally) {
        Icon(icon, null, Modifier.size(26.dp), tint = NolaColors.inkMuted)
        Spacer(Modifier.height(NolaSpacing.md))
        Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.widthIn(max = 520.dp))
        if (!message.isNullOrBlank()) {
            Spacer(Modifier.height(NolaSpacing.sm))
            Text(message, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.widthIn(max = 520.dp))
        }
        if (action != null) { Spacer(Modifier.height(NolaSpacing.lg)); action() }
    }
}

@Composable
fun NolaCompactEmptyState(icon: ImageVector, title: String, message: String? = null, modifier: Modifier = Modifier, action: (@Composable () -> Unit)? = null) {
    Column(modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.xl), horizontalAlignment = Alignment.CenterHorizontally) {
        Surface(shape = NolaContinuousShape(12.dp), color = MaterialTheme.colorScheme.primary.copy(alpha = 0.08f)) {
            Icon(icon, null, Modifier.padding(9.dp).size(20.dp), tint = MaterialTheme.colorScheme.primary)
        }
        Spacer(Modifier.height(NolaSpacing.sm))
        Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        if (!message.isNullOrBlank()) {
            Spacer(Modifier.height(NolaSpacing.xs))
            Text(message, style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (action != null) { Spacer(Modifier.height(NolaSpacing.md)); action() }
    }
}

@Composable
fun NolaStatCard(title: String, value: String, icon: ImageVector? = null, modifier: Modifier = Modifier, tint: Color = MaterialTheme.colorScheme.primary) {
    NolaCardCompact(modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (icon != null) { NolaIconBadge(icon, tint = tint, backgroundTint = tint.copy(alpha = 0.12f)); Spacer(Modifier.width(NolaSpacing.sm)) }
            Column {
                Text(value, style = MaterialTheme.typography.titleLarge.tabular, fontWeight = FontWeight.Bold, color = tint)
                Text(title, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
fun NolaHeroCard(
    icon: ImageVector,
    title: String,
    subtitle: String? = null,
    modifier: Modifier = Modifier,
    tint: Color = MaterialTheme.colorScheme.primary,
    metrics: List<Pair<String, String>> = emptyList(),
    content: @Composable (() -> Unit)? = null,
) {
    NolaCard(modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            NolaIconBadge(icon, size = NolaSize.iconMedium, tint = tint)
            Spacer(Modifier.width(NolaSpacing.sm))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
                Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        if (metrics.isNotEmpty()) {
            Spacer(Modifier.height(NolaSpacing.md))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                metrics.forEach { (label, value) -> NolaStatCard(label, value, modifier = Modifier.weight(1f), tint = tint) }
            }
        }
        content?.invoke()
    }
}

@Composable
fun NolaPrimaryButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    val interactionSource = remember { MutableInteractionSource() }
    Button(
        onClick = onClick, enabled = enabled, interactionSource = interactionSource, shape = CircleShape,
        border = nolaPrimaryButtonBorder(enabled), contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp),
        colors = nolaPrimaryButtonColors(), elevation = nolaFlatButtonElevation(),
        modifier = modifier.fillMaxWidth().nolaTactilePress(interactionSource, NolaMotion.tactileRowScale).heightIn(min = 48.dp),
    ) { Text(text, style = MaterialTheme.typography.labelLarge) }
}

// Liquid Obsidian & Porcelain Dialog / Popup / Button System
object NolaDialogTokens {
    val shape = RoundedCornerShape(20.dp)
    val buttonShape = RoundedCornerShape(12.dp)
    val optionShape = RoundedCornerShape(12.dp)
    val sheetShape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp)
    val containerColor: Color @Composable get() = MaterialTheme.colorScheme.surface
    val borderColor: Color @Composable get() = MaterialTheme.colorScheme.outlineVariant
    val optionContainerColor: Color @Composable get() = if (NolaColors.isDark) Color(0xFF2C2C2E) else Color(0xFFEFEFF2)
    val optionSelectedContainerColor: Color @Composable get() = if (NolaColors.isDark) Color(0xFF3A3A3D) else Color(0xFFE5E5EA)
    val optionBorderColor: Color @Composable get() = if (NolaColors.isDark) Color.White.copy(alpha = 0.12f) else Color.Black.copy(alpha = 0.08f)
    val primaryCtaContainerColor: Color @Composable get() = if (NolaColors.isDark) Color(0xFF2E2E32) else Color(0xFF18181B)
    val primaryCtaContentColor: Color @Composable get() = if (NolaColors.isDark) Color(0xFFF5F5F7) else Color(0xFFFFFFFF)
    val primaryCtaBorderColor: Color @Composable get() = if (NolaColors.isDark) Color.White.copy(alpha = 0.20f) else Color.Transparent
    val destructiveContainerColor: Color @Composable get() = MaterialTheme.colorScheme.error.copy(alpha = 0.14f)
    val destructiveContentColor: Color @Composable get() = MaterialTheme.colorScheme.error
    val destructiveBorderColor: Color @Composable get() = MaterialTheme.colorScheme.error.copy(alpha = 0.28f)
}

@Composable
fun nolaFlatButtonElevation() = ButtonDefaults.buttonElevation(0.dp, 0.dp, 0.dp, 0.dp, 0.dp)

@Composable
private fun buttonColors(t: NolaButtonVariantTokens): ButtonColors =
    ButtonDefaults.buttonColors(t.fill, t.foreground, t.disabledFill, t.disabledForeground)

@Composable fun nolaPrimaryButtonColors(): ButtonColors = buttonColors(NolaButtonTokens.palette(NolaColors.isDark).primary)
@Composable fun nolaOptionButtonColors(): ButtonColors = buttonColors(NolaButtonTokens.palette(NolaColors.isDark).secondary)
@Composable fun nolaDestructiveButtonColors(): ButtonColors = buttonColors(NolaButtonTokens.palette(NolaColors.isDark).destructive)

@Composable
fun nolaPrimaryButtonBorder(enabled: Boolean = true): BorderStroke? =
    if (NolaColors.isDark) NolaButtonTokens.palette(true).primary.let { BorderStroke(1.dp, if (enabled) it.border else it.disabledBorder) } else null

@Composable
fun nolaOptionButtonBorder(): BorderStroke = BorderStroke(1.dp, NolaButtonTokens.palette(NolaColors.isDark).secondary.border)

@Composable
fun nolaDestructiveButtonBorder(): BorderStroke = BorderStroke(1.dp, NolaButtonTokens.palette(NolaColors.isDark).destructive.border)

@Composable
fun nolaChoiceChipColors(): SelectableChipColors {
    val c = NolaButtonTokens.palette(NolaColors.isDark).choice
    return FilterChipDefaults.filterChipColors(
        containerColor = c.fill, labelColor = c.foreground, iconColor = c.foreground,
        selectedContainerColor = c.selectedFill, selectedLabelColor = c.selectedForeground,
        selectedLeadingIconColor = c.selectedForeground, selectedTrailingIconColor = c.selectedForeground,
    )
}

@Composable
fun nolaChoiceChipBorder(enabled: Boolean = true, selected: Boolean = false) = FilterChipDefaults.filterChipBorder(
    enabled = enabled, selected = selected, borderColor = NolaColors.glassBorder,
    selectedBorderColor = if (NolaColors.isDark) Color.White.copy(alpha = 0.24f) else MaterialTheme.colorScheme.outline.copy(alpha = 0.35f),
    borderWidth = 1.dp, selectedBorderWidth = 1.dp,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun nolaSegmentedButtonColors() = SegmentedButtonDefaults.colors(
    activeContainerColor = if (NolaColors.isDark) Color(0xFF2C2C2E) else MaterialTheme.colorScheme.primaryContainer,
    activeContentColor = if (NolaColors.isDark) Color(0xFFF5F5F7) else MaterialTheme.colorScheme.onPrimaryContainer,
    activeBorderColor = if (NolaColors.isDark) Color.White.copy(alpha = 0.20f) else MaterialTheme.colorScheme.outlineVariant,
    inactiveContainerColor = if (NolaColors.isDark) MaterialTheme.colorScheme.surfaceVariant else MaterialTheme.colorScheme.surface,
    inactiveContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
    inactiveBorderColor = MaterialTheme.colorScheme.outlineVariant,
)

@Composable
fun nolaCheckboxColors() = CheckboxDefaults.colors(
    checkedColor = if (NolaColors.isDark) Color(0xFF3A3A3D) else Color(0xFF18181B),
    checkmarkColor = if (NolaColors.isDark) Color(0xFFF5F5F7) else Color(0xFFFFFFFF),
    uncheckedColor = MaterialTheme.colorScheme.outline,
)

@Composable
fun nolaRadioButtonColors() = RadioButtonDefaults.colors(
    selectedColor = if (NolaColors.isDark) Color(0xFFE5E5EA) else Color(0xFF18181B),
    unselectedColor = MaterialTheme.colorScheme.outline,
)

@Composable
fun NolaAlertDialog(
    onDismissRequest: () -> Unit,
    confirmButton: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    dismissButton: (@Composable () -> Unit)? = null,
    icon: (@Composable () -> Unit)? = null,
    title: (@Composable () -> Unit)? = null,
    text: (@Composable () -> Unit)? = null,
) {
    AlertDialog(
        onDismissRequest = onDismissRequest, confirmButton = confirmButton,
        modifier = modifier.border(1.dp, NolaDialogTokens.borderColor, NolaDialogTokens.shape),
        dismissButton = dismissButton, icon = icon, title = title, text = text,
        shape = NolaDialogTokens.shape, containerColor = NolaDialogTokens.containerColor,
        titleContentColor = MaterialTheme.colorScheme.onSurface,
        textContentColor = MaterialTheme.colorScheme.onSurfaceVariant, tonalElevation = 0.dp,
    )
}
