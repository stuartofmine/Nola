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
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat

internal val LightColors = lightColorScheme(
    primary = Color(0xFF18181B),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFEBEBF0),
    onPrimaryContainer = Color(0xFF111113),
    secondary = Color(0xFF52525B),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFF3F3F6),
    onSecondaryContainer = Color(0xFF111113),
    tertiary = Color(0xFF94540A),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFF6E8C8),
    onTertiaryContainer = Color(0xFF3A2500),
    background = Color(0xFFFAFAFB),
    onBackground = Color(0xFF111113),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF111113),
    surfaceDim = Color(0xFFEBEBF0),
    surfaceBright = Color(0xFFFAFAFB),
    surfaceVariant = Color(0xFFF3F3F6),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainer = Color(0xFFF3F3F6),
    surfaceContainerLow = Color(0xFFFFFFFF),
    surfaceContainerHigh = Color(0xFFFFFFFF),
    surfaceContainerHighest = Color(0xFFE4E4E9),
    onSurfaceVariant = Color(0xFF52525B),
    inverseSurface = Color(0xFF18181B),
    inverseOnSurface = Color(0xFFFAFAFB),
    surfaceTint = Color(0xFF18181B),
    error = Color(0xFFB82525),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFF8E1DF),
    onErrorContainer = Color(0xFF5C1914),
    outline = Color(0xFF71717A),
    outlineVariant = Color(0xFFE4E4E9)
)

internal val DarkColors = darkColorScheme(
    primary = Color(0xFFF5F5F7),
    onPrimary = Color(0xFF0B0B0D),
    primaryContainer = Color(0xFF202027),
    onPrimaryContainer = Color(0xFFF5F5F7),
    secondary = Color(0xFFA1A1AA),
    onSecondary = Color(0xFF0B0B0D),
    secondaryContainer = Color(0xFF19191F),
    onSecondaryContainer = Color(0xFFF5F5F7),
    tertiary = Color(0xFFE6B25E),
    onTertiary = Color(0xFF302100),
    tertiaryContainer = Color(0xFF473413),
    onTertiaryContainer = Color(0xFFF7E4B6),
    background = Color(0xFF0B0B0D),
    onBackground = Color(0xFFF5F5F7),
    surface = Color(0xFF141418),
    onSurface = Color(0xFFF5F5F7),
    surfaceDim = Color(0xFF0B0B0D),
    surfaceBright = Color(0xFF2B2B33),
    surfaceVariant = Color(0xFF19191F),
    surfaceContainerLowest = Color(0xFF0B0B0D),
    surfaceContainer = Color(0xFF19191F),
    surfaceContainerLow = Color(0xFF141418),
    surfaceContainerHigh = Color(0xFF222229),
    surfaceContainerHighest = Color(0xFF27272E),
    onSurfaceVariant = Color(0xFFA1A1AA),
    inverseSurface = Color(0xFFF3F3F6),
    inverseOnSurface = Color(0xFF111113),
    surfaceTint = Color(0xFFF5F5F7),
    error = Color(0xFFEB7A7A),
    onError = Color(0xFF47110E),
    errorContainer = Color(0xFF542522),
    onErrorContainer = Color(0xFFFBDCD9),
    outline = Color(0xFF7C7C87),
    outlineVariant = Color(0xFF27272E)
)

private val NolaTypography = Typography(
    headlineSmall = TextStyle(
        fontSize = 28.sp,
        lineHeight = 36.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp
    ),
    titleLarge = TextStyle(
        fontSize = 20.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp
    ),
    titleMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp
    ),
    titleSmall = TextStyle(
        fontSize = 15.sp,
        lineHeight = 21.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp
    ),
    bodyLarge = TextStyle(
        fontSize = 17.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = 0.sp
    ),
    bodyMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 26.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = 0.sp
    ),
    bodySmall = TextStyle(
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.Normal,
        letterSpacing = 0.sp
    ),
    labelLarge = TextStyle(
        fontSize = 15.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp
    ),
    labelMedium = TextStyle(
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp
    ),
    labelSmall = TextStyle(
        fontSize = 12.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.Medium,
        letterSpacing = 0.sp
    )
)

@Composable
fun NolaTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    dynamicColor: Boolean = false,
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
            val navigationBarScrim = colorScheme.surface.toArgb()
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

    MaterialTheme(
        colorScheme = colorScheme,
        typography = NolaTypography,
        shapes = Shapes(extraSmall = NolaContinuousShape(6.dp), small = NolaContinuousShape(10.dp),
            medium = NolaContinuousShape(14.dp), large = NolaContinuousShape(18.dp), extraLarge = NolaContinuousShape(24.dp))
    ) {
        CompositionLocalProvider(LocalContentColor provides colorScheme.onBackground) {
            content()
        }
    }
}

private tailrec fun Context.findComponentActivity(): ComponentActivity? = when (this) {
    is ComponentActivity -> this
    is ContextWrapper -> baseContext.findComponentActivity()
    else -> null
}
