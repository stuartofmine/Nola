// SPDX-License-Identifier: Apache-2.0
import Foundation
import XCTest
@testable import Nola

final class AppleLanHostDiscoveryTests: XCTestCase {
    func testPrioritizeAddressesPlacesRfc1918AheadOfLinkLocalAndOrdersEnInterfaces() {
        let candidates: [(interface: String, address: String)] = [
            (interface: "en3", address: "169.254.12.34"),
            (interface: "en2", address: "192.168.1.50"),
            (interface: "bridge0", address: "192.168.2.1"),
            (interface: "en0", address: "192.168.1.20"),
            (interface: "en10", address: "10.0.0.9"),
            (interface: "en1", address: "169.254.1.1"),
            (interface: "lo0", address: "127.0.0.1"),
        ]

        let prioritized = MacHostAdvertisedAddress.prioritizeAddresses(candidates)
        XCTAssertEqual(
            prioritized,
            [
                "192.168.1.20",  // en0 RFC1918
                "192.168.1.50",  // en2 RFC1918
                "10.0.0.9",      // en10 RFC1918
                "192.168.2.1",   // bridge0 RFC1918
                "169.254.1.1",   // en1 link-local
                "169.254.12.34", // en3 link-local
            ]
        )
    }

    func testParseDiscoveredHostExtractsTxtAndValidatesOrigin() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        let host = AppleLanHostBrowser.parseDiscoveredHost(
            serviceName: "Mac-Studio",
            txtRecord: [
                "host_id": "host-1234",
                "name": "Studio Mac",
                "tailcat": "1",
                "v": "1",
                "access_token": "must-never-be-trusted",
            ],
            resolvedHost: "192.168.1.88",
            port: 5001,
            now: now
        )

        XCTAssertNotNil(host)
        XCTAssertEqual(host?.id, "host-1234")
        XCTAssertEqual(host?.serviceName, "Mac-Studio")
        XCTAssertEqual(host?.displayName, "Studio Mac")
        XCTAssertEqual(host?.hostId, "host-1234")
        XCTAssertEqual(host?.origin.absoluteString, "http://192.168.1.88:5001")
        XCTAssertEqual(host?.port, 5001)
        XCTAssertEqual(host?.tailcatAvailable, true)
        XCTAssertEqual(host?.protocolVersion, "1")
        XCTAssertEqual(host?.lastSeenAt, now)
    }

    func testParseDiscoveredHostRejectsUnspecifiedLoopbackAndPublicAddresses() {
        let txt = ["host_id": "host-1"]
        XCTAssertNil(AppleLanHostBrowser.parseDiscoveredHost(serviceName: "svc", txtRecord: txt, resolvedHost: "0.0.0.0", port: 5001))
        XCTAssertNil(AppleLanHostBrowser.parseDiscoveredHost(serviceName: "svc", txtRecord: txt, resolvedHost: "127.0.0.1", port: 5001))
        XCTAssertNil(AppleLanHostBrowser.parseDiscoveredHost(serviceName: "svc", txtRecord: txt, resolvedHost: "8.8.8.8", port: 5001))
        XCTAssertNil(AppleLanHostBrowser.parseDiscoveredHost(serviceName: "svc", txtRecord: txt, resolvedHost: "192.168.1.10", port: 0))
    }
}
