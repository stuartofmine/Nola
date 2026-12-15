package com.nola.ui.screen.chat

import com.nola.data.local.CorePresentationPolicy
import java.net.URI
import java.util.Locale

/** A model-visible source descriptor grants no access to device files/providers. */
internal fun isExternalAnswerSource(uri: String): Boolean = runCatching {
    val target = URI(uri)
    target.scheme?.lowercase(Locale.ROOT) in CorePresentationPolicy.externalWebSchemes &&
        !target.host.isNullOrBlank() && target.rawUserInfo == null && target.port <= 65535
}.getOrDefault(false)
