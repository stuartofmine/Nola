// SPDX-License-Identifier: Apache-2.0
package com.nola.data.local

import kotlinx.serialization.json.*
import org.junit.Assert.assertThrows
import org.junit.Test

class ApplicationReceiptValidationTest {
    @Test
    fun definiteRejectionsKeepTheirIdentityAndMalformedReceiptsStayPending() {
        val request = buildJsonObject { put("protocol_version", 1); put("client_id", "client"); put("request_id", "request") }
        val base = buildJsonObject {
            put("code", "mcp_revision_conflict"); put("message", "Reload this endpoint"); put("recoverable", false)
        }
        val canonical = JsonObject(base + buildJsonObject {
            put("schema_version", 1); put("category", "conflict"); put("retryable", false)
            put("recovery_action", "refresh_state"); put("user_message", "Reload this endpoint")
        })
        fun receipt(error: JsonObject) = JsonObject(request + buildJsonObject {
            put("received_at", "now"); put("completed_at", "now"); put("status", "rejected"); put("error", error)
        })
        for (error in listOf(base, canonical)) ApplicationReceiptValidation.validate(request, receipt(error))
        val malformed = listOf(JsonObject(canonical - "message"), JsonObject(canonical - "category"),
            JsonObject(canonical + ("retryable" to JsonPrimitive("false"))), JsonObject(canonical + ("schema_version" to JsonPrimitive(2))))
        for (error in malformed) assertThrows(ApplicationSubmissionJournal.PendingSubmission::class.java) {
            ApplicationReceiptValidation.validate(request, receipt(error))
        }
        assertThrows(ApplicationSubmissionJournal.PendingSubmission::class.java) {
            ApplicationReceiptValidation.validate(request, JsonObject(receipt(canonical) + ("request_id" to JsonPrimitive("other"))))
        }
    }
}
