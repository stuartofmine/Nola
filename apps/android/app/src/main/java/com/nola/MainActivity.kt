package com.nola

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.Crossfade
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.Density
import androidx.lifecycle.lifecycleScope
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.datastore.AppearancePreference
import com.nola.data.local.datastore.FontScalePreference
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.notifications.CoreNotices
import com.nola.ui.adaptive.LocalFoldableWindowState
import com.nola.ui.adaptive.rememberFoldableWindowState
import com.nola.ui.components.NolaActionButton
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.nolaTween
import com.nola.ui.navigation.NolaScaffold
import com.nola.ui.screen.models.ConnectionSection
import com.nola.ui.screen.onboarding.OnboardingScreen
import com.nola.ui.theme.NolaIcons
import com.nola.ui.theme.NolaTheme
import com.nola.util.DiagnosticLog
import dagger.Lazy
import dagger.hilt.android.AndroidEntryPoint
import javax.inject.Inject
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@AndroidEntryPoint
class MainActivity : ComponentActivity() {

    @Inject
    lateinit var prefs: PreferenceDataStore

    @Inject
    lateinit var runtime: Lazy<AndroidApplicationRuntime>

    private enum class Startup { Opening, Ready, Unavailable }
    private var startup by mutableStateOf(Startup.Opening)
    private var tappedNotice by mutableStateOf<Intent?>(null)

    // Resolve the same Hilt singleton used by the screens. Native loading,
    // database open and receipt recovery must finish off the UI thread before
    // the first ViewModel asks Hilt for the instance.
    private fun prepareRuntime() {
        startup = Startup.Opening
        lifecycleScope.launch {
            startup = try {
                withContext(Dispatchers.IO) { runtime.get() }
                Startup.Ready
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                DiagnosticLog.e("Startup", "Cannot open application runtime", failure)
                Startup.Unavailable
            } catch (failure: LinkageError) {
                DiagnosticLog.e("Startup", "Cannot load native library", failure)
                Startup.Unavailable
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.hasExtra(CoreNotices.EXTRA_NOTICE)) tappedNotice = intent
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Coming back from the list of recent apps gives the same intent once more.
        if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) onNewIntent(intent)
        enableEdgeToEdge()
        prepareRuntime()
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
            val foldableWindowState = rememberFoldableWindowState(this)
            CompositionLocalProvider(
                LocalDensity provides Density(
                    density = density.density,
                    fontScale = density.fontScale * fontScale.multiplier,
                ),
                LocalFoldableWindowState provides foldableWindowState,
            ) {
                NolaTheme(darkTheme = darkTheme, readingFont = readingFont, uiFont = uiFont) {
                    var welcomeSection by rememberSaveable { mutableStateOf<ConnectionSection?>(null) }
                    val hasCompletedOnboarding by prefs.hasCompletedOnboarding.collectAsState(initial = null)

                    when {
                        startup == Startup.Unavailable -> Surface(Modifier.fillMaxSize()) {
                            Box(Modifier.safeDrawingPadding().verticalScroll(rememberScrollState()), contentAlignment = Alignment.Center) {
                                NolaEmptyState(
                                    icon = NolaIcons.Error,
                                    title = stringResource(R.string.startup_data_unavailable),
                                    message = stringResource(R.string.startup_data_recovery),
                                ) {
                                    NolaActionButton(onClick = { if (startup == Startup.Unavailable) prepareRuntime() }) {
                                        Text(stringResource(R.string.common_retry))
                                    }
                                }
                            }
                        }
                        hasCompletedOnboarding == null ||
                            (startup != Startup.Ready && hasCompletedOnboarding == true && welcomeSection == null) ->
                            Surface(Modifier.fillMaxSize()) {
                                Box(contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                            }
                        else -> Crossfade(
                            targetState = hasCompletedOnboarding == true && startup == Startup.Ready,
                            animationSpec = nolaTween(NolaMotion.base), label = "first-setup",
                        ) { ready ->
                            if (ready) {
                                NolaScaffold(Modifier.fillMaxSize(), welcomeSection, tappedNotice, { tappedNotice = null }) { welcomeSection = null }
                            } else {
                                OnboardingScreen(pendingSection = welcomeSection, onChooseDestination = { welcomeSection = it })
                            }
                        }
                    }
                }
            }
        }
    }
}
