// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.domain.model

/** How Nola answers in every chat: one of the styles of Core, and what the person wrote for all chats. */
data class Answering(val style: String = "", val styles: List<Style> = emptyList(), val instructions: String = "") {
    data class Style(val id: String, val name: String)
}
