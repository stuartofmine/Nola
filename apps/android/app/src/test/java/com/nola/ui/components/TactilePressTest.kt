package com.nola.ui.components

import org.junit.Assert.assertEquals
import org.junit.Test

class TactilePressTest {
    @Test
    fun unpressed_returnsIdentityScaleAndAlpha() {
        val (scale, alpha) = resolveTactilePressTargets(
            pressed = false,
            reduceMotion = false,
        )
        assertEquals(1f, scale, 0.0001f)
        assertEquals(1f, alpha, 0.0001f)
    }

    @Test
    fun pressed_appliesControlAndRowDefaults() {
        val (controlScale, controlAlpha) = resolveTactilePressTargets(
            pressed = true,
            reduceMotion = false,
        )
        assertEquals(0.94f, controlScale, 0.0001f)
        assertEquals(0.88f, controlAlpha, 0.0001f)

        val (rowScale, rowAlpha) = resolveTactilePressTargets(
            pressed = true,
            reduceMotion = false,
            pressedScale = NolaMotion.tactileRowScale,
        )
        assertEquals(0.98f, rowScale, 0.0001f)
        assertEquals(0.88f, rowAlpha, 0.0001f)
    }

    @Test
    fun reduceMotion_disablesScaleAndUsesSubtleOpacityFeedback() {
        val (scale, alpha) = resolveTactilePressTargets(
            pressed = true,
            reduceMotion = true,
            pressedScale = 0.93f,
            pressedAlpha = 0.88f,
        )
        assertEquals(1f, scale, 0.0001f)
        assertEquals(NolaMotion.tactileReducedMotionAlpha, alpha, 0.0001f)
    }
}
