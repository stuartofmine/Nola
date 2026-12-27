// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.settings

import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.ui.screen.sanitizedFailureDetail
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import java.io.File
import java.io.IOException
import java.util.UUID
import javax.inject.Inject
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal data class SoftwareUpdateUiState(
    val busy: Boolean = false,
    val snapshot: SoftwareUpdateSnapshot? = null,
    val failure: String? = null,
    val packageFile: File? = null,
)

/**
 * Owns update checks and APK downloads so they survive rotation and are cleaned up when the
 * screen is finished, instead of living in a composition scope.
 */
@HiltViewModel
internal class SoftwareUpdateViewModel @Inject constructor(
    @ApplicationContext private val context: Context,
) : ViewModel() {
    private val state = MutableStateFlow(SoftwareUpdateUiState())
    val uiState: StateFlow<SoftwareUpdateUiState> = state.asStateFlow()
    private val updatesRoot get() = File(context.cacheDir, "software-updates")

    fun reportFailure(error: Throwable) {
        state.update { it.copy(failure = sanitizedFailureDetail(error) ?: context.getString(R.string.software_update_failed)) }
    }

    fun check() {
        if (state.value.busy) return
        state.update { it.copy(busy = true, failure = null, packageFile = null) }
        viewModelScope.launch {
            try {
                cleanupCache()
                val snapshot = parseSoftwareUpdateSnapshot(updateCall(context, "check"), context)
                state.update { it.copy(snapshot = snapshot) }
            } catch (cancel: CancellationException) { throw cancel }
            catch (error: Exception) {
                state.update { it.copy(snapshot = null, failure = sanitizedFailureDetail(error) ?: context.getString(R.string.software_update_failed)) }
            } finally { state.update { it.copy(busy = false) } }
        }
    }

    fun download(release: SoftwareUpdateRelease) {
        if (state.value.busy) return
        state.update { it.copy(busy = true, failure = null) }
        viewModelScope.launch {
            val directory = File(updatesRoot, UUID.randomUUID().toString())
            var succeeded = false
            try {
                cleanupCache()
                val result = updateCall(
                    context = context,
                    operation = "download",
                    releaseId = release.releaseId,
                    directory = directory,
                    url = release.artifact.url,
                    sha256 = release.artifact.sha256,
                )
                val path = result.nonBlankString("path")
                    ?: throw IOException(context.getString(R.string.software_update_error_check_failed))
                val file = File(path)
                withContext(Dispatchers.IO) { validateDownloadedAndroidUpdate(context, file, release.version, release.build) }
                state.update { it.copy(packageFile = file) }
                succeeded = true
            } catch (cancel: CancellationException) { throw cancel }
            catch (error: Exception) {
                state.update { it.copy(failure = sanitizedFailureDetail(error) ?: context.getString(R.string.software_update_failed)) }
            } finally {
                if (!succeeded) withContext(kotlinx.coroutines.NonCancellable + Dispatchers.IO) { directory.deleteRecursively() }
                state.update { it.copy(busy = false) }
            }
        }
    }

    // The package installer can still be reading its content URI after this screen closes.
    // Failed attempts remove their own directory immediately; reclaim old staged packages on IO.
    private suspend fun cleanupCache() {
        withContext(Dispatchers.IO) {
            val cutoff = System.currentTimeMillis() - java.util.concurrent.TimeUnit.DAYS.toMillis(7)
            updatesRoot.listFiles()?.filter { it.lastModified() < cutoff }?.forEach { it.deleteRecursively() }
        }
    }
}
