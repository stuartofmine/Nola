package com.nola.util

import org.junit.Assert.assertEquals
import org.junit.Test

class DiagnosticLogPolicyTest {
    @Test
    fun normalLevelPersistsAndDebugDoesNotSurviveExpiryOrRestart() {
        var stored: String? = null
        var now = 12L
        fun policy() = DiagnosticLogPolicy({ stored }, { stored = it }, { now })
        val active = policy()
        assertEquals(DiagnosticLevel.WARN, active.effectiveLevel())
        active.select(DiagnosticLevel.INFO)
        active.select(DiagnosticLevel.DEBUG)
        now += 30 * 60 * 1000L - 1
        assertEquals(DiagnosticLevel.DEBUG, active.effectiveLevel())
        assertEquals(DiagnosticLevel.INFO, policy().effectiveLevel())
        now++
        assertEquals(DiagnosticLevel.INFO, active.effectiveLevel())
        active.select(DiagnosticLevel.DEBUG)
        active.select(DiagnosticLevel.ERROR)
        assertEquals(DiagnosticLevel.ERROR, active.effectiveLevel())
    }
}
