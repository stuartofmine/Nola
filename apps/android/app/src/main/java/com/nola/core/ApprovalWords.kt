// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/** What a person reads before they allow a tool. [explanation] is what the reason adds to the question, if anything. */
data class ApprovalWords(val title: String, val explanation: String?, val highRisk: Boolean)

/** Core writes the words, so every client asks the same question. [label] is the name of the tool in this app. */
fun approvalWords(tool: String, label: String, reason: String, arguments: String, language: String): ApprovalWords {
    val request = buildJsonObject {
        put("tool", tool); put("label", label); put("reason", reason); put("arguments", arguments); put("locale", language)
    }
    val answer = if (AgentCoreNative.isLoaded) AgentCoreNative.nativeApprovalWords(request.toString().encodeToByteArray()) else null
    val words = answer?.let { Json.parseToJsonElement(it.decodeToString()).jsonObject }
        ?: return ApprovalWords(label, reason.ifBlank { null }, false)
    return ApprovalWords(
        title = words["title"]?.jsonPrimitive?.contentOrNull ?: label,
        explanation = words["explanation"]?.jsonPrimitive?.contentOrNull,
        highRisk = words["risk_level"]?.jsonPrimitive?.contentOrNull == "high",
    )
}
