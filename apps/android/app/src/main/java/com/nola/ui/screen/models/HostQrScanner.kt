package com.nola.ui.screen.models

import android.Manifest
import android.content.ContentResolver
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.SystemClock
import android.util.Size
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.CameraState
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.view.CameraController
import androidx.camera.view.LifecycleCameraController
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.core.content.ContextCompat
import androidx.lifecycle.Observer
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.LuminanceSource
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.nola.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.concurrent.Executors

/** Both inputs decode locally. Only the pairing sheet interprets a result, never an intent. */
@Composable
internal fun HostQrActions(
    enabled: Boolean,
    onReading: (Boolean) -> Unit,
    onCode: (String) -> Unit,
    onError: (Int) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var cameraOpen by remember { mutableStateOf(false) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) cameraOpen = true else onError(R.string.models_host_camera_denied)
    }
    val photo = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        onReading(true)
        scope.launch {
            try {
                val code = withContext(Dispatchers.IO) {
                    runCatching { readPhotoQr(context.contentResolver, uri) }.getOrNull()
                }
                if (code == null) onError(R.string.models_host_image_unreadable) else onCode(code)
            } finally {
                onReading(false)
            }
        }
    }
    fun choosePhoto() {
        cameraOpen = false
        runCatching { photo.launch("image/*") }.onFailure { onError(R.string.models_host_image_unreadable) }
    }
    fun openCamera() {
        val camera = Manifest.permission.CAMERA
        when {
            !context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) -> onError(R.string.models_host_camera_unavailable)
            ContextCompat.checkSelfPermission(context, camera) == PackageManager.PERMISSION_GRANTED -> cameraOpen = true
            else -> runCatching { permission.launch(camera) }.onFailure { onError(R.string.models_host_camera_unavailable) }
        }
    }

    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Button(
            onClick = ::openCamera, enabled = enabled, shape = MaterialTheme.shapes.medium,
            modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("models.host.scan"),
            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
        ) {
            Icon(Icons.Filled.QrCodeScanner, null, Modifier.size(19.dp))
            Spacer(Modifier.width(6.dp))
            Text(stringResource(R.string.models_host_scan), textAlign = TextAlign.Center)
        }
        FilledTonalButton(
            onClick = ::choosePhoto, enabled = enabled, shape = MaterialTheme.shapes.medium,
            modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("models.host.photo"),
            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
        ) {
            Icon(Icons.Filled.PhotoLibrary, null, Modifier.size(19.dp))
            Spacer(Modifier.width(6.dp))
            Text(stringResource(R.string.models_host_photo), textAlign = TextAlign.Center)
        }
    }

    if (cameraOpen) Dialog(
        onDismissRequest = { cameraOpen = false },
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        Surface(shape = RoundedCornerShape(24.dp), modifier = Modifier.testTag("models.host.scanner")) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.models_host_scan_guide), style = MaterialTheme.typography.bodyLarge)
                CameraPreview(
                    modifier = Modifier.fillMaxWidth().weight(1f, fill = false).aspectRatio(1f).clip(RoundedCornerShape(14.dp)),
                    onResult = { code ->
                        if (cameraOpen) {
                            cameraOpen = false
                            if (code != null) onCode(code) else onError(R.string.models_host_camera_unavailable)
                        }
                    },
                )
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = ::choosePhoto, modifier = Modifier.weight(1f)) {
                        Text(stringResource(R.string.models_host_photo), textAlign = TextAlign.Center)
                    }
                    TextButton(onClick = { cameraOpen = false }, modifier = Modifier.weight(1f)) {
                        Text(stringResource(R.string.common_cancel))
                    }
                }
            }
        }
    }
}

@Composable
private fun CameraPreview(modifier: Modifier, onResult: (String?) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val result by rememberUpdatedState(onResult)
    val preview = remember(context) {
        PreviewView(context).apply { implementationMode = PreviewView.ImplementationMode.COMPATIBLE }
    }
    AndroidView(factory = { preview }, modifier = modifier)
    DisposableEffect(owner, preview) {
        val worker = Executors.newSingleThreadExecutor()
        val main = ContextCompat.getMainExecutor(context)
        var active = true
        val controller = runCatching { LifecycleCameraController(context) }.getOrNull()
        fun finish(code: String?) {
            if (active) {
                active = false
                result(code)
            }
        }
        val observer = Observer<CameraState> { if (it.error != null) finish(null) }
        if (controller == null) {
            finish(null)
        } else {
            val initialized = controller.initializationFuture
            initialized.addListener({
                if (!active) return@addListener
                runCatching {
                    initialized.get()
                    controller.setEnabledUseCases(CameraController.IMAGE_ANALYSIS)
                    controller.cameraSelector = if (controller.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA))
                        CameraSelector.DEFAULT_BACK_CAMERA else CameraSelector.DEFAULT_FRONT_CAMERA
                    controller.imageAnalysisResolutionSelector = ResolutionSelector.Builder()
                        .setResolutionStrategy(ResolutionStrategy(Size(1280, 960), ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER))
                        .build()
                    controller.imageAnalysisBackpressureStrategy = ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST
                    controller.setImageAnalysisAnalyzer(worker, QrAnalyzer { code -> main.execute { finish(code) } })
                    preview.controller = controller
                    controller.bindToLifecycle(owner)
                    controller.cameraInfo?.cameraState?.observe(owner, observer)
                }.onFailure { finish(null) }
            }, main)
        }
        onDispose {
            active = false
            controller?.cameraInfo?.cameraState?.removeObserver(observer)
            controller?.clearImageAnalysisAnalyzer()
            preview.controller = null
            controller?.unbind()
            worker.shutdown()
        }
    }
}

private class QrAnalyzer(private val found: (String) -> Unit) : ImageAnalysis.Analyzer {
    private var lastFrame = 0L
    private var luminance = ByteArray(0)

    override fun analyze(image: ImageProxy) {
        try {
            val now = SystemClock.elapsedRealtime()
            if (now - lastFrame < 220) return
            lastFrame = now
            // YUV_420_888's Y plane has one byte per pixel, with device-specific row padding.
            val plane = image.planes[0]
            val buffer = plane.buffer
            if (luminance.size != buffer.remaining()) luminance = ByteArray(buffer.remaining())
            buffer.get(luminance)
            val source = PlanarYUVLuminanceSource(luminance, plane.rowStride, image.height, 0, 0, image.width, image.height, false)
            decodeQr(source)?.let(found)
        } finally {
            image.close()
        }
    }
}

private fun readPhotoQr(resolver: ContentResolver, uri: Uri): String? {
    if (uri.scheme != ContentResolver.SCHEME_CONTENT) return null
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, options) }
    val longest = maxOf(options.outWidth, options.outHeight)
    if (longest !in 1..65_536) return null
    options.inSampleSize = 1
    while (longest > 2048 * options.inSampleSize) options.inSampleSize *= 2
    options.inJustDecodeBounds = false
    val bitmap = resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, options) } ?: return null
    val source = try {
        val width = bitmap.width
        val height = bitmap.height
        if (width !in 1..2048 || height !in 1..2048) return null
        val pixels = IntArray(width * height)
        bitmap.getPixels(pixels, 0, width, 0, 0, width, height)
        RGBLuminanceSource(width, height, pixels)
    } finally {
        bitmap.recycle()
    }
    return decodeQr(source)
}

private fun decodeQr(source: LuminanceSource): String? {
    val reader = QRCodeReader()
    for (input in listOf(source, source.invert())) {
        try {
            return reader.decode(BinaryBitmap(HybridBinarizer(input)), mapOf(DecodeHintType.TRY_HARDER to true)).text
        } catch (_: ReaderException) {
            // Normal for a live frame. Try the opposite polarity before waiting for the next one.
        }
    }
    return null
}
