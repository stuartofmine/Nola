// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.generative

import com.nola.data.local.UiNodeSnapshot
import com.nola.data.local.UiSnapshot
import com.nola.data.local.UiSurfaceIdentity
import com.nola.data.local.UiSurfaceOwner
import com.nola.data.local.UiSurfacePhase
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneOffset

class GenerativeUiFixesTest {

    private fun node(
        id: String,
        component: String,
        slots: Map<String, List<String>> = emptyMap(),
    ): UiNodeSnapshot = UiNodeSnapshot(
        instance_id = id,
        component_id = id,
        component = component,
        props = emptyMap(),
        slots = slots,
        bindings = emptyMap(),
        actions = emptyMap(),
        validation_errors = emptyList(),
    )

    private fun snapshot(nodes: Map<String, UiNodeSnapshot>): UiSnapshot = UiSnapshot(
        identity = UiSurfaceIdentity(
            owner = UiSurfaceOwner("", "c1", "", "", "", "", ""),
            surface_id = "s1",
            generation = 1L,
        ),
        revision = 1L,
        catalog_id = "cat",
        catalog_digest = "dig",
        phase = UiSurfacePhase.Ready,
        root_instance_id = nodes.keys.firstOrNull(),
        nodes = nodes,
        summary = "",
    )

    @Test
    fun containsTabsDescendantDetectsDirectNestedAndCyclicGraphs() {
        val noTabs = snapshot(
            mapOf(
                "row" to node("row", "Row", mapOf("children" to listOf("t1", "b1"))),
                "t1" to node("t1", "Text"),
                "b1" to node("b1", "Button"),
            ),
        )
        assertFalse(containsTabsDescendant(listOf("t1", "b1"), noTabs))

        val directTabs = snapshot(
            mapOf(
                "row" to node("row", "Row", mapOf("children" to listOf("tabs"))),
                "tabs" to node("tabs", "Tabs"),
            ),
        )
        assertTrue(containsTabsDescendant(listOf("tabs"), directTabs))

        val nestedTabs = snapshot(
            mapOf(
                "row" to node("row", "Row", mapOf("children" to listOf("col"))),
                "col" to node("col", "Column", mapOf("children" to listOf("card"))),
                "card" to node("card", "Card", mapOf("child" to listOf("tabs"))),
                "tabs" to node("tabs", "Tabs"),
            ),
        )
        assertTrue(containsTabsDescendant(listOf("col"), nestedTabs))

        val cyclic = snapshot(
            mapOf(
                "a" to node("a", "Column", mapOf("children" to listOf("b"))),
                "b" to node("b", "Column", mapOf("children" to listOf("a"))),
            ),
        )
        assertFalse(containsTabsDescendant(listOf("a"), cyclic))
    }

    @Test
    fun parseIsoDateBoundMillisParsesDatesAndTimestamps() {
        val utc = ZoneOffset.UTC
        assertEquals(
            Instant.parse("2026-05-01T10:30:00Z").toEpochMilli(),
            parseIsoDateBoundMillis("2026-05-01T10:30:00Z", isMax = false, zoneId = utc),
        )
        assertEquals(
            Instant.parse("2026-05-01T02:30:00Z").toEpochMilli(),
            parseIsoDateBoundMillis("2026-05-01T10:30:00+08:00", isMax = true, zoneId = utc),
        )
        assertEquals(
            LocalDate.of(2026, 5, 1).atStartOfDay(utc).toInstant().toEpochMilli(),
            parseIsoDateBoundMillis("2026-05-01", isMax = false, zoneId = utc),
        )
        assertEquals(
            LocalDate.of(2026, 5, 1).atTime(LocalTime.MAX).atZone(utc).toInstant().toEpochMilli(),
            parseIsoDateBoundMillis("2026-05-01", isMax = true, zoneId = utc),
        )
        assertNull(parseIsoDateBoundMillis(null, isMax = false, zoneId = utc))
        assertNull(parseIsoDateBoundMillis("   ", isMax = false, zoneId = utc))
        assertNull(parseIsoDateBoundMillis("not-a-date", isMax = false, zoneId = utc))
    }
}
