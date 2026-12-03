// SPDX-License-Identifier: Apache-2.0
package com.nola.core

import com.nola.R
import com.nola.data.remote.api.WebHostStatusException
import com.nola.ui.screen.models.resolveWebHostConnectionMessage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CanonicalErrorTest {
    private val fakeStrings: (Int) -> String = { resId ->
        when (resId) {
            R.string.models_error_host_unauthorized -> "unauthorized"
            R.string.models_error_host_unreachable -> "unreachable"
            R.string.models_error_host_timeout -> "timeout"
            R.string.models_error_host_generic -> "generic"
            R.string.models_error_host_pairing_failed -> "pairing_failed"
            else -> "res:$resId"
        }
    }

    @Test
    fun parsesAllErrorCategoryAndRecoveryActionWireValues() {
        for (category in ErrorCategory.entries) {
            assertEquals(category, ErrorCategory.fromWireValue(category.wireValue))
            assertEquals(category, ErrorCategory.fromWireValue("  ${category.wireValue.uppercase()}  "))
        }
        assertNull(ErrorCategory.fromWireValue(null))
        assertNull(ErrorCategory.fromWireValue(""))
        assertNull(ErrorCategory.fromWireValue("unknown_category"))

        for (action in RecoveryAction.entries) {
            assertEquals(action, RecoveryAction.fromWireValue(action.wireValue))
            assertEquals(action, RecoveryAction.fromWireValue(" ${action.wireValue.uppercase()} "))
        }
        assertNull(RecoveryAction.fromWireValue(null))
        assertNull(RecoveryAction.fromWireValue(""))
        assertNull(RecoveryAction.fromWireValue("unknown_action"))
    }

    @Test
    fun parsesErrorDetailFirstOverStructuredError() {
        val raw = """
            {
              "request_id": "req-top-1",
              "error": {
                "code": "legacy_code",
                "category": "internal",
                "message": "Legacy message"
              },
              "error_detail": {
                "schema_version": 1,
                "code": "rate_limited",
                "category": "rate_limit",
                "retryable": true,
                "recovery_action": "wait_and_retry",
                "user_message": "Too many requests. Please wait.",
                "debug_detail": "provider quota bucket exhausted",
                "retry_after_ms": 4500,
                "http_status": 429
              }
            }
        """.trimIndent()

        val parsed = CanonicalErrorParser.parseFromJson(raw, httpStatus = 500)
        assertNotNull(parsed)
        assertEquals(1, parsed!!.schemaVersion)
        assertEquals("rate_limited", parsed.code)
        assertEquals(ErrorCategory.RATE_LIMIT, parsed.category)
        assertTrue(parsed.retryable)
        assertEquals(RecoveryAction.WAIT_AND_RETRY, parsed.recoveryAction)
        assertEquals("Too many requests. Please wait.", parsed.userMessage)
        assertEquals("provider quota bucket exhausted", parsed.debugDetail)
        assertEquals(4500L, parsed.retryAfterMs)
        assertEquals(429, parsed.httpStatus)
        assertEquals("req-top-1", parsed.requestId)
    }

    @Test
    fun parsesStructuredErrorObjectWhenErrorDetailAbsent() {
        val raw = """
            {
              "error": {
                "code": "conversation_busy",
                "category": "conflict",
                "recovery_action": "cancel_active_turn",
                "message": "A turn is already running."
              }
            }
        """.trimIndent()

        val parsed = CanonicalErrorParser.parseFromJson(raw, httpStatus = 409)
        assertNotNull(parsed)
        assertEquals(CANONICAL_ERROR_SCHEMA_VERSION, parsed!!.schemaVersion)
        assertEquals("conversation_busy", parsed.code)
        assertEquals(ErrorCategory.CONFLICT, parsed.category)
        assertFalse(parsed.retryable)
        assertEquals(RecoveryAction.CANCEL_ACTIVE_TURN, parsed.recoveryAction)
        assertEquals("A turn is already running.", parsed.userMessage)
        assertEquals(409, parsed.httpStatus)
        assertNull(parsed.debugDetail)
        assertNull(parsed.retryAfterMs)
    }

    @Test
    fun returnsNullCleanlyOnNonJsonOrUnstructuredBodies() {
        assertNull(CanonicalErrorParser.parseFromJson(""))
        assertNull(CanonicalErrorParser.parseFromJson("<html>502 Bad Gateway</html>", httpStatus = 502))
        assertNull(CanonicalErrorParser.parseFromJson("{not valid json", httpStatus = 500))
        assertNull(CanonicalErrorParser.parseFromJson("""["array"]""", httpStatus = 400))
        assertNull(CanonicalErrorParser.parseFromJson("""{"error": "plain string error"}""", httpStatus = 400))
        assertNull(CanonicalErrorParser.parseFromJson("""{"ok": true}""", httpStatus = 200))
    }

    @Test
    fun webHostStatusExceptionPrefersCanonicalUserMessageAndPreservesLegacyDefault() {
        val legacy = WebHostStatusException(401, "unauthorized")
        assertNull(legacy.canonicalError)
        assertEquals("Web Host request failed (401): unauthorized", legacy.message)

        val canonical = CanonicalError(
            code = "unauthorized",
            category = ErrorCategory.AUTH,
            userMessage = "Access token expired.",
            httpStatus = 401,
        )
        val withCanonical = WebHostStatusException(401, "unauthorized", canonicalError = canonical)
        assertEquals(canonical, withCanonical.canonicalError)
        assertEquals("Access token expired.", withCanonical.message)
    }

    @Test
    fun webHostConnectionPresentationInspectsCanonicalCategoryBeforeLegacyHeuristics() {
        val authOn500 = WebHostStatusException(
            statusCode = 500,
            errorCode = "token_rejected",
            canonicalError = CanonicalError(
                code = "token_rejected",
                category = ErrorCategory.AUTH,
                userMessage = "Token rejected",
            ),
        )
        assertEquals("unauthorized", resolveWebHostConnectionMessage(authOn500, resolveString = fakeStrings))

        val networkOn401 = WebHostStatusException(
            statusCode = 401,
            errorCode = "host_unreachable",
            canonicalError = CanonicalError(
                code = "host_unreachable",
                category = ErrorCategory.NETWORK,
                userMessage = "Relay down",
            ),
        )
        assertEquals("unreachable", resolveWebHostConnectionMessage(networkOn401, resolveString = fakeStrings))

        val networkTimeout = WebHostStatusException(
            statusCode = 504,
            errorCode = "request_timeout",
            canonicalError = CanonicalError(
                code = "request_timeout",
                category = ErrorCategory.NETWORK,
                userMessage = "Timed out",
            ),
        )
        assertEquals("timeout", resolveWebHostConnectionMessage(networkTimeout, resolveString = fakeStrings))

        val rateLimit = WebHostStatusException(
            statusCode = 429,
            errorCode = "rate_limited",
            canonicalError = CanonicalError(
                code = "rate_limited",
                category = ErrorCategory.RATE_LIMIT,
                userMessage = "Rate limit exceeded; retry shortly.",
            ),
        )
        assertEquals(
            "Rate limit exceeded; retry shortly.",
            resolveWebHostConnectionMessage(rateLimit, resolveString = fakeStrings),
        )

        val upstream = WebHostStatusException(
            statusCode = 502,
            errorCode = "upstream_error",
            canonicalError = CanonicalError(
                code = "upstream_error",
                category = ErrorCategory.UPSTREAM,
                userMessage = "Upstream provider returned 502.",
            ),
        )
        assertEquals(
            "Upstream provider returned 502.",
            resolveWebHostConnectionMessage(upstream, resolveString = fakeStrings),
        )

        val conflict = WebHostStatusException(
            statusCode = 409,
            errorCode = "conversation_busy",
            canonicalError = CanonicalError(
                code = "conversation_busy",
                category = ErrorCategory.CONFLICT,
                userMessage = "Another turn is active.",
            ),
        )
        assertEquals(
            "Another turn is active.",
            resolveWebHostConnectionMessage(conflict, resolveString = fakeStrings),
        )

        val legacyUnauthorized = WebHostStatusException(401, "unauthorized")
        assertEquals("unauthorized", resolveWebHostConnectionMessage(legacyUnauthorized, resolveString = fakeStrings))
    }
}
