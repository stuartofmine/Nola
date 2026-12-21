package com.nola

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import com.nola.data.local.datastore.AppearancePreference
import com.nola.data.local.datastore.FontScalePreference
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.ui.Alignment
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.ui.navigation.NolaScaffold
import com.nola.ui.screen.onboarding.OnboardingScreen
import com.nola.ui.theme.NolaTheme
import dagger.hilt.android.AndroidEntryPoint
import javax.inject.Inject

@AndroidEntryPoint
class MainActivity : ComponentActivity() {

    @Inject
    lateinit var prefs: PreferenceDataStore

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            val appearance by prefs.appearance.collectAsState(initial = AppearancePreference.System)
            val readingFont by prefs.readingFont.collectAsState(initial = com.nola.data.local.datastore.ReadingFontPreference.System)
            val uiFont by prefs.uiFont.collectAsState(initial = com.nola.data.local.datastore.ReadingFontPreference.System)
            val fontScale by prefs.fontScale.collectAsState(initial = FontScalePreference.Standard)
            val darkTheme = when (appearance) {
                AppearancePreference.System -> isSystemInDarkTheme()
                AppearancePreference.Light -> false
                AppearancePreference.Dark -> true
            }
            val density = LocalDensity.current
            CompositionLocalProvider(
                LocalDensity provides Density(
                    density = density.density,
                    fontScale = density.fontScale * fontScale.multiplier,
                )
            ) {
                NolaTheme(darkTheme = darkTheme, readingFont = readingFont, uiFont = uiFont) {
                    var openModelsAfterWelcome by rememberSaveable { mutableStateOf(false) }
                    val hasCompletedOnboarding by prefs.hasCompletedOnboarding.collectAsState(initial = null)

                    if (hasCompletedOnboarding == null) {
                        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator()
                        }
                    } else if (hasCompletedOnboarding == true) {
                        NolaScaffold(Modifier.fillMaxSize(), openModelsAfterWelcome) { openModelsAfterWelcome = false }
                    } else {
                        OnboardingScreen(onChooseDestination = { openModelsAfterWelcome = it })
                    }
                }
            }
        }
    }
}
