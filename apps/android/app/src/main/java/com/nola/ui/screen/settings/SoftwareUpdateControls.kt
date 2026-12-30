// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.settings

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import com.nola.BuildConfig
import com.nola.R
import com.nola.core.AgentCoreNative
import java.io.File
import java.io.IOException
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

internal data class SoftwareUpdateArtifact(
    val kind: String,
    val url: String?,
    val sha256: String? = null,
)

internal data class SoftwareUpdateRelease(
    val releaseId: String,
    val version: String,
    val build: Long,
    val notes: String?,
    val artifact: SoftwareUpdateArtifact,
)

internal data class SoftwareUpdateSnapshot(
    val status: String?,
    val release: SoftwareUpdateRelease?,
)

internal fun JsonObject.nonBlankString(key: String): String? =
    (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.contentOrNull?.takeIf { it.isNotBlank() }

internal fun parseSoftwareUpdateSnapshot(
    value: JsonObject,
    context: Context? = null,
): SoftwareUpdateSnapshot {
    val status = value.nonBlankString("status")
    val releaseObj = value["release"] as? JsonObject
    val release = releaseObj?.let { obj ->
        val version = obj.nonBlankString("version")
            ?: throw IOException(context?.getString(R.string.software_update_error_missing_version) ?: "Update metadata is missing release version")
        val build = (obj["build"] as? JsonPrimitive)?.longOrNull?.takeIf { it >= 0L }
            ?: throw IOException(context?.getString(R.string.software_update_error_missing_build) ?: "Update metadata is missing release build")
        val artifactObj = obj["artifact"] as? JsonObject
            ?: throw IOException(context?.getString(R.string.software_update_error_missing_artifact) ?: "Update metadata is missing release artifact")
        val kind = artifactObj.nonBlankString("kind")
            ?: throw IOException(context?.getString(R.string.software_update_error_missing_artifact_kind) ?: "Update metadata is missing artifact kind")
        val url = artifactObj.nonBlankString("url")
        val sha256 = artifactObj.nonBlankString("sha256")
        if (kind == "store" && url == null) {
            throw IOException(context?.getString(R.string.software_update_error_missing_store_url) ?: "Update metadata is missing store URL")
        }
        val releaseId = obj.nonBlankString("release_id")
        if (kind != "store" && releaseId == null) {
            throw IOException(context?.getString(R.string.software_update_error_missing_release_id) ?: "Update metadata is missing release ID")
        }
        val notes = obj.nonBlankString("notes")
        SoftwareUpdateRelease(
            releaseId = releaseId.orEmpty(),
            version = version,
            build = build,
            notes = notes,
            artifact = SoftwareUpdateArtifact(kind = kind, url = url, sha256 = sha256),
        )
    }
    return SoftwareUpdateSnapshot(status = status, release = release)
}

internal fun softwareUpdateTarget(context: Context? = null): String = if (BuildConfig.STORE_MANAGED_UPDATES) "android-store" else when (Build.SUPPORTED_ABIS.firstOrNull()) {
    "arm64-v8a" -> "android-aarch64"
    "x86_64" -> "android-x86_64"
    else -> throw IOException(context?.getString(R.string.software_update_error_unsupported_arch) ?: "Unsupported update architecture")
}
internal suspend fun updateCall(
    context: Context,
    operation: String,
    releaseId: String? = null,
    directory: File? = null,
    url: String? = null,
    sha256: String? = null,
): JsonObject = withContext(Dispatchers.IO) {
    val request = buildJsonObject {
        put("operation", operation)
        put("target", softwareUpdateTarget(context))
        put("current_version", BuildConfig.VERSION_NAME)
        put("current_build", BuildConfig.VERSION_CODE)
        releaseId?.let { put("expected_release_id", it) }
        url?.let { put("url", it) }
        sha256?.let { put("sha256", it) }
        directory?.let {
            put("directory", it.absolutePath)
            put("dest_dir", it.absolutePath)
        }
    }
    val data = AgentCoreNative.nativeSoftwareUpdate(request.toString().toByteArray(Charsets.UTF_8))
        ?: throw IOException(context.getString(R.string.software_update_error_service_unavailable))
    val reply = runCatching { Json.parseToJsonElement(String(data, Charsets.UTF_8)).jsonObject }
        .getOrElse { throw IOException(context.getString(R.string.software_update_error_check_failed), it) }
    if ((reply["ok"] as? JsonPrimitive)?.booleanOrNull != true) {
        val message = (reply["error"] as? JsonObject)?.nonBlankString("message")
            ?: context.getString(R.string.software_update_error_check_failed)
        throw IOException(message)
    }
    reply["value"] as? JsonObject
        ?: throw IOException(context.getString(R.string.software_update_error_check_failed))
}

/** The signed feed also has to describe this app's actual APK identity. */
internal fun validateDownloadedAndroidUpdate(context: Context, file: File, version: String, build: Long) {
    val info = context.packageManager.getPackageArchiveInfo(file.absolutePath, 0)
        ?: throw IOException(context.getString(R.string.software_update_error_unreadable_package))
    val code = if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else {
        @Suppress("DEPRECATION")
        info.versionCode.toLong()
    }
    if (info.packageName != context.packageName || info.versionName != version || code != build) {
        throw IOException(context.getString(R.string.software_update_error_package_mismatch))
    }
}

@Composable
internal fun SoftwareUpdateControls() {
    val context = LocalContext.current
    val viewModel: SoftwareUpdateViewModel = androidx.hilt.navigation.compose.hiltViewModel()
    val uiState by viewModel.uiState.collectAsState()
    val busy = uiState.busy
    val snapshot = uiState.snapshot
    val failure = uiState.failure
    val packageFile = uiState.packageFile
    val statusText = when (snapshot?.status) {
        "disabled", "unconfigured" -> R.string.software_update_status_disabled
        "up_to_date" -> R.string.software_update_status_up_to_date
        "ahead", "downgrade_rejected" -> R.string.software_update_status_ahead
        "available" -> R.string.software_update_status_available
        "unavailable" -> R.string.software_update_status_unavailable
        "incompatible_data" -> R.string.software_update_status_incompatible_data
        else -> R.string.software_update_not_checked
    }
    fun open(url: String) {
        val parsed = runCatching { Uri.parse(url) }.getOrNull()
        if (parsed?.scheme?.lowercase() !in setOf("http", "https")) {
            viewModel.reportFailure(
                IllegalArgumentException(context.getString(R.string.software_update_error_unsupported_url_scheme))
            )
            android.widget.Toast.makeText(
                context,
                context.getString(R.string.software_update_failed),
                android.widget.Toast.LENGTH_SHORT,
            ).show()
            return
        }
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, parsed)) }
            .onFailure {
                viewModel.reportFailure(it)
                android.widget.Toast.makeText(
                    context,
                    context.getString(R.string.software_update_failed),
                    android.widget.Toast.LENGTH_SHORT,
                ).show()
            }
    }
    Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(stringResource(R.string.software_update_title), style = MaterialTheme.typography.bodyMedium)
                Text(
                    stringResource(statusText),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            // The words of a text button end where the values of other rows end.
            TextButton(enabled = !busy, onClick = viewModel::check, modifier = Modifier.offset(x = 12.dp)) {
                if (busy) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                    Spacer(Modifier.width(6.dp))
                }
                Text(stringResource(R.string.software_update_check))
            }
        }
        snapshot?.release?.let { release ->
            Text("${release.version} (${release.build})", style = MaterialTheme.typography.bodyMedium)
            release.notes?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            val artifact = release.artifact
            if (artifact.kind == "store") {
                artifact.url?.let { storeUrl ->
                    TextButton(enabled = !busy, onClick = { open(storeUrl) }) { Text(stringResource(R.string.software_update_store)) }
                }
            } else if (!BuildConfig.STORE_MANAGED_UPDATES) {
                TextButton(enabled = !busy && packageFile == null, onClick = { viewModel.download(release) }) { Text(stringResource(R.string.software_update_download)) }
            }
        }
        packageFile?.let { file ->
            Text(stringResource(R.string.software_update_verified), style = MaterialTheme.typography.bodySmall)
            TextButton(enabled = !busy, onClick = {
                runCatching {
                    if (!context.packageManager.canRequestPackageInstalls()) {
                        context.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}")))
                    } else {
                        val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
                        context.startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
                    }
                }.onFailure { viewModel.reportFailure(it) }
            }) { Text(stringResource(R.string.software_update_install)) }
            Text(stringResource(R.string.software_update_install_permission), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        failure?.let {
            Text(stringResource(R.string.software_update_failed), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(stringResource(R.string.software_update_data_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
