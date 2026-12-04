package com.nola.ui.components

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.runtime.getValue
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.mapSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.foundation.layout.RowScope
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.Easing
import androidx.compose.animation.core.TweenSpec
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.core.tween
import com.nola.R
import com.nola.ui.theme.NolaContinuousShape
import com.nola.ui.theme.nolaSurface

// ============================================================
// Design Tokens — matching iOS DesignSystem.swift
// ============================================================

object NolaColors {
    val chatBackground: Color @Composable get() = MaterialTheme.colorScheme.background
    val primary: Color @Composable get() = MaterialTheme.colorScheme.primary
    val primaryLight: Color @Composable get() = MaterialTheme.colorScheme.primaryContainer
    val accent: Color @Composable get() = MaterialTheme.colorScheme.primary
    val success: Color @Composable get() = if (MaterialTheme.colorScheme.background.luminance() < 0.5f) Color(0xFF58C98A) else Color(0xFF166E43)
    val warning: Color @Composable get() = MaterialTheme.colorScheme.tertiary
    val danger: Color @Composable get() = MaterialTheme.colorScheme.error
    val info: Color @Composable get() = if (isDark) Color(0xFF6CA8FF) else Color(0xFF2563EB)

    val bgLight = Color(0xFFF6F6F8)
    val bgDark = Color(0xFF000000)
    val chrome: Color @Composable get() = if (isDark) Color(0xFF161618) else Color(0xFFEFEFF2)
    val userBubble: Color @Composable get() = if (isDark) Color(0xFF2C2C2E) else Color(0xFF18181B)
    val userBubbleBorder: Color @Composable get() = if (isDark) Color(0xFF3A3A3D) else Color(0xFF18181B)
    val userBubbleText: Color @Composable get() = if (isDark) Color(0xFFF5F5F7) else Color(0xFFFFFFFF)
    val userBubbleMention: Color @Composable get() = if (isDark) Color(0xFF6CA8FF) else Color(0xFF93C5FD)
    val surfaceElevated: Color @Composable get() = MaterialTheme.colorScheme.surfaceContainerHigh
    val rowFill: Color @Composable get() = MaterialTheme.colorScheme.surfaceVariant
    val mutedFill: Color @Composable get() = MaterialTheme.colorScheme.surfaceContainer

    val borderLight: Color @Composable get() = MaterialTheme.colorScheme.outlineVariant
    val borderStrong: Color @Composable get() = MaterialTheme.colorScheme.outline

    val isDark: Boolean @Composable get() = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val glassFill: Color @Composable get() = if (isDark) Color(0xC71C1C1E) else Color(0xCCFFFFFF)
    val glassStrongFill: Color @Composable get() = if (isDark) Color(0xE018181A) else Color(0xE6FFFFFF)
    val glassBorder: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.13f) else Color.Black.copy(alpha = 0.08f)
    val hairlineBorder: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.08f) else Color.Black.copy(alpha = 0.07f)
    val composerBorderUnfocused: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.13f) else Color.Black.copy(alpha = 0.08f)
    val composerBorderFocused: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.28f) else Color.Black.copy(alpha = 0.22f)
    val composerDisabledFill: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.10f) else MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f)
    val segmentTrack: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.055f) else MaterialTheme.colorScheme.surfaceContainer
    val segmentSelected: Color @Composable get() = if (isDark) Color.White.copy(alpha = 0.11f) else MaterialTheme.colorScheme.surface
    val navSelectionPill: Color @Composable get() = if (isDark) Color(0xFF2A2A2D) else Color(0xFFE8E8ED)
    val sideNavSelectionPill: Color @Composable get() = if (isDark) Color(0xFF2A2A2D) else Color(0xFFE8E8ED)
}

@JvmInline
value class NolaHaptics(private val view: View) {
    fun selection() {
        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
    }

    fun primaryAction() {
        view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
    }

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

object NolaSpacing {
    val xs = 4.dp
    val sm = 8.dp
    val md = 12.dp
    val lg = 16.dp
    val xl = 24.dp
    val xxl = 32.dp
}

object NolaRadius {
    val xs = 6.dp
    val sm = 8.dp
    val control = 10.dp
    val md = 12.dp
    val panel = 16.dp
    val lg = 16.dp
    val xl = 20.dp
    val card = 20.dp
    val message = 22.dp
    val floating = 26.dp
    val pill = 999.dp
}

object NolaSize {
    val iconSmall = 28.dp
    val iconMedium = 32.dp
    val iconLarge = 40.dp
    val rowCompact = 48.dp
    val rowStandard = 56.dp
}

object NolaMotion {
    const val fast = 100
    const val base = 180
    const val slow = 220
    const val controlState = 160
    const val disclosure = 180
    const val streamReveal = 120
    const val messageEntrance = 190
    const val maximumVisualBacklog = 320
    const val followInterval = 16
    const val followPasses = 12
    const val reducedMotionFollowInterval = 16
    const val reducedMotionFollowPasses = 2
    const val tactileControlScale = 0.94f
    const val tactileRowScale = 0.98f
    const val tactilePressedAlpha = 0.88f
    const val tactileReducedMotionAlpha = 0.92f
    const val tactileSpringDamping = 0.72f
    const val tactileSpringStiffness = 550f
    val emphasizedEasing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)
    val easing: Easing = emphasizedEasing
    val disclosureEasing = CubicBezierEasing(0.20f, 0.74f, 0.24f, 1f)
    val streamRevealEasing = CubicBezierEasing(0.16f, 0.76f, 0.22f, 1f)
}

internal fun resolveTactilePressTargets(
    pressed: Boolean,
    reduceMotion: Boolean,
    pressedScale: Float = NolaMotion.tactileControlScale,
    pressedAlpha: Float = NolaMotion.tactilePressedAlpha,
): Pair<Float, Float> {
    if (!pressed) return 1f to 1f
    val targetScale = if (reduceMotion) 1f else pressedScale
    val targetAlpha = if (reduceMotion) pressedAlpha.coerceAtLeast(NolaMotion.tactileReducedMotionAlpha) else pressedAlpha
    return targetScale to targetAlpha
}

@Composable
fun Modifier.nolaTactilePress(
    interactionSource: MutableInteractionSource,
    pressedScale: Float = NolaMotion.tactileControlScale,
    pressedAlpha: Float = NolaMotion.tactilePressedAlpha,
): Modifier {
    val pressed by interactionSource.collectIsPressedAsState()
    val reduceMotion = rememberReduceMotionEnabled()
    val (targetScale, targetAlpha) = resolveTactilePressTargets(
        pressed = pressed,
        reduceMotion = reduceMotion,
        pressedScale = pressedScale,
        pressedAlpha = pressedAlpha,
    )
    val scale by animateFloatAsState(
        targetValue = targetScale,
        animationSpec = if (reduceMotion) {
            snap()
        } else {
            spring(
                dampingRatio = NolaMotion.tactileSpringDamping,
                stiffness = NolaMotion.tactileSpringStiffness,
            )
        },
        label = "nola-tactile-press-scale",
    )
    val alphaVal by animateFloatAsState(
        targetValue = targetAlpha,
        animationSpec = if (reduceMotion) {
            nolaTween(NolaMotion.fast, reduceMotion = true)
        } else {
            spring(
                dampingRatio = NolaMotion.tactileSpringDamping,
                stiffness = NolaMotion.tactileSpringStiffness,
            )
        },
        label = "nola-tactile-press-alpha",
    )
    return this.graphicsLayer {
        scaleX = scale
        scaleY = scale
        alpha = alphaVal
    }
}

fun <T> nolaTween(
    durationMs: Int,
    reduceMotion: Boolean,
    easing: Easing = NolaMotion.easing,
): TweenSpec<T> = tween(
    durationMillis = if (reduceMotion) 0 else durationMs,
    easing = easing,
)

/** The same glyph rotates with the body instead of swapping at the first frame. */
@Composable
fun NolaDisclosureChevron(
    expanded: Boolean,
    reduceMotion: Boolean,
    modifier: Modifier = Modifier,
    contentDescription: String? = null,
) {
    val rotation by animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = nolaTween(NolaMotion.disclosure, reduceMotion, NolaMotion.disclosureEasing),
        label = "reply-disclosure-chevron",
    )
    Icon(Icons.Filled.ExpandMore, contentDescription = contentDescription,
        modifier = modifier.graphicsLayer { rotationZ = rotation },
        tint = MaterialTheme.colorScheme.onSurfaceVariant)
}

fun nolaDisclosureEnter(reduceMotion: Boolean): EnterTransition =
    fadeIn(nolaTween(NolaMotion.disclosure, reduceMotion, NolaMotion.disclosureEasing)) +
        expandVertically(
            animationSpec = nolaTween(NolaMotion.disclosure, reduceMotion, NolaMotion.disclosureEasing),
            expandFrom = Alignment.Top,
        )

fun nolaDisclosureExit(reduceMotion: Boolean): ExitTransition =
    fadeOut(nolaTween(NolaMotion.disclosure, reduceMotion, NolaMotion.disclosureEasing)) +
        shrinkVertically(
            animationSpec = nolaTween(NolaMotion.disclosure, reduceMotion, NolaMotion.disclosureEasing),
            shrinkTowards = Alignment.Top,
        )

// ============================================================
// Reusable Components — matching iOS equivalents
// ============================================================

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NolaTopAppBar(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onBack: (() -> Unit)? = null,
    titleStyle: TextStyle? = null,
    windowInsets: WindowInsets = WindowInsets(0),
    actions: @Composable RowScope.() -> Unit = {}
) {
    TopAppBar(
        modifier = modifier,
        windowInsets = windowInsets,
        colors = TopAppBarDefaults.topAppBarColors(
            containerColor = MaterialTheme.colorScheme.background,
            titleContentColor = MaterialTheme.colorScheme.onBackground,
            navigationIconContentColor = MaterialTheme.colorScheme.primary,
            actionIconContentColor = MaterialTheme.colorScheme.primary
        ),
        title = {
            Column {
                Text(
                    title,
                    style = titleStyle ?: MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                if (!subtitle.isNullOrBlank()) {
                    Text(
                        subtitle,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
        },
        navigationIcon = {
            if (onBack != null) {
                IconButton(onClick = onBack, modifier = Modifier.size(48.dp)) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.common_back))
                }
            }
        },
        actions = actions
    )
}

@Composable
fun nolaPageGutter(): Dp = if (LocalConfiguration.current.screenWidthDp < 360) 16.dp else 20.dp

@Composable
internal fun NolaRootPageTitle(
    title: String,
    modifier: Modifier = Modifier,
    actions: @Composable RowScope.() -> Unit = {},
) {
    Row(modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f).semantics { heading() },
            style = MaterialTheme.typography.headlineSmall.copy(fontSize = 26.sp, lineHeight = 32.sp, fontWeight = FontWeight.SemiBold),
            color = MaterialTheme.colorScheme.onBackground)
        actions()
    }
}

@Composable
fun NolaPage(
    modifier: Modifier = Modifier,
    scrollKey: Any? = null,
    topPadding: Dp = NolaSpacing.xl,
    savedScrollOffsets: MutableMap<String, Int>? = null,
    content: @Composable ColumnScope.() -> Unit
) {
    val background = MaterialTheme.colorScheme.background
    val keyName = scrollKey?.toString() ?: "nola-page-default"
    val savedOffsets = savedScrollOffsets ?: rememberSaveable(
        saver = mapSaver(
            save = { map -> map.toMap() },
            restore = { restored -> restored.mapValues { (_, v) -> v as Int }.toMutableMap() },
        )
    ) { mutableMapOf<String, Int>() }
    val scrollState = remember(keyName) {
        ScrollState(savedOffsets[keyName] ?: 0)
    }
    LaunchedEffect(keyName, scrollState) {
        snapshotFlow { scrollState.value }.collect { offset ->
            savedOffsets[keyName] = offset
        }
    }
    DisposableEffect(keyName, scrollState) {
        onDispose {
            savedOffsets[keyName] = scrollState.value
        }
    }
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(background)
    ) {
        Column(
            modifier = Modifier
                .align(Alignment.TopCenter)
                .widthIn(max = 840.dp)
                .fillMaxWidth()
                .verticalScroll(scrollState)
                .displayCutoutPadding()
                .padding(horizontal = nolaPageGutter())
                .padding(top = topPadding, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.xl),
            content = content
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
    trailing: @Composable (() -> Unit)? = null
) {
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val stackAction = !compactTrailing && trailing != null && (maxWidth < 360.dp || LocalDensity.current.fontScale >= 1.5f)
        Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (icon != null) {
                    Box(
                        modifier = Modifier
                            .size(46.dp)
                            .clip(NolaContinuousShape(NolaRadius.lg))
                            .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.12f)),
                        contentAlignment = Alignment.Center
                    ) {
                        Icon(icon, null, modifier = Modifier.size(20.dp), tint = MaterialTheme.colorScheme.primary)
                    }
                    Spacer(Modifier.width(NolaSpacing.md))
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                    if (subtitle != null) {
                        Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                if (!stackAction) trailing?.invoke()
            }
            if (stackAction) {
                Box(Modifier.align(Alignment.End)) { trailing?.invoke() }
            }
        }
    }
}

@Composable
fun NolaCard(
    modifier: Modifier = Modifier,
    plain: Boolean = true,
    content: @Composable ColumnScope.() -> Unit
) {
    Box(
        modifier = modifier
            .fillMaxWidth()
            .then(
                Modifier.nolaSurface(radius = NolaRadius.card, raised = !plain)
                    .padding(NolaSpacing.lg)
            )
    ) {
        Column(
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
            content = content
        )
    }
}

@Composable
fun NolaCardCompact(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit
) {
    Box(
        modifier = modifier
            .fillMaxWidth()
            .nolaSurface(radius = NolaRadius.card)
            .padding(NolaSpacing.md)
    ) {
        Column(
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
            content = content
        )
    }
}

@Composable
fun NolaDivider(modifier: Modifier = Modifier) {
    androidx.compose.material3.HorizontalDivider(
        modifier = modifier.padding(vertical = NolaSpacing.md),
        thickness = 0.5.dp,
        color = NolaColors.hairlineBorder
    )
}

@Composable
fun NolaBadge(
    text: String,
    icon: ImageVector? = null,
    tint: Color = MaterialTheme.colorScheme.primary,
    modifier: Modifier = Modifier
) {
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(NolaRadius.pill))
            .background(tint.copy(alpha = 0.12f))
            .border(1.dp, tint.copy(alpha = 0.24f), RoundedCornerShape(NolaRadius.pill))
            .padding(horizontal = 9.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(12.dp), tint = tint)
            Spacer(Modifier.width(4.dp))
        }
        Text(text, style = MaterialTheme.typography.labelSmall, color = tint)
    }
}

@Composable
fun NolaIconBadge(
    icon: ImageVector,
    modifier: Modifier = Modifier,
    size: Dp = NolaSize.iconSmall,
    tint: Color = MaterialTheme.colorScheme.primary,
    backgroundTint: Color = tint.copy(alpha = 0.12f)
) {
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(backgroundTint),
        contentAlignment = Alignment.Center
    ) {
        Icon(
            icon,
            null,
            modifier = Modifier.size(size * 0.45f),
            tint = tint
        )
    }
}

@Composable
fun NolaSectionTitle(
    icon: ImageVector? = null,
    title: String,
    modifier: Modifier = Modifier,
    action: (@Composable () -> Unit)? = null
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically
    ) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.width(NolaSpacing.sm))
        }
        Text(
            title.uppercase(),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.weight(1f).semantics { heading() }
        )
        action?.invoke()
    }
}

@Composable
fun NolaEmptyState(
    icon: ImageVector,
    title: String,
    message: String? = null,
    modifier: Modifier = Modifier,
    action: (@Composable () -> Unit)? = null
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(NolaSpacing.xxl),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Surface(
            shape = NolaContinuousShape(NolaRadius.lg),
            color = MaterialTheme.colorScheme.primary.copy(alpha = 0.08f)
        ) {
            Icon(
                icon,
                contentDescription = null,
                modifier = Modifier.padding(13.dp).size(24.dp),
                tint = MaterialTheme.colorScheme.primary.copy(alpha = 0.82f)
            )
        }
        Spacer(Modifier.height(NolaSpacing.md))
        Text(
            title,
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.widthIn(max = 520.dp)
        )
        if (!message.isNullOrBlank()) {
            Spacer(Modifier.height(NolaSpacing.xs))
            Text(
                message,
                style = MaterialTheme.typography.bodyMedium,
                textAlign = TextAlign.Center,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.widthIn(max = 520.dp)
            )
        }
        if (action != null) {
            Spacer(Modifier.height(NolaSpacing.md))
            action()
        }
    }
}

@Composable
fun NolaCompactEmptyState(
    icon: ImageVector,
    title: String,
    message: String? = null,
    modifier: Modifier = Modifier,
    action: (@Composable () -> Unit)? = null
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.xl),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Surface(
            shape = NolaContinuousShape(12.dp),
            color = MaterialTheme.colorScheme.primary.copy(alpha = 0.08f)
        ) {
            Icon(
                icon,
                contentDescription = null,
                modifier = Modifier.padding(9.dp).size(20.dp),
                tint = MaterialTheme.colorScheme.primary
            )
        }
        Spacer(Modifier.height(NolaSpacing.sm))
        Text(
            title,
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center
        )
        if (!message.isNullOrBlank()) {
            Spacer(Modifier.height(NolaSpacing.xs))
            Text(
                message,
                style = MaterialTheme.typography.bodySmall,
                textAlign = TextAlign.Center,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
        if (action != null) {
            Spacer(Modifier.height(NolaSpacing.md))
            action()
        }
    }
}

@Composable
fun NolaStatCard(
    title: String,
    value: String,
    icon: ImageVector? = null,
    modifier: Modifier = Modifier,
    tint: Color = MaterialTheme.colorScheme.primary
) {
    NolaCardCompact(modifier = modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (icon != null) {
                NolaIconBadge(icon = icon, tint = tint, backgroundTint = tint.copy(alpha = 0.12f))
                Spacer(Modifier.width(NolaSpacing.sm))
            }
            Column {
                Text(
                    value,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                    color = tint
                )
                Text(
                    title,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
        }
    }
}

@Composable
fun NolaChip(
    label: String,
    icon: ImageVector? = null,
    selected: Boolean = false,
    onClick: () -> Unit,
    modifier: Modifier = Modifier
) {
    val isDark = NolaColors.isDark
    val bg = when {
        selected && isDark -> Color.White.copy(alpha = 0.13f)
        selected -> MaterialTheme.colorScheme.surface
        isDark -> Color.White.copy(alpha = 0.045f)
        else -> MaterialTheme.colorScheme.surfaceVariant
    }
    val border = if (selected) NolaColors.composerBorderFocused else NolaColors.glassBorder
    val fg = if (selected) MaterialTheme.colorScheme.onSurface
             else MaterialTheme.colorScheme.onSurfaceVariant
    val shape = RoundedCornerShape(NolaRadius.pill)

    Row(
        modifier = modifier
            .clip(shape)
            .background(bg)
            .border(1.dp, border, shape)
            .clickable(role = androidx.compose.ui.semantics.Role.Button) { onClick() }
            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
            .padding(horizontal = NolaSpacing.md, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically
    ) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(14.dp), tint = fg)
            Spacer(Modifier.width(4.dp))
        }
        Text(label, style = MaterialTheme.typography.labelMedium, color = fg)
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
    content: @Composable (() -> Unit)? = null
) {
    NolaCard(modifier = modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            NolaIconBadge(icon = icon, size = NolaSize.iconMedium, tint = tint)
            Spacer(Modifier.width(NolaSpacing.sm))
            Column(modifier = Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                if (subtitle != null) {
                    Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        if (metrics.isNotEmpty()) {
            Spacer(Modifier.height(NolaSpacing.md))
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm)
            ) {
                metrics.forEach { (label, value) ->
                    NolaStatCard(
                        title = label,
                        value = value,
                        modifier = Modifier.weight(1f),
                        tint = tint
                    )
                }
            }
        }
        content?.invoke()
    }
}

@Composable
fun NolaPrimaryButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val interactionSource = remember { MutableInteractionSource() }
    androidx.compose.material3.Button(
        onClick = onClick,
        enabled = enabled,
        interactionSource = interactionSource,
        shape = CircleShape,
        border = nolaPrimaryButtonBorder(enabled = enabled),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 24.dp, vertical = 12.dp),
        colors = nolaPrimaryButtonColors(),
        elevation = nolaFlatButtonElevation(),
        modifier = modifier
            .fillMaxWidth()
            .nolaTactilePress(
                interactionSource = interactionSource,
                pressedScale = NolaMotion.tactileRowScale,
            )
            .heightIn(min = 48.dp),
    ) {
        Text(text, style = MaterialTheme.typography.labelLarge)
    }
}

// ============================================================
// Liquid Obsidian & Porcelain Dialog / Popup / Button System
// ============================================================

object NolaDialogTokens {
    val shape = RoundedCornerShape(20.dp)
    val buttonShape = RoundedCornerShape(12.dp)
    val optionShape = RoundedCornerShape(12.dp)
    val sheetShape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp)

    val containerColor: Color
        @Composable get() = MaterialTheme.colorScheme.surface

    val borderColor: Color
        @Composable get() = MaterialTheme.colorScheme.outlineVariant

    val optionContainerColor: Color
        @Composable get() = if (NolaColors.isDark) Color(0xFF2C2C2E) else Color(0xFFF2F2F7)

    val optionSelectedContainerColor: Color
        @Composable get() = if (NolaColors.isDark) Color(0xFF3A3A3D) else Color(0xFFE5E5EA)

    val optionBorderColor: Color
        @Composable get() = if (NolaColors.isDark) Color.White.copy(alpha = 0.12f) else Color.Black.copy(alpha = 0.08f)

    val primaryCtaContainerColor: Color
        @Composable get() = if (NolaColors.isDark) Color(0xFF2E2E32) else Color(0xFF18181B)

    val primaryCtaContentColor: Color
        @Composable get() = if (NolaColors.isDark) Color(0xFFF5F5F7) else Color(0xFFFFFFFF)

    val primaryCtaBorderColor: Color
        @Composable get() = if (NolaColors.isDark) Color.White.copy(alpha = 0.20f) else Color.Transparent

    val destructiveContainerColor: Color
        @Composable get() = MaterialTheme.colorScheme.error.copy(alpha = 0.14f)

    val destructiveContentColor: Color
        @Composable get() = MaterialTheme.colorScheme.error

    val destructiveBorderColor: Color
        @Composable get() = MaterialTheme.colorScheme.error.copy(alpha = 0.28f)
}

@Composable
fun nolaFlatButtonElevation() = androidx.compose.material3.ButtonDefaults.buttonElevation(
    defaultElevation = 0.dp,
    pressedElevation = 0.dp,
    focusedElevation = 0.dp,
    hoveredElevation = 0.dp,
    disabledElevation = 0.dp,
)

@Composable
fun nolaPrimaryButtonColors() = androidx.compose.material3.ButtonDefaults.buttonColors(
    containerColor = NolaDialogTokens.primaryCtaContainerColor,
    contentColor = NolaDialogTokens.primaryCtaContentColor,
    disabledContainerColor = if (NolaColors.isDark) Color.White.copy(alpha = 0.08f) else MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f),
    disabledContentColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f),
)

@Composable
fun nolaPrimaryButtonBorder(enabled: Boolean = true): androidx.compose.foundation.BorderStroke? =
    if (NolaColors.isDark) {
        androidx.compose.foundation.BorderStroke(
            1.dp,
            if (enabled) NolaDialogTokens.primaryCtaBorderColor else Color.White.copy(alpha = 0.08f),
        )
    } else null

@Composable
fun nolaOptionButtonColors() = androidx.compose.material3.ButtonDefaults.buttonColors(
    containerColor = NolaDialogTokens.optionContainerColor,
    contentColor = MaterialTheme.colorScheme.onSurface,
    disabledContainerColor = NolaDialogTokens.optionContainerColor.copy(alpha = 0.5f),
    disabledContentColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f),
)

@Composable
fun nolaOptionButtonBorder(): androidx.compose.foundation.BorderStroke =
    androidx.compose.foundation.BorderStroke(1.dp, NolaDialogTokens.optionBorderColor)

@Composable
fun nolaDestructiveButtonColors() = androidx.compose.material3.ButtonDefaults.buttonColors(
    containerColor = NolaDialogTokens.destructiveContainerColor,
    contentColor = NolaDialogTokens.destructiveContentColor,
    disabledContainerColor = NolaDialogTokens.destructiveContainerColor.copy(alpha = 0.4f),
    disabledContentColor = NolaDialogTokens.destructiveContentColor.copy(alpha = 0.5f),
)

@Composable
fun nolaDestructiveButtonBorder(): androidx.compose.foundation.BorderStroke =
    androidx.compose.foundation.BorderStroke(1.dp, NolaDialogTokens.destructiveBorderColor)

@Composable
fun nolaChoiceChipColors() = androidx.compose.material3.FilterChipDefaults.filterChipColors(
    containerColor = if (NolaColors.isDark) Color.White.copy(alpha = 0.045f) else MaterialTheme.colorScheme.surfaceVariant,
    labelColor = MaterialTheme.colorScheme.onSurfaceVariant,
    iconColor = MaterialTheme.colorScheme.onSurfaceVariant,
    selectedContainerColor = if (NolaColors.isDark) Color(0xFF2C2C2E) else MaterialTheme.colorScheme.primaryContainer,
    selectedLabelColor = if (NolaColors.isDark) Color(0xFFF5F5F7) else MaterialTheme.colorScheme.onPrimaryContainer,
    selectedLeadingIconColor = if (NolaColors.isDark) Color(0xFFF5F5F7) else MaterialTheme.colorScheme.onPrimaryContainer,
    selectedTrailingIconColor = if (NolaColors.isDark) Color(0xFFF5F5F7) else MaterialTheme.colorScheme.onPrimaryContainer,
)

@Composable
fun nolaChoiceChipBorder(
    enabled: Boolean = true,
    selected: Boolean = false,
) = androidx.compose.material3.FilterChipDefaults.filterChipBorder(
    enabled = enabled,
    selected = selected,
    borderColor = NolaColors.glassBorder,
    selectedBorderColor = if (NolaColors.isDark) Color.White.copy(alpha = 0.24f) else MaterialTheme.colorScheme.outline.copy(alpha = 0.35f),
    borderWidth = 1.dp,
    selectedBorderWidth = 1.dp,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun nolaSegmentedButtonColors() = androidx.compose.material3.SegmentedButtonDefaults.colors(
    activeContainerColor = if (NolaColors.isDark) Color(0xFF2C2C2E) else MaterialTheme.colorScheme.primaryContainer,
    activeContentColor = if (NolaColors.isDark) Color(0xFFF5F5F7) else MaterialTheme.colorScheme.onPrimaryContainer,
    activeBorderColor = if (NolaColors.isDark) Color.White.copy(alpha = 0.20f) else MaterialTheme.colorScheme.outlineVariant,
    inactiveContainerColor = if (NolaColors.isDark) Color(0xFF161618) else MaterialTheme.colorScheme.surface,
    inactiveContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
    inactiveBorderColor = MaterialTheme.colorScheme.outlineVariant,
)

@Composable
fun nolaCheckboxColors() = androidx.compose.material3.CheckboxDefaults.colors(
    checkedColor = if (NolaColors.isDark) Color(0xFF3A3A3D) else Color(0xFF18181B),
    checkmarkColor = if (NolaColors.isDark) Color(0xFFF5F5F7) else Color(0xFFFFFFFF),
    uncheckedColor = MaterialTheme.colorScheme.outline,
)

@Composable
fun nolaRadioButtonColors() = androidx.compose.material3.RadioButtonDefaults.colors(
    selectedColor = if (NolaColors.isDark) Color(0xFFE5E5EA) else Color(0xFF18181B),
    unselectedColor = MaterialTheme.colorScheme.outline,
)

/**
 * Liquid Obsidian & Porcelain AlertDialog: matte obsidian surface (#1C1C1E in dark,
 * porcelain #FFFFFF in light), 20.dp rounded corners, and a subtle 1.dp outlineVariant rim.
 */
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
    androidx.compose.material3.AlertDialog(
        onDismissRequest = onDismissRequest,
        confirmButton = confirmButton,
        modifier = modifier.border(1.dp, NolaDialogTokens.borderColor, NolaDialogTokens.shape),
        dismissButton = dismissButton,
        icon = icon,
        title = title,
        text = text,
        shape = NolaDialogTokens.shape,
        containerColor = NolaDialogTokens.containerColor,
        titleContentColor = MaterialTheme.colorScheme.onSurface,
        textContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        tonalElevation = 0.dp,
    )
}

@Composable
fun NolaProcessingPill(
    text: String,
    modifier: Modifier = Modifier,
    isError: Boolean = false
) {
    val bg = if (isError) NolaColors.danger.copy(alpha = 0.12f)
             else MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.6f)
    val fg = if (isError) NolaColors.danger
             else MaterialTheme.colorScheme.primary

    Row(
        modifier = modifier
            .clip(RoundedCornerShape(NolaRadius.pill))
            .background(bg)
            .padding(horizontal = NolaSpacing.md, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        if (!isError) {
            androidx.compose.material3.CircularProgressIndicator(
                modifier = Modifier.size(12.dp),
                strokeWidth = 1.5.dp,
                color = fg
            )
            Spacer(Modifier.width(NolaSpacing.xs))
        }
        Text(text, style = MaterialTheme.typography.labelSmall, color = fg)
    }
}
