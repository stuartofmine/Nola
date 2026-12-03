// SPDX-License-Identifier: Apache-2.0
package com.nola.data.remote

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LanHostDiscoveryTest {

    @Test
    fun parsesValidLanHostAndTxtAttributes() {
        val host = LanHostDiscoveryParser.parse(
            serviceName = "MacBook-Pro-Nola",
            hostAddress = "192.168.1.42",
            port = 5001,
            attributes = mapOf(
                "host_id" to "host-abc-123".toByteArray(),
                "name" to "Alex's MacBook Pro".toByteArray(),
                "tailcat" to "1".toByteArray(),
                "v" to "1".toByteArray()
            )
        )

        requireNotNull(host)
        assertEquals("host-abc-123", host.id)
        assertEquals("MacBook-Pro-Nola", host.serviceName)
        assertEquals("Alex's MacBook Pro", host.displayName)
        assertEquals("host-abc-123", host.hostId)
        assertEquals("http://192.168.1.42:5001", host.origin)
        assertEquals(5001, host.port)
        assertTrue(host.tailcatAvailable)
        assertEquals("1", host.protocolVersion)
    }

    @Test
    fun fallsBackToServiceNameWhenHostIdAndNameMissing() {
        val host = LanHostDiscoveryParser.parse(
            serviceName = "Studio-Mac",
            hostAddress = "10.0.0.15",
            port = 8443,
            attributes = emptyMap()
        )

        requireNotNull(host)
        assertEquals("Studio-Mac", host.id)
        assertEquals("Studio-Mac", host.displayName)
        assertNull(host.hostId)
        assertEquals("http://10.0.0.15:8443", host.origin)
        assertFalse(host.tailcatAvailable)
        assertNull(host.protocolVersion)
    }

    @Test
    fun rejectsUnspecifiedLinkLocalLoopbackPublicAndMalformedHosts() {
        val attrs = mapOf("host_id" to "host-1".toByteArray())

        // Unspecified / wildcard
        assertNull(LanHostDiscoveryParser.parse("svc", "0.0.0.0", 5001, attrs))
        assertNull(LanHostDiscoveryParser.parse("svc", "::", 5001, attrs))
        // Link-local APIPA (169.254.x.x)
        assertNull(LanHostDiscoveryParser.parse("svc", "169.254.10.20", 5001, attrs))
        // Loopback
        assertNull(LanHostDiscoveryParser.parse("svc", "127.0.0.1", 5001, attrs))
        assertNull(LanHostDiscoveryParser.parse("svc", "::1", 5001, attrs))
        assertNull(LanHostDiscoveryParser.parse("svc", "localhost", 5001, attrs))
        // Public IPv4
        assertNull(LanHostDiscoveryParser.parse("svc", "8.8.8.8", 5001, attrs))
        // Invalid ports
        assertNull(LanHostDiscoveryParser.parse("svc", "192.168.1.10", 0, attrs))
        assertNull(LanHostDiscoveryParser.parse("svc", "192.168.1.10", 70000, attrs))
        // Injection attempts
        assertNull(LanHostDiscoveryParser.parse("svc", "user@192.168.1.10", 5001, attrs))
        assertNull(LanHostDiscoveryParser.parse("svc", "192.168.1.10/evil", 5001, attrs))
        assertNull(LanHostDiscoveryParser.parse("svc", null, 5001, attrs))
    }

    @Test
    fun acceptsRfc1918SubnetsAndDotLocalHostname() {
        assertEquals(
            "http://172.16.5.20:5001",
            LanHostDiscoveryParser.parse("svc", "172.16.5.20", 5001, emptyMap())?.origin
        )
        assertEquals(
            "http://studio-mac.local:5001",
            LanHostDiscoveryParser.parse("svc", "studio-mac.local.", 5001, emptyMap())?.origin
        )
        assertEquals(
            "http://[fd00::1234]:5001",
            LanHostDiscoveryParser.parse("svc", "fd00::1234%wlan0", 5001, emptyMap())?.origin
        )
    }

    @Test
    fun ignoresAccessTokenInTxtRecords() {
        val host = LanHostDiscoveryParser.parse(
            serviceName = "Mac-Host",
            hostAddress = "192.168.1.55",
            port = 5001,
            attributes = mapOf(
                "host_id" to "host-secure".toByteArray(),
                "access_token" to "super-secret-token-should-never-be-trusted".toByteArray(),
                "token" to "another-secret".toByteArray()
            )
        )

        requireNotNull(host)
        assertFalse(host.toString().contains("super-secret-token"))
        assertFalse(host.toString().contains("another-secret"))
    }

    @Test
    fun registryUpsertsUpdatesAndPrunesStaleHosts() {
        val registry = LanHostDiscoveryRegistry()
        val hostA = LanHostDiscoveryParser.parse(
            serviceName = "Nola-A",
            hostAddress = "192.168.1.10",
            port = 5001,
            attributes = mapOf("host_id" to "id-a".toByteArray(), "name" to "Zeta Host".toByteArray())
        )!!
        val hostB = LanHostDiscoveryParser.parse(
            serviceName = "Nola-B",
            hostAddress = "192.168.1.11",
            port = 5001,
            attributes = mapOf("host_id" to "id-b".toByteArray(), "name" to "Alpha Host".toByteArray())
        )!!

        registry.upsert(hostA)
        registry.upsert(hostB)
        assertEquals(listOf("Alpha Host", "Zeta Host"), registry.hosts.value.map { it.displayName })

        // Prune lost service
        registry.removeByServiceName("Nola-B")
        assertEquals(listOf("Zeta Host"), registry.hosts.value.map { it.displayName })

        // Clear on stop
        registry.clear()
        assertTrue(registry.hosts.value.isEmpty())
    }
}
