// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.data.local.datastore.SavedWebHostProfile
import com.nola.data.local.datastore.WebHostRosterState
import com.nola.data.local.datastore.decodeWebHostRoster
import com.nola.data.local.datastore.encodeWebHostRoster
import com.nola.data.local.datastore.migrateLegacyWebHostProfile
import com.nola.data.local.datastore.removeWebHostFromRoster
import com.nola.data.local.datastore.renameWebHostInRoster
import com.nola.data.local.datastore.selectWebHostInRoster
import com.nola.data.local.datastore.upsertWebHostInRoster
import com.nola.data.remote.api.HostWorkspaceDirectoryEntry
import com.nola.data.remote.api.parseHostWorkspaceDirectoryListing
import com.nola.data.remote.dto.AgentSettingsResponse
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WebHostRosterAndWorkspaceTest {
    @Test
    fun rosterSerializationRoundTrip() {
        val hosts = listOf(
            SavedWebHostProfile(
                id = "host-alpha-0123456789",
                identity = "host-alpha-0123456789",
                displayName = "Mac Studio",
                address = "http://192.168.1.10:8080",
                pin = "",
                lastConnectedAtMs = 1_700_000_000_000L,
                lastWorkspaceRoot = "/Users/dev/projects/nola",
                lastModelNames = listOf("Claude Sonnet", "GPT-4o"),
            ),
            SavedWebHostProfile(
                id = "host-beta-9876543210",
                identity = "host-beta-9876543210",
                displayName = "Linux Box",
                address = "https://host.example.com",
                pin = "aabbcc",
                lastConnectedAtMs = 1_699_000_000_000L,
                lastWorkspaceRoot = "/srv/work",
                lastModelNames = listOf("Gemini 2.5 Pro"),
            ),
        )
        val encoded = encodeWebHostRoster(hosts)
        val decoded = decodeWebHostRoster(encoded)
        assertEquals(hosts, decoded)
        assertTrue(decodeWebHostRoster(null).isEmpty())
        assertTrue(decodeWebHostRoster("not-json").isEmpty())
    }

    @Test
    fun legacySingleHostMigrationProducesValidProfile() {
        val migrated = migrateLegacyWebHostProfile(
            address = "http://192.168.1.42:8080/",
            identity = "host-legacy-1234567890",
            pin = "",
            nowMs = 12345L,
        )
        assertNotNull(migrated)
        assertEquals("host-legacy-1234567890", migrated!!.id)
        assertEquals("host-legacy-1234567890", migrated.identity)
        assertEquals("192.168.1.42:8080", migrated.displayName)
        assertEquals("http://192.168.1.42:8080", migrated.address)
        assertEquals(12345L, migrated.lastConnectedAtMs)
        assertNull(migrateLegacyWebHostProfile("", "", ""))
    }

    @Test
    fun rosterUpsertSwitchRenameAndRemoveLifecycle() {
        val initial = WebHostRosterState()
        val hostA = SavedWebHostProfile(
            id = "host-a-123456789012",
            identity = "host-a-123456789012",
            displayName = "Studio",
            address = "http://10.0.0.10:8080",
            lastConnectedAtMs = 100L,
            lastWorkspaceRoot = "/workspace/a",
            lastModelNames = listOf("Model A"),
        )
        val (s1, savedA) = upsertWebHostInRoster(initial, hostA, makeActive = true)
        assertEquals(1, s1.hosts.size)
        assertEquals(savedA.id, s1.activeHostId)

        val hostB = SavedWebHostProfile(
            id = "host-b-123456789012",
            identity = "host-b-123456789012",
            displayName = "Laptop",
            address = "http://10.0.0.11:8080",
            lastConnectedAtMs = 200L,
        )
        val (s2, savedB) = upsertWebHostInRoster(s1, hostB, makeActive = true)
        assertEquals(2, s2.hosts.size)
        assertEquals(savedB.id, s2.activeHostId)
        assertEquals(savedB.id, s2.hosts.first().id)

        // Upserting existing host merges metadata and avoids duplicates
        val (s3, mergedA) = upsertWebHostInRoster(
            s2,
            SavedWebHostProfile(
                id = "",
                identity = "host-a-123456789012",
                displayName = "",
                address = "http://10.0.0.10:8080",
                lastConnectedAtMs = 300L,
            ),
            makeActive = false,
        )
        assertEquals(2, s3.hosts.size)
        assertEquals("Studio", mergedA.displayName)
        assertEquals("/workspace/a", mergedA.lastWorkspaceRoot)
        assertEquals(listOf("Model A"), mergedA.lastModelNames)
        assertEquals(savedB.id, s3.activeHostId)

        // Rename host B
        val (s4, renamedB) = renameWebHostInRoster(s3, savedB.id, "Work Laptop")
        assertEquals("Work Laptop", renamedB?.displayName)
        assertEquals("Work Laptop", s4.hosts.first { it.id == savedB.id }.displayName)

        // Switch active host back to A
        val s5 = selectWebHostInRoster(s4, savedA.id, nowMs = 500L)
        assertEquals(savedA.id, s5.activeHostId)
        assertEquals(500L, s5.activeHost?.lastConnectedAtMs)

        // Removing non-active host preserves activeHostId
        val s6 = removeWebHostFromRoster(s5, savedB.id)
        assertEquals(1, s6.hosts.size)
        assertEquals(savedA.id, s6.activeHostId)

        // Removing active host clears activeHostId
        val s7 = removeWebHostFromRoster(s6, savedA.id)
        assertTrue(s7.hosts.isEmpty())
        assertNull(s7.activeHostId)
    }

    @Test
    fun hostWorkspaceDirectoryListingParsesAllFields() {
        val rawJson = """
            {
              "path": "/Users/dev/projects",
              "parent": "/Users/dev",
              "entries": [
                { "name": "nola", "path": "/Users/dev/projects/nola", "is_root": false },
                { "name": "shared", "path": "/Users/dev/projects/shared", "is_root": true }
              ],
              "shared_root_dirs": ["/Users/dev/projects", "/Users/dev/docs"],
              "default_workspace_dir": "/Users/dev/projects/nola",
              "is_scratch_workspace": false,
              "recent_workspaces": ["/Users/dev/projects/nola", "/Users/dev/docs"]
            }
        """.trimIndent()
        val listing = parseHostWorkspaceDirectoryListing(rawJson)
        assertEquals("/Users/dev/projects", listing.path)
        assertEquals("/Users/dev", listing.parent)
        assertEquals(
            listOf(
                HostWorkspaceDirectoryEntry("nola", "/Users/dev/projects/nola", isRoot = false),
                HostWorkspaceDirectoryEntry("shared", "/Users/dev/projects/shared", isRoot = true),
            ),
            listing.entries,
        )
        assertEquals(listOf("/Users/dev/projects", "/Users/dev/docs"), listing.sharedRootDirs)
        assertEquals("/Users/dev/projects/nola", listing.defaultWorkspaceDir)
        assertFalse(listing.isScratchWorkspace)
        assertEquals(listOf("/Users/dev/projects/nola", "/Users/dev/docs"), listing.recentWorkspaces)
    }

    @Test
    fun agentSettingsResponseParsesWorkspaceFields() {
        val json = Json { ignoreUnknownKeys = true }
        val payload = """
            {
              "workspace_root": "/tmp/nola-scratch",
              "default_workspace_dir": "/Users/dev/work",
              "shared_root_dirs": ["/Users/dev/work"],
              "is_scratch_workspace": true,
              "recent_workspaces": ["/Users/dev/work/app"]
            }
        """.trimIndent()
        val settings = json.decodeFromString<AgentSettingsResponse>(payload)
        assertEquals("/tmp/nola-scratch", settings.workspaceRoot)
        assertEquals("/Users/dev/work", settings.defaultWorkspaceDir)
        assertEquals(listOf("/Users/dev/work"), settings.sharedRootDirs)
        assertTrue(settings.isScratchWorkspace)
        assertEquals(listOf("/Users/dev/work/app"), settings.recentWorkspaces)
    }
}
