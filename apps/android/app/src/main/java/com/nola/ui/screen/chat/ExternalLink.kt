package com.nola.ui.screen.chat

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import com.nola.R
import com.nola.data.local.CorePresentationPolicy
import java.net.URI
import java.util.Locale

/** What a model writes gives no access to the files and providers of this device. */
internal fun isExternalLink(uri: String): Boolean = runCatching {
    val target = URI(uri)
    target.scheme?.lowercase(Locale.ROOT) in CorePresentationPolicy.externalWebSchemes &&
        !target.host.isNullOrBlank() && target.rawUserInfo == null && target.port <= 65535
}.getOrDefault(false)

internal fun openExternalLink(context: Context, uri: String, title: String) {
    if (!isExternalLink(uri)) return
    runCatching { context.startActivity(Intent.createChooser(Intent(Intent.ACTION_VIEW, Uri.parse(uri)), title)) }
        .onFailure { Toast.makeText(context, R.string.common_open_link_failed, Toast.LENGTH_SHORT).show() }
}
