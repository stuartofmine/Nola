package com.nola.ui.theme

import android.content.Context
import android.content.ContextWrapper
import android.os.Build
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat

internal val LightColors = lightColorScheme(
    primary = Color(0xFF18181B),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFE8E8ED),
    onPrimaryContainer = Color(0xFF111113),
    secondary = Color(0xFF45454E),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFEFEFF2),
    onSecondaryContainer = Color(0xFF111113),
    tertiary = Color(0xFF94540A),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFF6E8C8),
    onTertiaryContainer = Color(0xFF3A2500),
    background = Color(0xFFF6F6F8),
    onBackground = Color(0xFF111113),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF111113),
    surfaceDim = Color(0xFFE8E8ED),
    surfaceBright = Color(0xFFF6F6F8),
    surfaceVariant = Color(0xFFEFEFF2),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainer = Color(0xFFEFEFF2),
    surfaceContainerLow = Color(0xFFFFFFFF),
    surfaceContainerHigh = Color(0xFFFFFFFF),
    surfaceContainerHighest = Color(0xFFE5E5EA),
    onSurfaceVariant = Color(0xFF45454E),
    inverseSurface = Color(0xFF18181B),
    inverseOnSurface = Color(0xFFF6F6F8),
    inversePrimary = Color(0xFFFFFFFF),
    surfaceTint = Color(0xFF18181B),
    error = Color(0xFFB82525),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFF8E1DF),
    onErrorContainer = Color(0xFF5C1914),
    outline = Color(0xFF71717A),
    outlineVariant = Color(0xFFE5E5EA)
)

internal val DarkColors = darkColorScheme(
    primary = Color(0xFFF5F5F7),
    onPrimary = Color(0xFF000000),
    primaryContainer = Color(0xFF2A2A2D),
    onPrimaryContainer = Color(0xFFF5F5F7),
    secondary = Color(0xFFB8B8C2),
    onSecondary = Color(0xFF000000),
    secondaryContainer = Color(0xFF26262A),
    onSecondaryContainer = Color(0xFFF5F5F7),
    tertiary = Color(0xFFE6B25E),
    onTertiary = Color(0xFF2B1B00),
    tertiaryContainer = Color(0xFF3D2A0D),
    onTertiaryContainer = Color(0xFFFDE68A),
    background = Color(0xFF000000),
    onBackground = Color(0xFFF5F5F7),
    surface = Color(0xFF1C1C1E),
    onSurface = Color(0xFFF5F5F7),
    surfaceDim = Color(0xFF000000),
    surfaceBright = Color(0xFF26262A),
    surfaceVariant = Color(0xFF1A1A1E),
    surfaceContainerLowest = Color(0xFF000000),
    surfaceContainer = Color(0xFF1A1A1E),
    surfaceContainerLow = Color(0xFF1C1C1E),
    surfaceContainerHigh = Color(0xFF26262A),
    surfaceContainerHighest = Color(0xFF323238),
    onSurfaceVariant = Color(0xFFB8B8C2),
    inverseSurface = Color(0xFFF5F5F7),
    inverseOnSurface = Color(0xFF000000),
    inversePrimary = Color(0xFF000000),
    surfaceTint = Color(0xFFF5F5F7),
    error = Color(0xFFEB7A7A),
    onError = Color(0xFF47110E),
    errorContainer = Color(0xFF542522),
    onErrorContainer = Color(0xFFFBDCD9),
    outline = Color(0xFF71717A),
    outlineVariant = Color(0xFF323238)
)

fun com.nola.data.local.datastore.ReadingFontPreference.toComposeFontFamily(): androidx.compose.ui.text.font.FontFamily =
    when (this) {
        com.nola.data.local.datastore.ReadingFontPreference.System -> androidx.compose.ui.text.font.FontFamily.Default
        com.nola.data.local.datastore.ReadingFontPreference.Serif -> androidx.compose.ui.text.font.FontFamily.Serif
        com.nola.data.local.datastore.ReadingFontPreference.Mono -> androidx.compose.ui.text.font.FontFamily.Monospace
    }

private fun buildNolaTypography(fontFamily: androidx.compose.ui.text.font.FontFamily): Typography = Typography(
    displayLarge = TextStyle(
        fontFamily = fontFamily,
        fontSize = 36.sp,
        lineHeight = 42.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.9).sp,
        lineBreak = LineBreak.Heading
    ),
    displayMedium = TextStyle(
        fontFamily = fontFamily,
        fontSize = 32.sp,
        lineHeight = 38.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.75).sp,
        lineBreak = LineBreak.Heading
    ),
    displaySmall = TextStyle(
        fontFamily = fontFamily,
        fontSize = 28.sp,
        lineHeight = 34.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.6).sp,
        lineBreak = LineBreak.Heading
    ),
    headlineLarge = TextStyle(
        fontFamily = fontFamily,
        fontSize = 26.sp,
        lineHeight = 32.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.55).sp,
        lineBreak = LineBreak.Heading
    ),
    headlineMedium = TextStyle(
        fontFamily = fontFamily,
        fontSize = 22.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.4).sp,
        lineBreak = LineBreak.Heading
    ),
    headlineSmall = TextStyle(
        fontFamily = fontFamily,
        fontSize = 28.sp,
        lineHeight = 34.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.6).sp,
        lineBreak = LineBreak.Heading
    ),
    titleLarge = TextStyle(
        fontFamily = fontFamily,
        fontSize = 20.sp,
        lineHeight = 26.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.35).sp,
        lineBreak = LineBreak.Heading
    ),
    titleMedium = TextStyle(
        fontFamily = fontFamily,
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.15).sp,
        lineBreak = LineBreak.Heading
    ),
    titleSmall = TextStyle(
        fontFamily = fontFamily,
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.08).sp,
        lineBreak = LineBreak.Heading
    ),
    bodyLarge = TextStyle(
        fontFamily = fontFamily,
        fontSize = 17.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = 0.sp,
        lineBreak = LineBreak.Paragraph
    ),
    bodyMedium = TextStyle(
        fontFamily = fontFamily,
        fontSize = 15.5.sp,
        lineHeight = 25.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = 0.sp,
        lineBreak = LineBreak.Paragraph
    ),
    bodySmall = TextStyle(
        fontFamily = fontFamily,
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = 0.sp,
        lineBreak = LineBreak.Paragraph
    ),
    labelLarge = TextStyle(
        fontFamily = fontFamily,
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp
    ),
    labelMedium = TextStyle(
        fontFamily = fontFamily,
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.Medium,
        letterSpacing = 0.sp
    ),
    labelSmall = TextStyle(
        fontFamily = fontFamily,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium,
        letterSpacing = 0.1.sp
    )
)

val LocalNolaReadingFont = androidx.compose.runtime.staticCompositionLocalOf {
    com.nola.data.local.datastore.ReadingFontPreference.System
}

@Composable
fun NolaTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    dynamicColor: Boolean = false,
    readingFont: com.nola.data.local.datastore.ReadingFontPreference = com.nola.data.local.datastore.ReadingFontPreference.System,
    uiFont: com.nola.data.local.datastore.ReadingFontPreference = com.nola.data.local.datastore.ReadingFontPreference.System,
    content: @Composable () -> Unit
) {
    val colorScheme = when {
        dynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            val context = LocalContext.current
            if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        }
        darkTheme -> DarkColors
        else -> LightColors
    }

    val view = LocalView.current
    if (!view.isInEditMode) {
        LaunchedEffect(darkTheme) {
            val activity = view.context.findComponentActivity() ?: return@LaunchedEffect
            val statusBarScrim = colorScheme.background.toArgb()
            val navigationBarScrim = colorScheme.background.toArgb()
            activity.enableEdgeToEdge(
                statusBarStyle = SystemBarStyle.auto(
                    lightScrim = statusBarScrim,
                    darkScrim = statusBarScrim,
                    detectDarkMode = { darkTheme }
                ),
                navigationBarStyle = SystemBarStyle.auto(
                    lightScrim = navigationBarScrim,
                    darkScrim = navigationBarScrim,
                    detectDarkMode = { darkTheme }
                )
            )
            val window = activity.window
            // Transparent system bars can expose the light activity window
            // after recreation. Keep their backing surface in the current theme.
            window.setBackgroundDrawable(android.graphics.drawable.ColorDrawable(statusBarScrim))
            WindowCompat.getInsetsController(window, view).isAppearanceLightStatusBars = !darkTheme
            WindowCompat.getInsetsController(window, view).isAppearanceLightNavigationBars = !darkTheme
        }
    }

    val typography = androidx.compose.runtime.remember(uiFont) { buildNolaTypography(uiFont.toComposeFontFamily()) }
    MaterialTheme(
        colorScheme = colorScheme,
        typography = typography,
        shapes = Shapes(extraSmall = NolaContinuousShape(6.dp), small = NolaContinuousShape(10.dp),
            medium = NolaContinuousShape(16.dp), large = NolaContinuousShape(20.dp), extraLarge = NolaContinuousShape(26.dp))
    ) {
        CompositionLocalProvider(
            LocalContentColor provides colorScheme.onBackground,
            LocalNolaReadingFont provides readingFont,
        ) {
            content()
        }
    }
}

private tailrec fun Context.findComponentActivity(): ComponentActivity? = when (this) {
    is ComponentActivity -> this
    is ContextWrapper -> baseContext.findComponentActivity()
    else -> null
}
