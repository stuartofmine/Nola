// SPDX-License-Identifier: AGPL-3.0-only
import AppKit
import AuthenticationServices
import Combine
import CoreImage.CIFilterBuiltins
import SwiftUI

nonisolated struct MacConnRelayNodeHealth: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let url: String
    let connected: Bool
    let last_error: String?
}

nonisolated struct MacConnRelayAccountPayload: Decodable, Equatable, Sendable {
    let linked: Bool
    let room_id: String?
    let linked_at_ms: Int64?
    let account_label: String?
    let portal_origin: String?
    let portal_url: String?
}

nonisolated struct MacConnRelayTrafficPayload: Decodable, Equatable, Sendable {
    let day_utc8: String?
    let today_tx_bytes: UInt64
    let today_rx_bytes: UInt64
    let today_total_bytes: UInt64
    let session_tx_bytes: UInt64
    let session_rx_bytes: UInt64
    let official_daily_limit_bytes: UInt64
    let usage_ratio: Double?
    let severity: String?
}

nonisolated struct MacConnRelayStatusPayload: Decodable, Equatable, Sendable {
    let ok: Bool
    let enabled: Bool
    let room_id: String
    let relays: [String]
    let using_official_relays: Bool?
    let app_url: String?
    let relay_health: [MacConnRelayNodeHealth]
    var paired_devices: [AppleRelayDevice]
    let account: MacConnRelayAccountPayload?
    let traffic: MacConnRelayTrafficPayload?

    /// Authoritative official-relay classification from Core (falls back to domain check for older hosts).
    var isOfficialRelays: Bool {
        if let using_official_relays { return using_official_relays }
        guard !relays.isEmpty else { return true }
        return relays.allSatisfy { raw in
            guard let host = URL(string: raw.trimmingCharacters(in: .whitespacesAndNewlines))?.host?.lowercased() else { return false }
            return host == "relay.nola.top" || host.hasSuffix(".relay.nola.top")
        }
    }

    static let portalOrigin = "https://account.nola.top"

    var accountPortal: URL? {
        let origin = Self.portalOrigin
        guard account?.portal_origin == nil || account?.portal_origin == origin,
              account?.portal_url == nil || account?.portal_url == origin || account?.portal_url == origin + "/" else { return nil }
        return URL(string: origin + "/")
    }

    var isLinked: Bool {
        isOfficialRelays && account?.linked == true && account?.room_id == room_id
    }

    func validated() throws -> Self {
        guard ok, !room_id.isEmpty, paired_devices.allSatisfy({ !$0.id.isEmpty }),
              Set(paired_devices.map(\.id)).count == paired_devices.count else {
            throw URLError(.badServerResponse)
        }
        return self
    }
}

nonisolated struct MacConnRelayPairPayload: Decodable, Equatable, Sendable {
    let ok: Bool
    let device_id: String
    let role: String
    let room_id: String
    let pairing_url: String
    let expires_at_sec: TimeInterval
}

/// The local server owns access. This model keeps only the current view's
/// invitation and drops late responses if the managed host has been replaced.
@MainActor
@Observable
final class MacConnectionSharing {
    private nonisolated struct Receipt: Decodable, Sendable {
        let ok: Bool
        let revoked: Bool?
        let device_id: String?
        let rotated: Bool?
        let room_id: String?
    }

    let info: MacManagedNolaServerInfo
    let worker: AppleWorkerPairing
    private let endpoint: AppleRemoteHostEndpoint
    private let localAdminEndpoint: AppleRemoteHostEndpoint
    private var revision = 0
    private var refreshing = false
    private(set) var status: MacConnRelayStatusPayload?
    private(set) var mobile: MacConnRelayPairPayload? {
        didSet { mobileCode = mobile.flatMap { Self.qrCode($0.pairing_url) } }
    }
    private(set) var mobileCode: CGImage?
    private(set) var mobilePairedID: String?
    private(set) var mobileExpired = false
    private(set) var busy = false
    private(set) var readFailed = false
    private(set) var actionFailed = false
    private(set) var noticeKey: String?
    var mutating: Bool { busy || worker.mutating || pendingLink != nil }
    var ready: Bool { status != nil && !readFailed && !mutating }
    var waiting: Bool { mobile != nil || worker.invitation != nil || worker.relayInvitation != nil }
    var canShareMobile: Bool {
        guard let mobile, mobile.expires_at_sec > Date.now.timeIntervalSince1970 else { return false }
        return canShareRelay(id: mobile.device_id, role: "mobile")
    }

    func canShareLANWorker(_ id: String) -> Bool {
        worker.invitation?.localOnly == false && worker.canShareLAN(id)
    }

    func canShareRelayWorker(_ id: String) -> Bool {
        guard let invite = worker.relayInvitation, invite.deviceID == id, invite.deadline > .now else { return false }
        return canShareRelay(id: id, role: "worker")
    }

    private func canShareRelay(id: String, role: String) -> Bool {
        guard !readFailed, let status, status.enabled, status.relay_health.contains(where: \.connected) else { return false }
        return status.paired_devices.contains { $0.id == id && $0.role == role && !$0.expired && !$0.bound }
    }

    init(info: MacManagedNolaServerInfo) {
        self.info = info
        endpoint = AppleRemoteHostEndpoint(baseURL: info.origin, token: info.accessToken, clientName: "NolaMac", useMobilePrefix: false)
        let loopbackURL = info.origin.port.flatMap { URL(string: "http://127.0.0.1:\($0)") } ?? info.origin
        localAdminEndpoint = AppleRemoteHostEndpoint(baseURL: loopbackURL, token: info.accessToken, clientName: "NolaMac", useMobilePrefix: false)
        worker = AppleWorkerPairing(client: endpoint, relayClient: localAdminEndpoint)
    }

    // Keep a single module-resolution bitmap for the lifetime of this invitation.
    private static func qrCode(_ link: String) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(link.utf8)
        filter.correctionLevel = "L"
        guard let grid = filter.outputImage else { return nil }
        return CIContext(options: [.cacheIntermediates: false]).createCGImage(grid, from: grid.extent)
    }

    func expireMobileIfNeeded() {
        guard let mobile, mobile.expires_at_sec <= Date.now.timeIntervalSince1970 else { return }
        self.mobile = nil
        mobileExpired = true
    }

    private func apply(_ value: MacConnRelayStatusPayload) {
        let relaysChanged = status.map { $0.relays != value.relays } ?? false
        let addressChanged = relaysChanged || (status != nil && status?.app_url != value.app_url)
        if status != value { status = value }
        readFailed = false
        if let mobile {
            let row = value.paired_devices.first { $0.id == mobile.device_id }
            if row == nil || row?.expired == true || row?.bound == true || mobile.room_id != value.room_id {
                mobileExpired = row?.expired != false || mobile.room_id != value.room_id
                mobilePairedID = mobileExpired ? nil : row?.id
                self.mobile = nil
            } else if addressChanged {
                // The URL encodes the original endpoints. Never display an old code
                // as ready on a new route or silently revoke the user's invitation.
                self.mobile = nil
                noticeKey = "connections.share.addressChanged"
            }
        }
        if let mobilePairedID, !value.paired_devices.contains(where: { $0.id == mobilePairedID && $0.bound && !$0.expired }) {
            self.mobilePairedID = nil
        }
        worker.applyRelayDevices(value.paired_devices)
        if relaysChanged, let invite = worker.relayInvitation {
            worker.forgetRelay(invite.deviceID)
            noticeKey = "connections.share.addressChanged"
        }
    }

    func refresh(includeWorker: Bool = true) async {
        expireMobileIfNeeded()
        guard !mutating, !refreshing else { return }
        refreshing = true
        let current = revision
        defer { if current == revision { refreshing = false } }
        let refreshLAN = includeWorker || worker.invitation != nil
        async let lan: Void = refreshLAN ? worker.refresh() : ()
        do {
            let value = try await AppleRemoteHostHTTP.sendDecodable(
                MacConnRelayStatusPayload.self, endpoint: endpoint, url: endpoint.url(path: "relay/status"), timeout: 10
            )
            guard current == revision, !Task.isCancelled else { return }
            apply(try value.validated())
        } catch {
            if current == revision && !Task.isCancelled { readFailed = true }
        }
        await lan
    }

    private func change(_ action: () async throws -> Void) async {
        guard !mutating else { return }
        revision &+= 1
        refreshing = false
        busy = true
        actionFailed = false
        noticeKey = nil
        do { try await action() }
        catch { actionFailed = true }
        busy = false
        await refresh(includeWorker: mobile == nil)
    }

    private nonisolated struct AccountLink: Decodable, Sendable {
        let proof: String
        let nonce: String?
        let expires_at_sec: Int64?
        let portal_origin: String?
        let authorize_url: String?
    }

    private struct PendingLink {
        let room: String
        let nonce: String
        let expires: Int64
        let authentication: Task<URL, Error>
    }

    private var pendingLink: PendingLink?
    @ObservationIgnored private var linkGeneration = 0

    func cancelAccountLink() {
        linkGeneration &+= 1
        pendingLink?.authentication.cancel()
        pendingLink = nil
    }

    func linkAccount(_ session: WebAuthenticationSession) async {
        guard ready, let status, status.isOfficialRelays, !status.isLinked,
              status.accountPortal != nil, info.origin.port != nil else { return }
        let room = status.room_id
        let generation = linkGeneration
        var authentication: Task<URL, Error>?
        await change {
            let link = try await AppleRemoteHostHTTP.sendDecodable(
                AccountLink.self, endpoint: localAdminEndpoint, url: localAdminEndpoint.url(path: "relay/account-link"),
                method: "POST", timeout: 10, jsonBody: ["mode": "mac"], encryptBody: true
            )
            guard generation == linkGeneration, !Task.isCancelled else { return }
            let parts = link.proof.split(separator: ".", omittingEmptySubsequences: false)
            let origin = MacConnRelayStatusPayload.portalOrigin
            guard parts.count == 4, parts[0] == room, !parts[2].isEmpty, !parts[3].isEmpty,
                  let expires = Int64(parts[1]), Double(expires) > Date.now.timeIntervalSince1970,
                  link.expires_at_sec == nil || link.expires_at_sec == expires,
                  link.nonce == nil || link.nonce == String(parts[2]),
                  link.portal_origin == nil || link.portal_origin == origin,
                  let url = URL(string: link.authorize_url ?? (origin + "/#mac=" + link.proof)),
                  var components = URLComponents(url: url, resolvingAgainstBaseURL: false),
                  components.percentEncodedFragment == "mac=" + link.proof else { throw URLError(.badServerResponse) }
            // A distinct request query forces a fresh portal navigation. Check a copy
            // of the origin, but give AuthenticationServices the original URL.
            if let query = components.percentEncodedQuery {
                guard query.hasPrefix("open="),
                      let request = UUID(uuidString: String(query.dropFirst("open=".count))),
                      request.uuid.6 >> 4 == 4, request.uuid.8 >> 6 == 2,
                      !query.contains(parts[2]), !query.contains(room) else { throw URLError(.badServerResponse) }
            }
            components.query = nil
            components.fragment = nil
            guard components.string == origin + "/" else { throw URLError(.badServerResponse) }

            let task = Task { @MainActor in
                try await session.authenticate(using: url, callback: .customScheme("nola-account"), additionalHeaderFields: [:])
            }
            pendingLink = PendingLink(room: room, nonce: String(parts[2]), expires: expires, authentication: task)
            authentication = task
        }
        guard let authentication else { return }
        let result = await authentication.result
        guard generation == linkGeneration, pendingLink != nil else { return }
        switch result {
        case .success(let url):
            if !(await acceptAccountCallback(url)) {
                cancelAccountLink()
                actionFailed = true
            }
        case .failure(let error):
            cancelAccountLink()
            if case ASWebAuthenticationSessionError.canceledLogin = error { return }
            actionFailed = true
        }
    }

    // Both AuthenticationServices and Launch Services may deliver the same URL.
    // Claim only the active challenge, synchronously, before any network suspension.
    @discardableResult
    func acceptAccountCallback(_ url: URL) async -> Bool {
        guard let pending = pendingLink,
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme?.lowercased() == "nola-account",
              parts.host == "linked" || parts.host == "cancel",
              parts.user == nil, parts.password == nil, parts.port == nil, parts.fragment == nil,
              parts.percentEncodedPath == "/" + pending.nonce else { return false }
        let items = parts.queryItems ?? []
        let labels = items.filter { $0.name == "label" }
        let rooms = items.filter { $0.name == "room" || $0.name == "room_id" }
        guard labels.count <= 1, rooms.count <= 1,
              rooms.allSatisfy({ $0.value == pending.room }) else { return false }
        cancelAccountLink()
        NSApplication.shared.activate(ignoringOtherApps: true)
        guard parts.host == "linked" else { return true }
        guard Double(pending.expires) > Date.now.timeIntervalSince1970, status?.room_id == pending.room,
              status?.isOfficialRelays == true, status?.isLinked == false else {
            actionFailed = true
            return true
        }
        let generation = linkGeneration
        let label = labels.first?.value?.trimmingCharacters(in: .whitespacesAndNewlines)
        await change {
            var body: [String: Any] = ["nonce": pending.nonce, "room_id": pending.room]
            if let label, !label.isEmpty, label.utf8.count <= 128,
               label.rangeOfCharacter(from: .controlCharacters) == nil { body["account_label"] = label }
            let updated = try await AppleRemoteHostHTTP.sendDecodable(
                MacConnRelayStatusPayload.self, endpoint: localAdminEndpoint,
                url: localAdminEndpoint.url(path: "relay/account-link/complete"),
                method: "POST", timeout: 10, jsonBody: body, encryptBody: true
            )
            guard generation == linkGeneration else { return }
            guard updated.room_id == pending.room, updated.isLinked else { throw URLError(.badServerResponse) }
            apply(try updated.validated())
        }
        return true
    }

    func createMobile() async {
        guard ready, mobile == nil, let room = status?.room_id else { return }
        await change {
            let result = try await AppleRemoteHostHTTP.sendDecodable(
                MacConnRelayPairPayload.self, endpoint: localAdminEndpoint, url: localAdminEndpoint.url(path: "relay/pairings"),
                method: "POST", timeout: 15, jsonBody: ["role": "mobile", "auto_enable": true], encryptBody: true
            )
            guard result.ok, result.role == "mobile", result.room_id == room,
                  !result.device_id.isEmpty, !result.pairing_url.isEmpty,
                  result.expires_at_sec > Date.now.timeIntervalSince1970 else { throw URLError(.badServerResponse) }
            mobile = result
            mobilePairedID = nil
            mobileExpired = false
        }
    }

    func createWorker(relay: Bool) async {
        guard !mutating, !relay || ready else { return }
        revision &+= 1
        refreshing = false
        actionFailed = false
        noticeKey = nil
        if relay { await worker.issueRelay() } else { await worker.issue() }
        await refresh()
    }

    func revoke(_ device: AppleRelayDevice) async {
        guard ready, status?.paired_devices.contains(device) == true,
              device.id.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) ||
                  (97...122).contains($0) || $0 == 45 || $0 == 95 }) else { actionFailed = true; return }
        await change {
            let receipt = try await AppleRemoteHostHTTP.sendDecodable(
                Receipt.self, endpoint: localAdminEndpoint, url: localAdminEndpoint.url(path: "relay/pairings/\(device.id)/revoke"),
                method: "POST", timeout: 15, jsonBody: [:], encryptBody: true
            )
            guard receipt.ok, receipt.revoked == true, receipt.device_id == device.id else {
                throw URLError(.badServerResponse)
            }
            if mobile?.device_id == device.id { mobile = nil }
            if mobilePairedID == device.id { mobilePairedID = nil }
            worker.forgetRelay(device.id)
            status?.paired_devices.removeAll { $0.id == device.id }
        }
    }

    func rotate(roomID: String) async {
        guard ready, status?.room_id == roomID else { actionFailed = true; return }
        await change {
            let receipt = try await AppleRemoteHostHTTP.sendDecodable(
                Receipt.self, endpoint: localAdminEndpoint, url: localAdminEndpoint.url(path: "relay/rotate"),
                method: "POST", timeout: 15, jsonBody: [:], encryptBody: true
            )
            guard receipt.ok, receipt.rotated == true, let room = receipt.room_id,
                  !room.isEmpty, room != roomID else { throw URLError(.badServerResponse) }
            status = nil
            mobile = nil
            mobileExpired = false
            mobilePairedID = nil
            worker.forgetRelay()
            noticeKey = "connections.share.roomReset"
        }
    }

    func configure(_ payload: [String: Any]) async {
        guard ready else { return }
        await change {
            let value = try await AppleRemoteHostHTTP.sendDecodable(
                MacConnRelayStatusPayload.self, endpoint: localAdminEndpoint, url: localAdminEndpoint.url(path: "relay/config"),
                method: "POST", timeout: 15, jsonBody: payload, encryptBody: true
            )
            let updated = try value.validated()
            noticeKey = "connections.share.relaySaved"
            apply(updated)
        }
    }
}

extension MacSavedRemoteHost {
    /// Show the shortcut for known identities, even when a reachability
    /// probe is pending. The panel validates the endpoint and credential.
    nonisolated var hasConversationIdentity: Bool {
        hostID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
    }
}

/// Manages remote Nola Server connection state, saved hosts roster, Bonjour LAN scan,
/// and Keychain-backed verification directly inside the unified "连接" peer workspace tab.
@MainActor
@Observable
final class MacHostConnectionController {
    var hostURL = ""
    var hostToken = ""
    var savedHostURL: URL?
    var hasSavedHostToken = false
    var hostExpectedID = ""
    var importedHostOrigin: URL?
    var connectionState: MacRemoteHostConnectionState = .notConfigured
    var savedHosts: [MacSavedRemoteHost] = []
    var activeSavedHostID: String?
    var isAddingNewHost = false
    var newHostDisplayName = ""
    var remoteModelCatalog: MacRemoteModelCatalogSnapshot?
    var activeWorkspaceRoot: String?
    var activeWorkspaceIsScratch = false
    var activeSharedRootDirs: [String] = []
    var errorMessage: String?
    var hostProbeResults: [String: MacSavedHostProbeResult] = [:]
    var showsLanDiscovery = false
    var isLoadingModels = false
    var verificationRevision = 0

    let configurationStore: MacRemoteHostConfigurationStore
    private let hostService: MacRemoteHostService
    let pasteboard: NSPasteboard
    private var verificationTask: Task<Void, Never>?

    init(
        configurationStore: MacRemoteHostConfigurationStore = .shared,
        pasteboard: NSPasteboard = .general
    ) {
        self.configurationStore = configurationStore
        self.hostService = MacRemoteHostService(configurationStore: configurationStore)
        self.pasteboard = pasteboard
    }

    var isChecking: Bool {
        if case .checking = connectionState { return true }
        return false
    }

    var isConnected: Bool {
        if case .connected = connectionState { return true }
        return false
    }

    var draftMatchesSavedHost: Bool {
        guard let url = AppleHostConnectionSetup.endpoint(hostURL), let savedHostURL else { return false }
        return AppleHostConnectionSetup.sameEndpoint(url, savedHostURL)
    }

    var canVerifyDraft: Bool {
        AppleHostConnectionSetup.endpoint(hostURL) != nil
            && (!hostToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || (hasSavedHostToken && draftMatchesSavedHost))
    }

    func markEdited() {
        verificationTask?.cancel()
        verificationTask = nil
        verificationRevision &+= 1
        isLoadingModels = false
        remoteModelCatalog = nil
        let hasValues = !hostURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !hostToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        connectionState = hasValues ? .unverified : .notConfigured
    }

    func reloadRoster() {
        let roster = configurationStore.hostRoster()
        guard savedHosts != roster.hosts || activeSavedHostID != roster.active?.id else { return }
        savedHosts = roster.hosts
        activeSavedHostID = roster.active?.id
        hostProbeResults = hostProbeResults.filter { id, _ in
            id != activeSavedHostID && savedHosts.contains { $0.id == id }
        }
    }

    func refreshRosterIfChanged() {
        let previous = savedHosts.first { $0.id == activeSavedHostID }
        reloadRoster()
        let current = savedHosts.first { $0.id == activeSavedHostID }
        guard previous?.id != current?.id || previous?.baseURLString != current?.baseURLString
                || previous?.hostID != current?.hostID else { return }
        // Keep an unsent draft pinned to its own address when another window
        // selects a different computer. Do not borrow that computer's token.
        if isAddingNewHost || !hostToken.isEmpty || connectionState == .unverified {
            savedHostURL = nil
            hasSavedHostToken = false
            markEdited()
        } else {
            startVerifySaved()
        }
    }

    func beginAddingHost() {
        isAddingNewHost = true
        newHostDisplayName = ""
        hostURL = ""
        hostToken = ""
        hostExpectedID = ""
        importedHostOrigin = nil
        remoteModelCatalog = nil
        errorMessage = nil
        markEdited()
    }

    func cancelAddingHost() {
        isAddingNewHost = false
        newHostDisplayName = ""
        startVerifySaved()
    }

    @discardableResult
    func importFromPasteboard() -> Bool {
        guard let text = pasteboard.string(forType: .string),
              let setup = MacNolaServerConnectionSetup.decode(text) else {
            return false
        }
        hostURL = setup.origin.absoluteString
        hostToken = setup.accessToken
        hostExpectedID = setup.hostID
        importedHostOrigin = setup.origin
        markEdited()
        return true
    }

    func selectDiscoveredHost(_ discovered: AppleDiscoveredLanHost, keepDiscoveryOpen: Bool = false) {
        if !keepDiscoveryOpen { showsLanDiscovery = false }
        isAddingNewHost = true
        newHostDisplayName = discovered.displayName
        hostURL = discovered.origin.absoluteString
        hostToken = ""
        hostExpectedID = discovered.hostId ?? ""
        importedHostOrigin = discovered.origin
        markEdited()
    }

    func switchToSavedHost(_ host: MacSavedRemoteHost) {
        guard configurationStore.selectActiveHost(id: host.id) else {
            connectionState = .failed(String(localized: "mac.settings.host.invalid"))
            return
        }
        isAddingNewHost = false
        newHostDisplayName = ""
        reloadRoster()
        startVerifySaved(retry: true)
    }

    func removeSavedHost(_ host: MacSavedRemoteHost) {
        let wasActive = host.id == activeSavedHostID
        guard configurationStore.removeHost(id: host.id) else {
            connectionState = .failed(String(localized: "error.storage.save_failed"))
            return
        }
        reloadRoster()
        // Deleting an unrelated row must not strand a verification in .checking.
        if wasActive { startVerifySaved() }
    }

    func startVerifySaved(retry: Bool = false) {
        hostToken = ""
        importedHostOrigin = nil
        hostExpectedID = ""
        hostURL = ""
        hasSavedHostToken = false
        savedHostURL = nil
        activeWorkspaceRoot = nil
        activeWorkspaceIsScratch = false
        activeSharedRootDirs = []
        markEdited()
        connectionState = .checking
        verificationTask = Task { [weak self] in
            guard let self, !Task.isCancelled else { return }
            await self.verifySaved(retry: retry)
        }
    }

    func startSaveAndVerify(managedServer: MacManagedNolaServer, locale: Locale) {
        verificationTask?.cancel()
        verificationTask = Task { [weak self] in
            guard let self, !Task.isCancelled else { return }
            await self.saveAndVerify(managedServer: managedServer, locale: locale)
        }
    }

    func verifySaved(retry: Bool = false) async {
        verificationRevision &+= 1
        let rev = verificationRevision
        let store = configurationStore
        let loaded = await Task.detached(priority: .userInitiated) {
            store.hostRoster(includeCredential: true)
        }.value
        guard !Task.isCancelled, rev == verificationRevision else { return }
        savedHosts = loaded.hosts
        activeSavedHostID = loaded.active?.id
        hostToken = ""
        importedHostOrigin = nil
        hostURL = loaded.active?.baseURLString ?? ""
        savedHostURL = loaded.active.flatMap { URL(string: $0.baseURLString) }
        hasSavedHostToken = !loaded.token.isEmpty
        hostExpectedID = loaded.active?.hostID ?? ""
        guard let url = savedHostURL, hasSavedHostToken else {
            remoteModelCatalog = nil
            connectionState = .notConfigured
            return
        }
        connectionState = .checking
        let config = MacRemoteHostConfiguration(baseURL: url, token: loaded.token, expectedHostID: loaded.active?.hostID)
        do {
            let report = try await hostService.testConnection(configuration: config, retry: retry)
            guard !Task.isCancelled, rev == verificationRevision else { return }
            activeWorkspaceRoot = report.workspaceRoot ?? report.defaultWorkspaceDir
            activeWorkspaceIsScratch = report.isScratchWorkspace
            activeSharedRootDirs = report.sharedRootDirs
            if let activeID = activeSavedHostID {
                configurationStore.updateHostMetadata(
                    id: activeID,
                    workspaceRoot: activeWorkspaceRoot,
                    modelCount: report.modelCount,
                    latencyMs: report.latencyMs,
                    transportLabel: report.transportLabel
                )
                reloadRoster()
            }
            connectionState = .connected(report)
            probeInactiveHosts()
            await loadModels(config: MacRemoteHostConfiguration(baseURL: url, token: loaded.token, expectedHostID: report.hostID), rev: rev)
        } catch {
            guard !Task.isCancelled, rev == verificationRevision else { return }
            connectionState = .failed(macRemoteHostUserFacingError(error))
        }
    }

    func saveAndVerify(managedServer: MacManagedNolaServer, locale: Locale) async {
        let normalized = hostURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = AppleHostConnectionSetup.endpoint(normalized) else {
            connectionState = .failed(macHostLocalized("mac.settings.host.invalid", "Enter a valid Host URL and access token."))
            return
        }
        verificationRevision &+= 1
        let rev = verificationRevision
        connectionState = .checking
        let enteredToken = hostToken
        let importedID = importedHostOrigin.flatMap { AppleHostConnectionSetup.sameOrigin($0, url) ? hostExpectedID : nil }
        func rejectSelf(_ hostID: String?) -> Bool {
            guard managedServer.isManagedHost(url, hostID: hostID) else { return false }
            hostToken = ""
            connectionState = .failed(AppleRelayText(locale)("connections.remote.sameHost"))
            return true
        }
        guard !rejectSelf(importedID) else { return }
        let store = configurationStore
        do {
            let draft = try await Task.detached(priority: .userInitiated) {
                try store.configurationForDraft(url: url, enteredToken: enteredToken, importedIdentity: importedID)
            }.value
            guard !Task.isCancelled, rev == verificationRevision else { return }
            guard let draft else {
                connectionState = .failed(macHostLocalized("mac.settings.host.invalid", "Enter a valid Host URL and access token."))
                return
            }
            let report = try await hostService.testConnection(configuration: draft, retry: true)
            guard !Task.isCancelled, rev == verificationRevision else { return }
            // A different hostname can still point to this Mac's managed server.
            guard !rejectSelf(report.hostID) else { return }
            let trimmedName = newHostDisplayName.trimmingCharacters(in: .whitespacesAndNewlines)
            let displayName = trimmedName.isEmpty ? report.displayName : trimmedName
            let verified = MacRemoteHostConfiguration(baseURL: url, token: draft.token, expectedHostID: report.hostID)
            let saved = try configurationStore.upsertHost(verified, displayName: displayName, makeActive: true)
            configurationStore.updateHostMetadata(
                id: saved.id,
                workspaceRoot: report.workspaceRoot ?? report.defaultWorkspaceDir,
                modelCount: report.modelCount,
                latencyMs: report.latencyMs,
                transportLabel: report.transportLabel
            )
            reloadRoster()
            isAddingNewHost = false
            newHostDisplayName = ""
            hostURL = normalized
            hostToken = ""
            savedHostURL = url
            hasSavedHostToken = true
            importedHostOrigin = nil
            hostExpectedID = report.hostID
            activeWorkspaceRoot = report.workspaceRoot ?? report.defaultWorkspaceDir
            activeWorkspaceIsScratch = report.isScratchWorkspace
            activeSharedRootDirs = report.sharedRootDirs
            connectionState = .connected(report)
            probeInactiveHosts()
            await loadModels(config: verified, rev: rev)
        } catch {
            guard !Task.isCancelled, rev == verificationRevision else { return }
            connectionState = .failed(macRemoteHostUserFacingError(error))
        }
    }

    private func probeInactiveHosts() {
        let ids = savedHosts.filter { $0.id != activeSavedHostID }.map(\.id)
        guard !ids.isEmpty else { return }
        let service = hostService
        let rev = verificationRevision
        Task {
            await withTaskGroup(of: MacSavedHostProbeResult.self) { group in
                for id in ids { group.addTask { await service.probeSavedHost(id: id) } }
                for await res in group {
                    guard rev == verificationRevision else { group.cancelAll(); return }
                    if res.hostID != activeSavedHostID, savedHosts.contains(where: { $0.id == res.hostID }) {
                        hostProbeResults[res.hostID] = res
                    }
                }
            }
        }
    }

    private func loadModels(config: MacRemoteHostConfiguration, rev: Int) async {
        isLoadingModels = true
        defer { if rev == verificationRevision { isLoadingModels = false } }
        if let catalog = try? await hostService.fetchRemoteModelCatalog(configuration: config),
           !Task.isCancelled, rev == verificationRevision {
            remoteModelCatalog = catalog
        }
    }
}

private func macHostLocalized(_ key: String, _ fallback: String) -> String {
    let local = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if local != key { return local }
    let serverCenter = Bundle.main.localizedString(forKey: key, value: nil, table: "ServerCenter")
    if serverCenter != key { return serverCenter }
    return fallback
}

/// Only the local host owns this secret. Never ask a connected browser
/// for it or include the revealed value in the view's identity or help.
struct MacHostAccessTokenRow: View {
    let info: MacManagedNolaServerInfo
    let copied: Bool
    let copy: () -> Void
    @Environment(\.locale) private var locale
    @State private var revealed = false

    var body: some View {
        let text = AppleRelayText(locale)
        let visibility = text(revealed ? "connections.share.token.hide" : "connections.share.token.show")
        let copyLabel = copied ? text("copied") : String(localized: "mac.settings.server.copy_token", table: "ServerCenter")
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text(text("connections.share.token.title")).font(.body.weight(.medium))
                Spacer(minLength: 4)
                Button { revealed.toggle() } label: {
                    Image(systemName: revealed ? "eye.slash" : "eye").frame(width: 28, height: 26)
                }
                .accessibilityLabel(visibility).help(visibility)
                .accessibilityIdentifier("connections.token.reveal")
                Button(action: copy) {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc").frame(width: 28, height: 26)
                }
                .accessibilityLabel(copyLabel).help(copyLabel)
                .accessibilityIdentifier("connections.token.copy")
            }
            .buttonStyle(.borderless)
            if revealed {
                Text(verbatim: info.accessToken)
                    .font(.system(.body, design: .monospaced)).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .privacySensitive()
                    .accessibilityIdentifier("connections.token.value")
            } else {
                Text(verbatim: "••••••••••••••••").font(.body.monospaced()).accessibilityHidden(true)
            }
        }
        .foregroundStyle(.primary)
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 10))
        .onDisappear { revealed = false }
        .onChange(of: info) { _, _ in revealed = false }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didResignActiveNotification)) { _ in revealed = false }
        .task(id: revealed) {
            guard revealed else { return }
            do { try await Task.sleep(for: .seconds(45)) } catch { return }
            revealed = false
        }
    }
}

struct MacConnectionsWorkspacePage: View {
    private enum ShareTargetKind: String, CaseIterable, Identifiable {
        case mobile
        case client
        var id: String { rawValue }
    }

    private enum WorkerNetworkMode: String, CaseIterable, Identifiable {
        case relay
        case lan
        var id: String { rawValue }
    }

    enum RemoteConnectMode {
        case quick
        case manual
    }

    private enum RelayServerMode: String, CaseIterable, Identifiable {
        case official
        case custom
        var id: String { rawValue }
    }

    var managedServer: MacManagedNolaServer
    @State private var navigation: MacConnectionsNavigation
    private var activeSection: MacConnectionsSection { navigation.section }
    private let onOpenHostChats: ((String) -> Void)?

    @Environment(\.locale) private var locale
    @Environment(\.webAuthenticationSession) private var accountSession
    @Environment(\.colorScheme) private var colorScheme
    @AppStorage(MacManagedNolaServer.enabledKey) private var managedServerEnabled = false
    @AppStorage(MacManagedNolaServer.permissionProfileKey) private var managedServerPermissionProfile = ApplePermissionMode.workspaceAuto.rawValue
    @AppStorage(MacManagedNolaServer.tailcatEnabledKey) private var managedServerTailcatEnabled = MacManagedTailcatConfiguration.defaultEnabled()

    @State private var pendingChange: PendingChange?

    // Share state machine
    @State private var shareTarget: ShareTargetKind = .mobile
    @State private var workerNetworkMode: WorkerNetworkMode = .lan
    @State private var preStartOptionsExpanded = false
    @State private var workerOptionalExpanded = false
    @State private var advancedShareExpanded = false
    @State private var sharing: MacConnectionSharing?
    @State private var commandExpanded = false
    @State private var copyFailed = false
    @State private var copyTimer: Task<Void, Never>?
    @State private var relayServerMode: RelayServerMode = .official
    @State private var customRelaysText = ""
    @State private var copiedTag: String?
    @Namespace private var subNavPillNamespace

    // Remote connect state machine
    @State private var remoteMode: RemoteConnectMode = .quick
    @State private var hostController: MacHostConnectionController
    @StateObject private var lanHostBrowser = AppleLanHostBrowser()
    @State private var hostPendingRemoval: MacSavedRemoteHost?
    @State private var pasteHint: String?
    @State private var cliGuideExpanded = false
    @State private var inlinePairingHostID: String?
    @State private var inlinePairingToken = ""

    init(
        navigation: MacConnectionsNavigation,
        managedServer: MacManagedNolaServer? = nil,
        initialSharing: MacConnectionSharing? = nil,
        initialAdvancedShareExpanded: Bool = false,
        initialRemoteMode: RemoteConnectMode = .quick,
        initialCliGuideExpanded: Bool = false,
        initialShowsLanDiscovery: Bool = false,
        hostConfigurationStore: MacRemoteHostConfigurationStore = .shared,
        onOpenHostChats: ((String) -> Void)? = nil
    ) {
        self.managedServer = managedServer ?? .shared
        _navigation = State(initialValue: navigation)
        self.onOpenHostChats = onOpenHostChats
        _sharing = State(initialValue: initialSharing)
        _advancedShareExpanded = State(initialValue: initialAdvancedShareExpanded)
        _remoteMode = State(initialValue: initialRemoteMode)
        _cliGuideExpanded = State(initialValue: initialCliGuideExpanded)
        let controller = MacHostConnectionController(configurationStore: hostConfigurationStore)
        controller.showsLanDiscovery = initialShowsLanDiscovery
        _hostController = State(initialValue: controller)
    }

    private var relayLabel: AppleRelayText { AppleRelayText(locale) }
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }

    // Unified main-conversation typography scale.
    private let cardTitleFont: Font = .system(size: 16.5, weight: .semibold)
    private let bodyFont: Font = .system(size: 15.5)
    private let labelFont: Font = .system(size: 15, weight: .semibold)
    private let controlFont: Font = .system(size: 15)
    private let codeFont: Font = .system(size: 14, design: .monospaced)
    private let metaFont: Font = .system(size: 13.5)

    var body: some View {
        VStack(spacing: 0) {
            stickySubNavBar
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    directionHeader
                    switch activeSection {
                    case .sharing:
                        localServerSection
                    case .remoteHost:
                        remoteHostSection
                    case .dispatchTasks, .receiveTasks:
                        workerCollaborationSection
                    }
                }
                .frame(maxWidth: 920, alignment: .leading)
                .padding(.horizontal, 24)
                .padding(.top, 18)
                .padding(.bottom, 56)
                .frame(maxWidth: .infinity, alignment: .center)
            }
            .id(activeSection)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MacDesignColor.canvas)
        .onChange(of: activeSection) { _, section in
            copyFailed = false
            if section != .remoteHost {
                lanHostBrowser.stop()
                hostController.showsLanDiscovery = false
                inlinePairingHostID = nil
                inlinePairingToken = ""
            }
        }
        .onDisappear { lanHostBrowser.stop(); sharing?.cancelAccountLink() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange).receive(on: DispatchQueue.main)) { _ in
            if hostController.verificationRevision != 0 { hostController.refreshRosterIfChanged() }
        }
        .onChange(of: hostController.importedHostOrigin) { _, origin in
            guard origin == nil else { return }
            inlinePairingHostID = nil
            inlinePairingToken = ""
        }
        .onReceive(NotificationCenter.default.publisher(for: Notification.Name("nola.mac.accountUrlCallback"))) { note in
            guard let url = note.userInfo?["url"] as? URL, let sharing else { return }
            guard serverInfo == sharing.info else { return }
            Task { await sharing.acceptAccountCallback(url) }
        }
        .onChange(of: serverInfo, initial: true) { _, info in
            if sharing?.info != info { sharing?.cancelAccountLink() }
            guard let info else {
                sharing = nil
                pendingChange = nil
                return
            }
            guard sharing?.info != info else { return }
            pendingChange = nil
            copiedTag = nil
            customRelaysText = ""
            relayServerMode = .official
            sharing = MacConnectionSharing(info: info)
        }
        .onChange(of: sharing?.status, initial: true) { old, new in
            if let new, old == nil { updateRelayEditor(new) }
        }
        .onChange(of: activeSection, initial: true) { _, section in
            // Read saved credentials only on first use. Returning must preserve in-progress edits.
            if section == .remoteHost, hostController.verificationRevision == 0 {
                hostController.startVerifySaved()
            }
        }
        .alert(
            pendingChange?.title(relayLabel, workerLabel) ?? "",
            isPresented: Binding(get: { pendingChange != nil }, set: { if !$0 { pendingChange = nil } }),
            presenting: pendingChange
        ) { change in
            Button(change.confirmLabel(relayLabel), role: .destructive) {
                guard let sharing, sharing.info == serverInfo else { return }
                switch change {
                case .device(let entry): Task { await sharing.revoke(entry) }
                case .lan(let entry):
                    let invite = sharing.worker.invitation
                    let localOnly = invite?.id == entry.id && invite?.localOnly == true
                    Task {
                        await sharing.worker.revoke(entry)
                        if localOnly, !sharing.worker.actionFailed, sharing.worker.invitation == nil {
                            workerNetworkMode = .relay
                        }
                    }
                case .room(let roomID): Task { await sharing.rotate(roomID: roomID) }
                }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: { change in
            Text(verbatim: change.message(relayLabel, workerLabel))
        }
        .confirmationDialog(
            String(localized: "Remove saved Host?"),
            isPresented: Binding(get: { hostPendingRemoval != nil }, set: { if !$0 { hostPendingRemoval = nil } }),
            presenting: hostPendingRemoval
        ) { host in
            Button(String(localized: "Remove Host"), role: .destructive) {
                hostController.removeSavedHost(host)
                hostPendingRemoval = nil
            }
            Button(String(localized: "Cancel"), role: .cancel) { hostPendingRemoval = nil }
        } message: { host in
            Text("\(host.displayName)\n\(host.baseURLString)")
        }
    }

    private enum PendingChange {
        case device(AppleRelayDevice)
        case lan(AppleWorkerAccess)
        case room(String)

        func title(_ relay: AppleRelayText, _ worker: AppleWorkerText) -> String {
            if case .room = self { return relay("rotateRoom") }
            return worker("confirmRevoke")
        }
        func confirmLabel(_ relay: AppleRelayText) -> String {
            if case .room = self { return relay("rotateRoom") }
            return relay("revoke")
        }
        func message(_ relay: AppleRelayText, _ worker: AppleWorkerText) -> String {
            switch self {
            case .room: return relay("connections.share.resetHint")
            case .device(let row):
                let name = row.shortMobileID.map { relay("connections.share.mobile.device", ["id": $0]) }
                    ?? row.worker_node_id ?? row.label
                return name + "\n" + relay("connections.share.revokeHint")
            case .lan(let row):
                return row.node_id + "\n" + (row.bound ? worker("revokeNotice") : worker("revokePending"))
            }
        }
    }

    private var serverInfo: MacManagedNolaServerInfo? {
        if case .ready(let info) = managedServer.state { return info }
        return nil
    }

    private var relayStatus: MacConnRelayStatusPayload? { sharing?.status }
    private var relayBusy: Bool { sharing?.ready != true }

    /// Always point from the device sending instructions to the device running the task.
    private var directionHeader: some View {
        let phone = activeSection == .sharing && shareTarget == .mobile
        let inbound = activeSection == .sharing || activeSection == .receiveTasks
        let thisMac = relayLabel("connections.nav.thisMac")
        let other = relayLabel(phone ? "connections.share.kind.mobileTitle" : "connections.share.kind.clientTitle")
        let fromLabel = inbound ? other : thisMac
        let fromIcon = inbound ? (phone ? "iphone" : "desktopcomputer") : "laptopcomputer"
        let toLabel = inbound ? thisMac : other
        let toIcon = inbound ? "laptopcomputer" : "desktopcomputer"
        let guide = activeSection.guide(locale: locale)
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                directionNodePill(label: fromLabel, icon: fromIcon, accent: !inbound)
                Image(systemName: "arrow.forward")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                directionNodePill(label: toLabel, icon: toIcon, accent: inbound)
            }
            .accessibilityHidden(true)
            Text(guide)
                .font(bodyFont)
                .foregroundStyle(.primary.opacity(0.88))
                .fixedSize(horizontal: false, vertical: true)
        }
        .foregroundStyle(.primary)
    }

    private func directionNodePill(label: String, icon: String, accent: Bool) -> some View {
        HStack(spacing: 6) {
            Image(systemName: icon)
                .font(.system(size: 13.5, weight: .semibold))
                .foregroundStyle(accent ? MacDesignColor.brand : Color.primary.opacity(0.76))
            Text(label)
                .font(.system(size: 14.5, weight: .semibold))
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 6)
        .background(
            accent
                ? MacDesignColor.brand.opacity(colorScheme == .dark ? 0.16 : 0.09)
                : MacDesignColor.subtleFill,
            in: Capsule(style: .continuous)
        )
        .overlay(
            Capsule(style: .continuous)
                .strokeBorder(accent ? MacDesignColor.brand.opacity(0.32) : MacDesignColor.hairline, lineWidth: 1)
        )
    }

    private func stepStrip(_ steps: [String]) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 10) {
                ForEach(Array(steps.enumerated()), id: \.offset) { index, title in
                    stepBadge(number: index + 1, title: title)
                    if index < steps.count - 1 {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                }
            }
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(steps.enumerated()), id: \.offset) { index, title in
                    stepBadge(number: index + 1, title: title)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(
            colorScheme == .dark ? Color.white.opacity(0.04) : Color.black.opacity(0.025),
            in: RoundedRectangle(cornerRadius: 11, style: .continuous)
        )
    }

    private func stepBadge(number: Int, title: String) -> some View {
        HStack(spacing: 7) {
            Text(verbatim: "\(number)")
                .font(.system(size: 12, weight: .bold).monospacedDigit())
                .foregroundStyle(MacDesignColor.brand)
                .frame(width: 21, height: 21)
                .background(MacDesignColor.brand.opacity(colorScheme == .dark ? 0.2 : 0.12), in: Circle())
            Text(title)
                .font(.system(size: 13.5, weight: .medium))
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var stickySubNavBar: some View {
        HStack {
            HStack(spacing: 4) {
                ForEach(MacConnectionsSection.primarySections) { section in
                    let isSelected = activeSection.primarySection == section
                    Button {
                        guard !isSelected else { return }
                        withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) {
                            navigation.section = section
                        }
                    } label: {
                        HStack(spacing: 7) {
                            Image(systemName: section.symbol)
                                .font(.system(size: 13.5, weight: isSelected ? .semibold : .medium))
                            Text(section.title(locale: locale))
                                .font(.system(size: 14.5, weight: isSelected ? .semibold : .medium))
                                .multilineTextAlignment(.leading)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .foregroundStyle(isSelected ? Color.primary : Color.secondary)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .background {
                            if isSelected {
                                elevatedPillBackground(isSelected: true)
                                    .matchedGeometryEffect(id: "connections-subnav-pill", in: subNavPillNamespace)
                            }
                        }
                        .contentShape(Capsule(style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                    .accessibilityIdentifier("connections.nav.\(section.rawValue)")
                }
            }
            .padding(4)
            .background(
                Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.055),
                in: Capsule(style: .continuous)
            )
            .animation(.spring(response: 0.28, dampingFraction: 0.84), value: activeSection)
            Spacer(minLength: 0)
        }
        .frame(maxWidth: 920, alignment: .leading)
        .padding(.horizontal, 24)
        .padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .center)
        .background(MacDesignColor.canvas.opacity(0.96))
    }

    @ViewBuilder
    private func elevatedPillBackground(isSelected: Bool) -> some View {
        if isSelected {
            Capsule(style: .continuous)
                .fill(colorScheme == .dark ? Color.white.opacity(0.16) : Color.white)
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.08), lineWidth: 0.5)
                )
                .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.28 : 0.07), radius: 3, x: 0, y: 1)
        } else {
            Color.clear
        }
    }

    private var cleanInputBackground: some View {
        RoundedRectangle(cornerRadius: 10, style: .continuous)
            .fill(colorScheme == .dark ? Color.white.opacity(0.06) : MacDesignColor.surfaceRaised)
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(MacDesignColor.hairline, lineWidth: 1)
            )
    }

    private func connectionChoice<Content: View>(
        selected: Bool,
        action: @escaping () -> Void,
        @ViewBuilder content: () -> Content
    ) -> some View {
        Button(action: action) {
            content()
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(
                    selected
                        ? MacDesignColor.brand.opacity(colorScheme == .dark ? 0.16 : 0.085)
                        : MacDesignColor.subtleFill,
                    in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .strokeBorder(selected ? MacDesignColor.brand.opacity(0.55) : Color.primary.opacity(0.08), lineWidth: selected ? 1.5 : 1)
                )
                .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
        .macButtonPointer()
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var workerRoleSwitcher: some View {
        HStack(spacing: 12) {
            workerRoleCard(
                selected: activeSection == .dispatchTasks,
                icon: "paperplane.fill",
                badge: relayLabel("connections.worker.roleHostBadge"),
                title: relayLabel("connections.worker.roleHostTitle"),
                desc: relayLabel("connections.worker.roleHostDesc")
            ) {
                withAnimation(.easeOut(duration: 0.16)) {
                    navigation.section = .dispatchTasks
                }
            }
            .accessibilityIdentifier("connections.worker.dispatchTasks")

            workerRoleCard(
                selected: activeSection == .receiveTasks,
                icon: "cpu",
                badge: relayLabel("connections.worker.roleWorkerBadge"),
                title: relayLabel("connections.worker.roleWorkerTitle"),
                desc: relayLabel("connections.worker.roleWorkerDesc")
            ) {
                withAnimation(.easeOut(duration: 0.16)) {
                    navigation.section = .receiveTasks
                }
            }
            .accessibilityIdentifier("connections.worker.receiveTasks")
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func workerRoleCard(
        selected: Bool,
        icon: String,
        badge: String,
        title: String,
        desc: String,
        action: @escaping () -> Void
    ) -> some View {
        connectionChoice(selected: selected, action: action) {
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 8) {
                    Image(systemName: icon)
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(selected ? MacDesignColor.brand : Color.primary.opacity(0.72))
                    Text(badge)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(selected ? MacDesignColor.brand : Color.primary.opacity(0.78))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 2.5)
                        .background(
                            selected
                                ? MacDesignColor.brand.opacity(colorScheme == .dark ? 0.22 : 0.12)
                                : Color.primary.opacity(colorScheme == .dark ? 0.09 : 0.06),
                            in: Capsule()
                        )
                    Spacer(minLength: 0)
                    if selected {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.system(size: 16))
                            .foregroundStyle(MacDesignColor.brand)
                    }
                }
                Text(title)
                    .font(.system(size: 15.5, weight: .semibold))
                    .foregroundStyle(.primary)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                Text(desc)
                    .font(.system(size: 13.5))
                    .foregroundStyle(.primary.opacity(0.8))
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(14)
        }
    }

    private var localServerSection: some View {
        let dispatching = activeSection == .dispatchTasks
        return Group {
            switch managedServer.state {
            case .ready(let info):
                if let sharing, sharing.info == info {
                    VStack(alignment: .leading, spacing: dispatching ? 16 : 18) {
                        if dispatching {
                            workerHostReadyState(info: info, sharing: sharing)
                        } else {
                            sharingReadyState(info: info, sharing: sharing)
                        }
                    }
                    .id(ObjectIdentifier(sharing))
                    .task(id: sharing.waiting) {
                        while !Task.isCancelled {
                            // Sharing only needs the worker roster while a LAN invitation is outstanding.
                            let includeWorker = dispatching || sharing.worker.invitation != nil
                            await sharing.refresh(includeWorker: includeWorker)
                            let initializing = (!sharing.readFailed && sharing.status == nil)
                                || (includeWorker && !sharing.worker.readFailed && !sharing.worker.loaded)
                            let interval = initializing ? 1 : (sharing.waiting ? 4 : 30)
                            do { try await Task.sleep(for: .seconds(interval)) }
                            catch { return }
                        }
                    }
                } else {
                    ProgressView().controlSize(.small)
                }
            case .starting:
                sharingHeroCard(forWorker: dispatching, isStarting: true, failureMessage: nil)
            case .failed(let message):
                sharingHeroCard(forWorker: dispatching, isStarting: false, failureMessage: message)
            case .stopped:
                sharingHeroCard(forWorker: dispatching, isStarting: false, failureMessage: nil)
            }
        }
    }

    private var workerCollaborationSection: some View {
        VStack(alignment: .leading, spacing: 16) {
            workerRoleSwitcher

            if activeSection == .receiveTasks {
                stepStrip([
                    relayLabel("connections.steps.workerRecv1"),
                    relayLabel("connections.steps.workerRecv2"),
                    relayLabel("connections.steps.workerRecv3"),
                ])
                receiverCard
            } else {
                localServerSection
            }
        }
    }

    private func sharingHeroCard(forWorker: Bool, isStarting: Bool, failureMessage: String?) -> some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(alignment: .top, spacing: 16) {
                Image(systemName: forWorker ? "point.3.connected.trianglepath.dotted" : "antenna.radiowaves.left.and.right")
                    .font(.system(size: 26, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .frame(width: 52, height: 52)
                    .background(MacDesignColor.brand.opacity(0.12), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                VStack(alignment: .leading, spacing: 6) {
                    Text(forWorker ? workerLabel("deviceSetup") : relayLabel("connections.share.heroTitle"))
                        .font(.system(size: 18.5, weight: .semibold))
                        .foregroundStyle(.primary)
                    Text(forWorker ? relayLabel("connections.share.worker.start") : relayLabel("connections.share.heroBody"))
                        .font(bodyFont)
                        .foregroundStyle(.primary.opacity(0.85))
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            stepStrip(
                forWorker
                    ? [
                        relayLabel("connections.steps.workerSend1"),
                        relayLabel("connections.steps.workerSend2"),
                        relayLabel("connections.steps.workerSend3"),
                    ]
                    : [
                        relayLabel("connections.steps.hero1"),
                        relayLabel("connections.steps.hero2"),
                        relayLabel("connections.steps.hero3"),
                    ]
            )

            if let failureMessage {
                Label(failureMessage, systemImage: "exclamationmark.triangle.fill")
                    .font(bodyFont)
                    .foregroundStyle(MacDesignColor.danger)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(MacDesignColor.danger.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
            }

            Button {
                managedServerEnabled = true
                UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey)
                Task { await managedServer.start() }
            } label: {
                HStack(spacing: 8) {
                    if isStarting {
                        ProgressView().controlSize(.small)
                    } else {
                        Image(systemName: "power")
                    }
                    Text(isStarting ? relayLabel("connections.share.starting") : relayLabel("connections.share.enableAction"))
                        .font(.system(size: 15.5, weight: .semibold))
                }
                .padding(.horizontal, 8)
            }
            .buttonStyle(.nolaProminent)
            .controlSize(.large)
            .disabled(isStarting)
            .accessibilityIdentifier("connections.server.sharing")

            Divider()

            DisclosureGroup(isExpanded: $preStartOptionsExpanded) {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 12) {
                        Text(String(localized: "mac.settings.server.permission_mode", table: "ServerCenter"))
                            .font(labelFont)
                        Spacer()
                        Picker(String(localized: "mac.settings.server.permission_mode", table: "ServerCenter"), selection: $managedServerPermissionProfile) {
                            ForEach(ApplePermissionMode.allCases) { mode in
                                Text(mode.title).tag(mode.rawValue)
                            }
                        }
                        .labelsHidden()
                        .pickerStyle(.segmented)
                        .controlSize(.large)
                        .frame(maxWidth: 420)
                    }
                    Toggle(isOn: $managedServerTailcatEnabled) {
                        Text(String(localized: "mac.settings.server.tailcat.title", table: "ServerCenter"))
                            .font(controlFont)
                    }
                    .toggleStyle(.macSwitch)
                }
                .padding(.top, 12)
            } label: {
                Text(relayLabel("connections.share.preStartOptions"))
                    .font(controlFont.weight(.medium))
                    .foregroundStyle(.primary)
            }
            .disclosureGroupStyle(MacRowDisclosureStyle())
        }
        .padding(24)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func sharingStatusBar(info: MacManagedNolaServerInfo, showDirectAddress: Bool) -> some View {
        HStack(spacing: 12) {
            Circle().fill(MacDesignColor.success).frame(width: 9, height: 9)
            Text(relayLabel("connections.share.runningBadge"))
                .font(labelFont)
                .foregroundStyle(.primary)
            if showDirectAddress && info.canConnectDirectly {
                HStack(spacing: 6) {
                    Text(verbatim: info.origin.absoluteString)
                        .font(codeFont)
                        .foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                    let copyLabel = copiedTag == "client-addr" ? relayLabel("copied")
                        : String(localized: "mac.settings.server.copy_address", table: "ServerCenter")
                    Button {
                        copyValue(info.origin.absoluteString, tag: "client-addr")
                    } label: {
                        Image(systemName: copiedTag == "client-addr" ? "checkmark" : "doc.on.doc")
                            .frame(width: 22, height: 22)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(copyLabel)
                    .help(copyLabel)
                }
            }
            if info.tailcatIngressActive {
                Text(macHostLocalized("mac.settings.server.tailcat.active", "Tailcat"))
                    .font(metaFont.weight(.medium))
                    .foregroundStyle(MacDesignColor.success)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 3)
                    .background(MacDesignColor.success.opacity(0.12), in: Capsule())
            }
            Spacer()
            Button {
                managedServerEnabled = false
                UserDefaults.standard.set(false, forKey: MacManagedNolaServer.enabledKey)
                managedServer.stop()
            } label: {
                Label(relayLabel("connections.share.stopAction"), systemImage: "stop.circle")
                    .font(.system(size: 14, weight: .medium))
            }
            .buttonStyle(MacActionButtonStyle())
            .controlSize(.large)
            .accessibilityIdentifier("connections.server.sharing")
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    @ViewBuilder
    private func sharingStatusBanners(_ sharing: MacConnectionSharing, forWorker: Bool) -> some View {
        if sharing.noticeKey == "connections.share.addressChanged" {
            Label(relayLabel("connections.share.addressChanged"), systemImage: "arrow.triangle.2.circlepath")
                .font(bodyFont)
                .fixedSize(horizontal: false, vertical: true)
        }
        if sharing.readFailed || (forWorker && sharing.worker.readFailed) {
            HStack {
                Label(sharing.readFailed ? relayLabel("loadFailed") : workerLabel("pairingsUnavailable"),
                      systemImage: "exclamationmark.triangle")
                    .font(bodyFont)
                Spacer()
                Button(workerLabel("refresh")) { Task { await sharing.refresh(includeWorker: forWorker) } }
                    .buttonStyle(MacActionButtonStyle())
                    .disabled(sharing.mutating)
            }
        }
        if sharing.actionFailed || (forWorker && sharing.worker.actionFailed) || copyFailed {
            let message = copyFailed ? relayLabel("connections.share.copyFailed")
                : sharing.actionFailed ? relayLabel("actionFailed") : workerLabel("pairFailed")
            Label(message, systemImage: "exclamationmark.triangle.fill")
                .font(bodyFont)
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(MacDesignColor.danger.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
        }
    }

    @ViewBuilder
    private func sharingReadyState(info: MacManagedNolaServerInfo, sharing: MacConnectionSharing) -> some View {
        sharingStatusBar(info: info, showDirectAddress: shareTarget == .client)
        sharingStatusBanners(sharing, forWorker: false)

        HStack(spacing: 12) {
            shareChoiceCard(
                kind: .mobile, icon: "iphone",
                title: relayLabel("connections.share.kind.mobileTitle"),
                desc: relayLabel("connections.share.kind.mobileDesc"),
                badge: relayLabel("connections.share.recommendedBadge")
            )
            shareChoiceCard(
                kind: .client, icon: "laptopcomputer",
                title: relayLabel("connections.share.kind.clientTitle"),
                desc: relayLabel(info.canConnectDirectly ? "connections.share.kind.clientDesc" : "connections.share.mobile.lanTitle"),
                badge: nil
            )
        }
        .fixedSize(horizontal: false, vertical: true)

        switch shareTarget {
        case .mobile:
            mobilePeerCards(sharing)
        case .client:
            if info.canConnectDirectly { clientStepCard(info: info) }
            else { localOnlyGuide }
        }

        if shareTarget == .mobile {
            let relayDevices = sharing.status?.paired_devices.filter { $0.role == "mobile" } ?? []
            if !relayDevices.isEmpty {
                pairedDevicesCard(sharing, relayDevices: relayDevices, lanEntries: [])
            }
        }

        // Collapsed advanced sharing & relay settings
        advancedShareDisclosure(info: info)
    }

    @ViewBuilder
    private func workerHostReadyState(info: MacManagedNolaServerInfo, sharing: MacConnectionSharing) -> some View {
        sharingStatusBar(info: info, showDirectAddress: false)
        sharingStatusBanners(sharing, forWorker: true)

        workerStepCard(sharing)

        // A worker token allows task execution only. It is not a client login.
        let relayDevices = sharing.status?.paired_devices.filter { $0.role == "worker" } ?? []
        let lanEntries = sharing.worker.entries
        if !relayDevices.isEmpty || !lanEntries.isEmpty {
            pairedDevicesCard(sharing, relayDevices: relayDevices, lanEntries: lanEntries)
        }

        advancedShareDisclosure(info: info)
    }

    private func shareChoiceCard(
        kind: ShareTargetKind,
        icon: String,
        title: String,
        desc: String,
        badge: String?
    ) -> some View {
        let selected = shareTarget == kind
        return connectionChoice(selected: selected, action: {
            withAnimation(.easeOut(duration: 0.16)) { shareTarget = kind }
            copyFailed = false
        }) {
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 8) {
                    Image(systemName: icon)
                        .font(.system(size: 18, weight: .semibold))
                        .frame(width: 24, height: 22)
                        .foregroundStyle(selected ? MacDesignColor.brand : Color.primary.opacity(0.72))
                    Text(title)
                        .font(.system(size: 15.5, weight: .semibold))
                        .foregroundStyle(.primary)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                    if let badge {
                        Text(badge)
                            .font(.system(size: 11.5, weight: .semibold))
                            .foregroundStyle(MacDesignColor.brand)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(MacDesignColor.brand.opacity(colorScheme == .dark ? 0.22 : 0.12), in: Capsule())
                    }
                    Spacer(minLength: 0)
                    if selected {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.system(size: 16))
                            .foregroundStyle(MacDesignColor.brand)
                    }
                }
                Text(desc)
                    .font(.system(size: 14))
                    .foregroundStyle(.primary.opacity(0.82))
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(15)
        }
        .accessibilityIdentifier("connections.share.kind.\(kind.rawValue)")
    }

    private static func formatTrafficBytes(_ bytes: UInt64) -> String {
        if bytes >= 1_000_000_000 {
            return String(format: "%.2f GB", Double(bytes) / 1_000_000_000.0)
        }
        if bytes >= 1_000_000 {
            return String(format: "%.2f MB", Double(bytes) / 1_000_000.0)
        }
        if bytes >= 1_000 {
            return String(format: "%.1f KB", Double(bytes) / 1_000.0)
        }
        return "\(bytes) B"
    }

    @ViewBuilder
    private func relayAccountAndTrafficStrip(_ sharing: MacConnectionSharing) -> some View {
        if let relayStatus, !sharing.readFailed {
            let official = relayStatus.isOfficialRelays
            let linked = relayStatus.isLinked
            let accountLabel = relayStatus.account?.account_label?.trimmingCharacters(in: .whitespacesAndNewlines)
            let portalURL = relayStatus.accountPortal
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 10) {
                    Circle()
                        .fill(official ? (linked ? MacDesignColor.success : MacDesignColor.warning) : Color.secondary)
                        .frame(width: 8, height: 8)
                    if !official {
                        Text(relayLabel("connections.share.account.customRelay"))
                            .font(.system(size: 13.5, weight: .semibold))
                            .foregroundStyle(.primary)
                    } else if linked {
                        HStack(spacing: 6) {
                            Text(relayLabel("connections.share.account.hostBound"))
                                .font(.system(size: 13.5, weight: .semibold))
                                .foregroundStyle(.primary)
                            if let accountLabel, !accountLabel.isEmpty {
                                Text(verbatim: "· \(accountLabel)")
                                    .font(.system(size: 13, weight: .medium))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                    } else {
                        Text(relayLabel("connections.share.account.hostUnbound"))
                            .font(.system(size: 13.5, weight: .semibold))
                            .foregroundStyle(.primary)
                    }
                    Spacer(minLength: 8)
                    if official {
                        if linked {
                            if let portalURL {
                                Button {
                                    NSWorkspace.shared.open(portalURL)
                                } label: {
                                    Label(relayLabel("connections.share.account.manage"), systemImage: "arrow.up.right.square")
                                        .font(.system(size: 13, weight: .medium))
                                }
                                .buttonStyle(MacActionButtonStyle())
                                .controlSize(.small)
                                .accessibilityIdentifier("connections.account.manage")
                            }
                        } else {
                            Button {
                                Task { await sharing.linkAccount(accountSession) }
                            } label: {
                                Label(relayLabel("connections.share.linkAccount"), systemImage: "person.crop.circle.badge.plus")
                                    .font(.system(size: 13, weight: .semibold))
                            }
                            .buttonStyle(MacActionButtonStyle())
                            .controlSize(.small)
                            .disabled(!sharing.ready || portalURL == nil)
                            .accessibilityIdentifier("connections.account.link")
                        }
                    }
                }

                if let traffic = relayStatus.traffic {
                    let usedBytes = traffic.today_total_bytes
                    let limitBytes = traffic.official_daily_limit_bytes
                    let showsLimit = linked && limitBytes > 0
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(relayLabel("connections.share.traffic.title"))
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(.primary.opacity(0.82))
                            Spacer(minLength: 6)
                            let usedText = Self.formatTrafficBytes(usedBytes)
                            let summary = showsLimit
                                ? relayLabel("connections.share.traffic.usedOfLimit", ["used": usedText, "limit": Self.formatTrafficBytes(limitBytes)])
                                : relayLabel("connections.share.traffic.usedOnly", ["used": usedText])
                            Text(verbatim: summary)
                                .font(.system(size: 13, weight: .semibold).monospacedDigit())
                                .foregroundStyle(.primary)
                        }
                        if showsLimit {
                            let ratio = max(0, min(1, traffic.usage_ratio ?? Double(usedBytes) / Double(limitBytes)))
                            let barTint = traffic.severity == "critical" ? MacDesignColor.danger
                                : traffic.severity == "warning" ? MacDesignColor.warning : MacDesignColor.brand
                            GeometryReader { geo in
                                ZStack(alignment: .leading) {
                                    Capsule().fill(Color.primary.opacity(colorScheme == .dark ? 0.12 : 0.08))
                                    Capsule()
                                        .fill(barTint)
                                        .frame(width: max(usedBytes > 0 ? 4 : 0, geo.size.width * ratio))
                                }
                            }
                            .frame(height: 5)
                        }
                        HStack(spacing: 8) {
                            Text(verbatim: relayLabel("connections.share.traffic.breakdown", [
                                "tx": Self.formatTrafficBytes(traffic.today_tx_bytes),
                                "rx": Self.formatTrafficBytes(traffic.today_rx_bytes),
                            ]))
                            .font(.system(size: 12).monospacedDigit())
                            .foregroundStyle(.secondary)
                            Spacer(minLength: 6)
                            Text(relayLabel("connections.share.traffic.note"))
                                .font(.system(size: 12))
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                                .multilineTextAlignment(.trailing)
                        }
                    }
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                colorScheme == .dark ? Color.white.opacity(0.045) : Color.black.opacity(0.03),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(MacDesignColor.hairline, lineWidth: 1)
            )
        }
    }

    /// Peer-level cards for Phone/Tablet pairing:
    /// 1. Cross-network Encrypted Relay (when phone & computer are on different networks)
    /// 2. Local Network Direct LAN (same Wi-Fi, zero relay server / zero relay traffic — always expanded!)
    private func mobilePeerCards(_ sharing: MacConnectionSharing) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            mobileRelayCard(sharing)
            mobileDirectPeerCard(sharing.info)
        }
    }

    private func mobileRelayCard(_ sharing: MacConnectionSharing) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "globe")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                Text(relayLabel("connections.share.mobile.relayTitle"))
                    .font(cardTitleFont)
                    .foregroundStyle(.primary)
                Text(relayLabel("connections.share.mobile.relayBadge"))
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2.5)
                    .background(MacDesignColor.brand.opacity(colorScheme == .dark ? 0.22 : 0.12), in: Capsule())
                Spacer(minLength: 0)
            }

            Text(relayLabel("connections.share.mobile.relayDesc"))
                .font(.system(size: 14.5))
                .foregroundStyle(.primary.opacity(0.84))
                .fixedSize(horizontal: false, vertical: true)

            relayAccountAndTrafficStrip(sharing)

            if let pair = sharing.mobile {
                if sharing.canShareMobile, let image = sharing.mobileCode {
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .center, spacing: 22) {
                            mobileQR(image)
                            mobileInstructions(pair, sharing: sharing)
                                .frame(minWidth: 230, idealWidth: 320, maxWidth: .infinity, alignment: .leading)
                        }
                        VStack(alignment: .center, spacing: 14) {
                            mobileQR(image)
                            mobileInstructions(pair, sharing: sharing)
                        }
                    }
                } else {
                    if sharing.canShareMobile {
                        Label(relayLabel("connections.share.mobile.qrUnavailable"), systemImage: "exclamationmark.triangle")
                            .font(bodyFont)
                    }
                    mobileInstructions(pair, sharing: sharing)
                }
            } else {
                stepStrip([
                    relayLabel("connections.steps.mobile1"),
                    relayLabel("connections.steps.mobile2"),
                    relayLabel("connections.steps.mobile3"),
                ])
                if sharing.mobilePairedID != nil {
                    // Binding consumes the invitation before the phone has received a response.
                    Label(relayLabel("connections.share.mobile.done"), systemImage: "iphone")
                        .font(bodyFont)
                        .fixedSize(horizontal: false, vertical: true)
                } else if sharing.mobileExpired {
                    Text(relayLabel("connections.share.expired")).font(bodyFont)
                }
                Text(relayLabel("connections.share.mobile.before"))
                    .font(.system(size: 14))
                    .foregroundStyle(.primary.opacity(0.82))
                    .fixedSize(horizontal: false, vertical: true)
                Button {
                    Task { await sharing.createMobile() }
                } label: {
                    let label = sharing.mobilePairedID != nil ? "connections.share.mobile.another"
                        : sharing.mobileExpired ? "connections.share.mobile.regenerate" : "pairMobile"
                    Label(relayLabel(label), systemImage: "qrcode").font(labelFont)
                }
                .buttonStyle(.nolaProminent)
                .controlSize(.large)
                .disabled(!sharing.ready)
                .accessibilityIdentifier("connections.mobile.create")
            }
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func mobileDirectPeerCard(_ info: MacManagedNolaServerInfo) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "wifi")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(MacDesignColor.success)
                Text(relayLabel("connections.share.mobile.lanPeerTitle"))
                    .font(cardTitleFont)
                    .foregroundStyle(.primary)
                Text(relayLabel("connections.share.mobile.lanPeerBadge"))
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(MacDesignColor.success)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2.5)
                    .background(MacDesignColor.success.opacity(colorScheme == .dark ? 0.22 : 0.12), in: Capsule())
                Spacer(minLength: 0)
            }

            Text(relayLabel("connections.share.mobile.lanPeerDesc"))
                .font(.system(size: 14.5))
                .foregroundStyle(.primary.opacity(0.84))
                .fixedSize(horizontal: false, vertical: true)

            if !info.canConnectDirectly {
                localOnlyGuide
            } else {
                stepStrip([
                    relayLabel("connections.steps.lan1"),
                    relayLabel("connections.steps.lan2"),
                    relayLabel("connections.steps.lan3"),
                ])

                HStack(spacing: 8) {
                    Text(relayLabel("connections.remote.serverUrl"))
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(.primary)
                    Spacer(minLength: 8)
                    Text(verbatim: info.origin.absoluteString)
                        .font(codeFont)
                        .foregroundStyle(.primary)
                        .textSelection(.enabled)
                    let copyLabel = copiedTag == "lan-addr" ? relayLabel("copied")
                        : String(localized: "mac.settings.server.copy_address", table: "ServerCenter")
                    Button {
                        copyValue(info.origin.absoluteString, tag: "lan-addr")
                    } label: {
                        Image(systemName: copiedTag == "lan-addr" ? "checkmark" : "doc.on.doc")
                            .frame(width: 26, height: 24)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(copyLabel)
                    .help(copyLabel)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(
                    colorScheme == .dark ? Color.white.opacity(0.045) : Color.black.opacity(0.03),
                    in: RoundedRectangle(cornerRadius: 10)
                )

                directAccessToken(info)
                sharedTokenNotice

                if let setup = info.connectionSetupText {
                    copyHostSetupButton(setup, tag: "mobile-setup")
                        .buttonStyle(MacActionButtonStyle())
                        .accessibilityIdentifier("connections.mobile.copySetup")
                }
            }
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .accessibilityIdentifier("connections.mobile.direct")
    }

    private func mobileQR(_ grid: CGImage) -> some View {
        // Integer-sized modules and a four-module quiet zone even inside the rounded corners.
        let module = max(2, floor(300 / CGFloat(grid.width + 8)))
        return Image(grid, scale: 1 / module, label: Text(relayLabel("connections.share.mobile.step2Title")))
            .interpolation(.none)
            .fixedSize()
            .padding(4 * module + 8)
            .background(Color.white, in: RoundedRectangle(cornerRadius: 10))
            .privacySensitive()
    }

    private func mobileInstructions(_ pair: MacConnRelayPairPayload, sharing: MacConnectionSharing) -> some View {
        let expiry = Date(timeIntervalSince1970: pair.expires_at_sec)
        let time = expiry.formatted(.dateTime.month().day().hour().minute().locale(locale))
        let nodes = sharing.status?.relay_health ?? []
        let online = sharing.canShareMobile
        let connecting = sharing.status?.paired_devices.contains(where: { $0.id == pair.device_id }) != true
            || (sharing.status?.enabled == true && nodes.contains { !$0.connected && $0.last_error == nil })
        return VStack(alignment: .leading, spacing: 12) {
            Group {
                if online {
                    Label(relayLabel("connections.share.lanPending"), systemImage: "clock.arrow.circlepath")
                } else if connecting && !sharing.readFailed {
                    Label(relayLabel("connections.share.mobile.relayStarting"), systemImage: "network")
                } else {
                    Label(relayLabel("connections.share.mobile.relayUnavailable"), systemImage: "exclamationmark.triangle")
                }
            }
            .font(bodyFont.weight(.medium))
            .fixedSize(horizontal: false, vertical: true)
            if online {
                Text(relayLabel("connections.share.mobile.number", ["id": pair.device_id.suffix(6).uppercased()]))
                    .font(bodyFont.weight(.semibold))
                    .accessibilityIdentifier("connections.mobile.invitationNumber")
                let guide = sharing.mobileCode == nil ? "connections.share.mobile.linkGuide"
                    : "connections.share.mobile.step2Guide"
                Text(relayLabel(guide))
                    .font(bodyFont)
                    .fixedSize(horizontal: false, vertical: true)
            } else if !connecting && sharing.info.canConnectDirectly {
                Text(relayLabel("connections.share.mobile.lanFallback"))
                    .font(bodyFont)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Label(relayLabel("connections.share.mobile.timeLeft", ["time": time]), systemImage: "clock")
                .font(controlFont)
            if online {
                Button {
                    sharing.expireMobileIfNeeded()
                    guard sharing.canShareMobile, sharing.mobile?.device_id == pair.device_id else { return }
                    copyValue(pair.pairing_url, tag: "mobile-link")
                } label: {
                    Label(copiedTag == "mobile-link" ? relayLabel("copied") : relayLabel("copyLink"),
                          systemImage: copiedTag == "mobile-link" ? "checkmark" : "doc.on.doc")
                }
                .buttonStyle(.nolaProminent)
                .controlSize(.large)
                .disabled(!sharing.ready)
                .accessibilityIdentifier("connections.mobile.copy")
            }
        }
    }

    private func workerStepCard(_ sharing: MacConnectionSharing) -> some View {
        let model = sharing.worker
        return VStack(alignment: .leading, spacing: 16) {
            if let invite = model.invitation {
                TimelineView(.explicit([Date.now, invite.deadline])) { _ in
                    if sharing.canShareLANWorker(invite.id) {
                        lanInstructions(invite)
                    } else if invite.localOnly, model.canShareLAN(invite.id) {
                        VStack(alignment: .leading, spacing: 12) {
                            Label(relayLabel("connections.share.worker.localOnly"), systemImage: "exclamationmark.triangle")
                                .font(bodyFont)
                                .fixedSize(horizontal: false, vertical: true)
                            Button(relayLabel("revoke"), role: .destructive) { pendingChange = .lan(invite.access) }
                                .buttonStyle(MacActionButtonStyle())
                                .disabled(sharing.mutating)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    } else if !model.readFailed {
                        Text(workerLabel("pairCodeEnded")).font(bodyFont)
                    }
                }
            } else if let invite = model.relayInvitation {
                TimelineView(.explicit([Date.now, invite.deadline])) { _ in
                    if sharing.canShareRelayWorker(invite.deviceID) {
                        relayInstructions(invite)
                    } else if invite.deadline <= .now {
                        Text(relayLabel("connections.share.expired")).font(bodyFont)
                    } else if !sharing.readFailed {
                        let connecting = sharing.status?.enabled == true
                            && sharing.status?.relay_health.contains(where: { !$0.connected && $0.last_error == nil }) == true
                        let message = connecting ? relayLabel("connections.share.mobile.relayStarting")
                            : relayLabel("connections.share.relay") + " · " + relayLabel("offline")
                        Label(message, systemImage: connecting ? "network" : "exclamationmark.triangle")
                            .font(bodyFont)
                        Button(workerLabel("refresh")) { Task { await sharing.refresh() } }
                            .buttonStyle(MacActionButtonStyle())
                            .disabled(sharing.mutating)
                    }
                }
            } else {
                if !model.connectedName.isEmpty {
                    Label(workerLabel("pairComplete", ["name": model.connectedName]), systemImage: "checkmark.circle")
                        .font(bodyFont)
                } else if model.expired {
                    Text(relayLabel("connections.share.expired")).font(bodyFont)
                }
                workerFields(sharing)
            }
        }
        .onChange(of: model.invitation?.id) { _, _ in commandExpanded = false }
        .onChange(of: model.relayInvitation?.deviceID) { _, _ in commandExpanded = false }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func workerFields(_ sharing: MacConnectionSharing) -> some View {
        @Bindable var model = sharing.worker
        let relay = workerNetworkMode == .relay
        return VStack(alignment: .leading, spacing: 14) {
            Text(relayLabel("connections.share.worker.step2Title")).font(cardTitleFont)
            stepStrip([
                relayLabel("connections.steps.workerSend1"),
                relayLabel("connections.steps.workerSend2"),
                relayLabel("connections.steps.workerSend3"),
            ])
            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 12) {
                GridRow {
                    Text(workerLabel("pairDeviceOS")).font(labelFont)
                    Picker(workerLabel("pairDeviceOS"), selection: $model.draft.os) {
                        Text(verbatim: "Windows").tag("windows")
                        Text(verbatim: "macOS").tag("macos")
                        Text(verbatim: "Linux").tag("linux")
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                }
                GridRow {
                    Text(relayLabel("connections.share.worker.networkMode")).font(labelFont)
                    Picker(relayLabel("connections.share.worker.networkMode"), selection: $workerNetworkMode) {
                        Text(relayLabel("connections.share.worker.modeLan")).tag(WorkerNetworkMode.lan)
                        Text(relayLabel("connections.share.worker.modeRelay")).tag(WorkerNetworkMode.relay)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                }
            }
            .controlSize(.large)
            DisclosureGroup(isExpanded: $workerOptionalExpanded) {
                VStack(alignment: .leading, spacing: 12) {
                    Picker(workerLabel("modelSource"), selection: $model.draft.modelSource) {
                        Text(workerLabel("hostModel")).tag("host")
                        Text(workerLabel("workerModel")).tag("worker")
                        if !relay {
                            Text(workerLabel("delegatedModel")).tag("delegated")
                        }
                    }
                    if relay && model.draft.modelSource == "delegated" {
                        Label(workerLabel("relayModelChoice"), systemImage: "exclamationmark.triangle")
                            .font(bodyFont)
                            .foregroundStyle(MacDesignColor.warning)
                            .fixedSize(horizontal: false, vertical: true)
                    } else if model.draft.modelSource != "delegated" {
                        let workerNote = model.draft.os == "windows" ? workerLabel("workerNoteWindows") : workerLabel("workerNote")
                        Text(model.draft.modelSource == "host" ? workerLabel("hostNote") : workerNote)
                            .font(bodyFont)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    LabeledContent(workerLabel("nodeIdLabel")) {
                        TextField(workerLabel("nodeIdLabel"), text: $model.draft.name, prompt: Text(verbatim: model.target.name))
                            .labelsHidden()
                            .textFieldStyle(.plain)
                            .padding(.horizontal, 12)
                            .frame(maxWidth: .infinity, minHeight: 38)
                            .background(cleanInputBackground)
                    }
                    Picker(workerLabel("capLabel"), selection: $model.draft.capability) {
                        Text(workerLabel("defaultCap")).tag("default")
                        Text(workerLabel("guiCap")).tag("gui")
                        Text(workerLabel("headlessCap")).tag("headless")
                    }
                }
                .font(controlFont)
                .controlSize(.large)
                .padding(.top, 10)
            } label: {
                Text(relayLabel("connections.share.worker.optionalSettings")).font(controlFont.weight(.medium))
            }
            .disclosureGroupStyle(MacRowDisclosureStyle())
            .onChange(of: workerNetworkMode) { _, mode in
                if mode == .relay && model.draft.modelSource == "delegated" {
                    model.draft.modelSource = "host"
                    workerOptionalExpanded = true
                }
            }
            if !relay && model.draft.modelSource == "delegated" {
                Label(workerLabel("delegatedNote"), systemImage: "exclamationmark.shield")
                    .font(bodyFont)
                    .padding(12)
                    .background(MacDesignColor.warning.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
            }
            if model.nameInUse {
                Label(workerLabel("nameInUse"), systemImage: "exclamationmark.circle").font(bodyFont)
            }
            Text(relay ? relayLabel("connections.share.worker.requireCLI") : workerLabel("tokenScopeNote"))
                .font(bodyFont)
                .fixedSize(horizontal: false, vertical: true)
            Button {
                Task { await sharing.createWorker(relay: relay) }
            } label: {
                HStack(spacing: 8) {
                    if model.mutating { ProgressView().controlSize(.small) }
                    else { Image(systemName: relay ? "terminal" : "number") }
                    Text(relay ? relayLabel("connections.share.worker.generateCmd") : workerLabel("mintToken"))
                        .font(labelFont)
                }
            }
            .disabled(model.nameInUse || (relay && model.draft.modelSource == "delegated") || (relay ? !sharing.ready : !model.loaded || model.readFailed))
            .buttonStyle(.nolaProminent)
            .controlSize(.large)
            .accessibilityIdentifier("connections.worker.create")
        }
        .disabled(sharing.mutating)
    }

    private func lanInstructions(_ invite: AppleWorkerInvitation) -> some View {
        let target = invite.target
        let command = invite.workerCommand
        return VStack(alignment: .leading, spacing: 14) {
            Text(workerLabel("finishThere", ["os": target.platform])).font(cardTitleFont)
            Text(workerLabel(target.instructions)).font(labelFont)
            if target.os == "linux" {
                workerCommand(command, tokenID: invite.id)
            } else {
                Text(workerLabel("pairCompare")).font(bodyFont)
            }
            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 10) {
                GridRow {
                    Text(workerLabel("workerHost")).font(labelFont)
                    Text(verbatim: invite.address).font(codeFont).textSelection(.enabled)
                }
                GridRow {
                    Text(workerLabel("codeLabel")).font(labelFont)
                    Text(verbatim: invite.code)
                        .font(.system(size: 24, weight: .semibold, design: .monospaced))
                        .tracking(2)
                        .textSelection(.enabled)
                        .privacySensitive()
                }
                GridRow {
                    Text(workerLabel("workerPin")).font(labelFont)
                    Text(verbatim: invite.fingerprint).font(codeFont).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(MacDesignColor.surfaceRaised, in: RoundedRectangle(cornerRadius: 12))
            TimelineView(.periodic(from: .now, by: 1)) { context in
                let seconds = max(0, Int(ceil(invite.deadline.timeIntervalSince(context.date))))
                let time = String(format: "%d:%02d", seconds / 60, seconds % 60)
                Text(seconds > 0 ? relayLabel("connections.share.worker.timeLeft", ["time": time]) : workerLabel("pairCodeEnded"))
                    .font(bodyFont.monospacedDigit())
            }
            if target.os != "linux" {
                DisclosureGroup(isExpanded: $commandExpanded) {
                    workerCommand(command, tokenID: invite.id)
                } label: {
                    Text(relayLabel("connections.share.worker.cliOption")).font(controlFont.weight(.medium))
                }
                .disclosureGroupStyle(MacRowDisclosureStyle())
            }
        }
    }

    private func relayInstructions(_ invite: AppleWorkerRelayInvitation) -> some View {
        let isWindows = invite.os == "windows"
        let command = isWindows ? invite.powershellCommand : invite.posixCommand
        return VStack(alignment: .leading, spacing: 14) {
            Text(workerLabel("finishThere", ["os": invite.target.platform])).font(cardTitleFont)
            Text(isWindows ? relayLabel("shellPowerShell") : relayLabel("shellTerminal", ["os": invite.target.platform]))
                .font(labelFont)
            Text(relayLabel("connections.share.worker.waitingHint")).font(bodyFont)
            Text(relayLabel("connections.share.pendingHint")).font(bodyFont)
            copyCommandButton(command) { sharing?.canShareRelayWorker(invite.deviceID) == true }
            DisclosureGroup(isExpanded: $commandExpanded) {
                commandText(command)
            } label: {
                Text(relayLabel("connections.share.worker.showCommand")).font(controlFont.weight(.medium))
            }
            .disclosureGroupStyle(MacRowDisclosureStyle())
        }
    }

    private func workerCommand(_ command: String, tokenID: String) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            commandText(command)
            copyCommandButton(command) { sharing?.canShareLANWorker(tokenID) == true }
        }
    }

    private func commandText(_ command: String) -> some View {
        Text(verbatim: command)
            .font(codeFont)
            .textSelection(.enabled)
            .privacySensitive()
            .fixedSize(horizontal: false, vertical: true)
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(MacDesignColor.surfaceRaised, in: RoundedRectangle(cornerRadius: 10))
    }

    private func copyCommandButton(_ command: String, isCurrent: @escaping () -> Bool) -> some View {
        Button {
            guard isCurrent(), sharing?.mutating == false else { return }
            copyValue(command, tag: "worker-cmd")
        } label: {
            Label(copiedTag == "worker-cmd" ? relayLabel("copied") : relayLabel("copyCmd"),
                  systemImage: copiedTag == "worker-cmd" ? "checkmark" : "doc.on.doc")
        }
        .buttonStyle(.nolaProminent)
        .controlSize(.large)
        .disabled(sharing?.mutating != false)
    }

    private var localOnlyGuide: some View {
        Label(relayLabel("connections.share.mobile.localOnly"), systemImage: "info.circle")
            .font(bodyFont)
            .foregroundStyle(.primary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var sharedTokenNotice: some View {
        Label(relayLabel("connections.share.mobile.lanToken"), systemImage: "key")
            .font(bodyFont)
            .foregroundStyle(.primary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func directAccessToken(_ info: MacManagedNolaServerInfo) -> some View {
        MacHostAccessTokenRow(info: info, copied: copiedTag == "client-tok") {
            guard serverInfo == info else { return }
            copyValue(info.accessToken, tag: "client-tok")
        }
    }

    private func copyHostSetupButton(_ setup: String, tag: String) -> some View {
        Button {
            copyValue(setup, tag: tag)
        } label: {
            Label(
                copiedTag == tag
                    ? relayLabel("copied")
                    : String(localized: "mac.settings.server.copy_setup", table: "ServerCenter"),
                systemImage: copiedTag == tag ? "checkmark" : "doc.on.doc"
            )
            .font(.system(size: 15, weight: .semibold))
        }
        .controlSize(.large)
    }

    private func clientStepCard(info: MacManagedNolaServerInfo) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(relayLabel("connections.share.client.step2Title"))
                .font(cardTitleFont)
                .foregroundStyle(.primary)
            Text(relayLabel("connections.share.client.step2Guide"))
                .font(bodyFont)
                .foregroundStyle(.primary.opacity(0.86))
                .fixedSize(horizontal: false, vertical: true)

            directAccessToken(info)
            sharedTokenNotice
            HStack(spacing: 12) {
                if let setup = info.connectionSetupText {
                    copyHostSetupButton(setup, tag: "client-setup")
                        .buttonStyle(.nolaProminent)
                }
            }
        }
        .padding(22)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func pairedDevicesCard(
        _ sharing: MacConnectionSharing, relayDevices: [AppleRelayDevice], lanEntries: [AppleWorkerAccess]
    ) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(relayLabel("connections.share.pairedDevicesTitle")).font(cardTitleFont)
            ForEach(relayDevices) { device in
                let name = device.shortMobileID.map { relayLabel("connections.share.mobile.device", ["id": $0]) }
                    ?? device.worker_node_id ?? device.label
                deviceRow(icon: device.role == "worker" ? "desktopcomputer" : "iphone",
                          name: name, detail: relayLabel("connections.share.relay"),
                          bound: device.bound, expired: device.expired, disabled: !sharing.ready) {
                    pendingChange = .device(device)
                }
            }
            ForEach(lanEntries) { entry in
                let platform = AppleWorkerTarget(os: entry.os).platform
                deviceRow(icon: "desktopcomputer", name: entry.node_id,
                          detail: platform + " · " + relayLabel("connections.share.lan"),
                          bound: entry.bound, expired: false,
                          disabled: sharing.mutating || sharing.worker.readFailed) {
                    pendingChange = .lan(entry)
                }
            }
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func deviceRow(icon: String, name: String, detail: String, bound: Bool, expired: Bool,
                           disabled: Bool, revoke: @escaping () -> Void) -> some View {
        HStack(spacing: 14) {
            Image(systemName: icon).font(.system(size: 18)).frame(width: 22)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: name).font(labelFont)
                Text(verbatim: detail).font(metaFont).foregroundStyle(.secondary)
            }
            Spacer(minLength: 4)
            let state = bound ? relayLabel("connections.share.paired") : relayLabel("connections.share.lanPending")
            Label(expired ? relayLabel("connections.share.stale") : state,
                  systemImage: expired ? "clock.badge.xmark" : bound ? "checkmark.circle" : "clock")
                .font(controlFont)
            Button(relayLabel("revoke"), role: .destructive, action: revoke)
                .disabled(disabled)
                .accessibilityHint(Text(verbatim: name))
        }
    }

    private func advancedShareDisclosure(info: MacManagedNolaServerInfo) -> some View {
        DisclosureGroup(isExpanded: $advancedShareExpanded) {
            VStack(alignment: .leading, spacing: 20) {
                MacServerWorkspaceSettings(info: info, embedded: true).id(info.hostID)
                Divider()
                if let relayStatus {
                    if let key = sharing?.noticeKey, key != "connections.share.addressChanged" {
                        Label(relayLabel(key), systemImage: "checkmark.circle").font(bodyFont)
                    }
                    Toggle(isOn: Binding(
                        get: { relayStatus.enabled },
                        set: { enabled in Task { await sharing?.configure(["enabled": enabled]) } }
                    )) {
                        Text(relayLabel("enable")).font(labelFont)
                    }
                    .toggleStyle(.macSwitch)
                    .disabled(relayBusy)
                    HStack(spacing: 12) {
                        Text(relayLabel("roomId")).font(labelFont)
                        Text(verbatim: relayStatus.room_id)
                            .font(codeFont)
                            .textSelection(.enabled)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))
                        Button {
                            copyValue(relayStatus.room_id, tag: "room-id")
                        } label: {
                            Image(systemName: copiedTag == "room-id" ? "checkmark" : "doc.on.doc")
                                .font(.system(size: 13, weight: .medium))
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .controlSize(.regular)
                        .help(String(localized: "common.copy"))
                        Spacer()
                        Button(role: .destructive) {
                            pendingChange = .room(relayStatus.room_id)
                        } label: {
                            Label(relayLabel("rotateRoom"), systemImage: "arrow.triangle.2.circlepath")
                        }
                        .controlSize(.regular)
                        .disabled(relayBusy)
                    }

                    VStack(alignment: .leading, spacing: 10) {
                        Text(relayLabel("connections.share.relayModeLabel"))
                            .font(labelFont)
                            .foregroundStyle(.primary)
                        Picker(relayLabel("connections.share.relayModeLabel"), selection: $relayServerMode) {
                            Text(relayLabel("connections.share.relayModeOfficial")).tag(RelayServerMode.official)
                            Text(relayLabel("connections.share.relayModeCustom")).tag(RelayServerMode.custom)
                        }
                        .labelsHidden()
                        .pickerStyle(.segmented)
                        .frame(maxWidth: 520)

                        if relayServerMode == .official {
                            Text(relayStatus.enabled ? relayLabel("nodes") : relayLabel("connections.share.relayOfficialIdleHint"))
                                .font(.system(size: 14.5))
                                .foregroundStyle(.primary.opacity(0.78))
                                .fixedSize(horizontal: false, vertical: true)
                            if (relayStatus.enabled || relayStatus.relay_health.contains(where: \.connected)),
                               !relayStatus.relay_health.isEmpty {
                                HStack(spacing: 8) {
                                    ForEach(relayStatus.relay_health) { node in
                                        HStack(spacing: 6) {
                                            Circle().fill(node.connected ? MacDesignColor.success : Color.secondary).frame(width: 7, height: 7)
                                            let health = node.connected ? relayLabel("connected") : relayLabel("offline")
                                            Text(verbatim: "\(node.id.uppercased()) · \(health)")
                                                .font(metaFont)
                                        }
                                        .padding(.horizontal, 10)
                                        .padding(.vertical, 5)
                                        .background(Color.primary.opacity(0.05), in: Capsule())
                                    }
                                }
                            }
                        } else {
                            Text(relayLabel("customRelaysHint"))
                                .font(.system(size: 14.5))
                                .foregroundStyle(.primary.opacity(0.78))
                                .fixedSize(horizontal: false, vertical: true)
                            TextField(
                                relayLabel("customRelayAddresses"),
                                text: $customRelaysText,
                                prompt: Text(verbatim: "wss://relay1.example.com/ws, wss://relay2.example.com/ws").foregroundStyle(.secondary)
                            )
                            .font(codeFont)
                            .textFieldStyle(.plain)
                            .padding(.horizontal, 12)
                            .frame(maxWidth: .infinity, minHeight: 40)
                            .background(cleanInputBackground)
                            HStack(spacing: 10) {
                                Button(relayLabel("saveServers")) { Task { await saveCustomRelays() } }
                                    .buttonStyle(.nolaProminent)
                                    .disabled(relayBusy || customRelaysText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                Button(relayLabel("resetServers")) {
                                    Task {
                                        await sharing?.configure(["reset_relays": true])
                                        if let sharing, !sharing.actionFailed, let updated = sharing.status {
                                            updateRelayEditor(updated)
                                        }
                                    }
                                }
                                .buttonStyle(MacActionButtonStyle())
                                .disabled(relayBusy)
                            }
                        }
                    }
                }
            }
            .padding(.top, 14)
        } label: {
            Text(relayLabel("connections.share.advancedDisclosure"))
                .font(controlFont.weight(.medium))
                .foregroundStyle(.primary)
        }
        .disclosureGroupStyle(MacRowDisclosureStyle())
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    // MARK: - Remote Host
    private var remoteHostSection: some View {
        VStack(alignment: .leading, spacing: 18) {
            if !hostController.savedHosts.isEmpty {
                savedHostsCard
            }

            // Guided Step 1 mode selector (no worker role mixed here!)
            VStack(alignment: .leading, spacing: 14) {
                Text(relayLabel("connections.remote.step1Title"))
                    .font(cardTitleFont)
                    .foregroundStyle(.primary)
                    .accessibilityIdentifier("connections.remote.setup")

                stepStrip([
                    relayLabel("connections.steps.remote1"),
                    relayLabel("connections.steps.remote2"),
                    relayLabel("connections.steps.remote3"),
                ])

                HStack {
                    HStack(spacing: 4) {
                        modePill(selected: remoteMode == .quick, icon: "sparkles", label: relayLabel("connections.remote.modeQuick")) {
                            remoteMode = .quick
                            pasteHint = nil
                        }
                        modePill(selected: remoteMode == .manual, icon: "keyboard", label: relayLabel("connections.remote.modeManual")) {
                            remoteMode = .manual
                        }
                    }
                    .padding(4)
                    .background(
                        Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.055),
                        in: Capsule(style: .continuous)
                    )
                    Spacer(minLength: 0)
                }

                switch remoteMode {
                case .quick:
                    quickConnectCards
                case .manual:
                    manualConnectCard
                }
            }
        }
    }

    private func modePill(selected: Bool, icon: String, label: String, action: @escaping () -> Void) -> some View {
        Button {
            withAnimation(.easeOut(duration: 0.16)) { action() }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: icon).font(.system(size: 13.5, weight: selected ? .semibold : .medium))
                Text(label).font(.system(size: 14.5, weight: selected ? .semibold : .medium))
                    .fixedSize(horizontal: false, vertical: true)
            }
            .foregroundStyle(selected ? Color.primary : Color.secondary)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background { elevatedPillBackground(isSelected: selected) }
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var savedHostsCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(relayLabel("connections.remote.connectedTitle")).font(cardTitleFont)
                Spacer()
                Button {
                    hostController.beginAddingHost()
                    remoteMode = .quick
                } label: {
                    Label(relayLabel("connections.remote.addAnotherAction"), systemImage: "plus")
                        .font(.system(size: 14, weight: .medium))
                }
                .buttonStyle(MacActionButtonStyle())
                .controlSize(.regular)
            }
            ForEach(hostController.savedHosts) { host in
                let isActive = host.id == hostController.activeSavedHostID
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) {
                        savedHostInfo(host, active: isActive)
                        savedHostActions(host, active: isActive).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        savedHostInfo(host, active: isActive)
                        savedHostActions(host, active: isActive)
                    }
                }
                .padding(14)
                .background(Color.primary.opacity(isActive ? 0.06 : 0.03), in: RoundedRectangle(cornerRadius: 12))
                .overlay(
                    RoundedRectangle(cornerRadius: 12)
                        .strokeBorder(isActive ? MacDesignColor.brand.opacity(0.45) : Color.clear, lineWidth: 1)
                )
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func savedHostInfo(_ host: MacSavedRemoteHost, active: Bool) -> some View {
        let online = active ? hostController.isConnected : hostController.hostProbeResults[host.id]?.reachability == .online
        return HStack(spacing: 12) {
            Image(systemName: active ? "desktopcomputer" : "laptopcomputer")
                .font(.system(size: 18))
                .foregroundStyle(online ? .green : .secondary)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text(verbatim: host.displayName).font(controlFont.weight(.semibold))
                        .lineLimit(2).truncationMode(.middle)
                    if active {
                        Text(relayLabel("connections.remote.activeHostBadge"))
                            .font(metaFont.weight(.medium))
                            .foregroundStyle(.primary)
                            .padding(.horizontal, 8).padding(.vertical, 2)
                            .background(Color.primary.opacity(0.08), in: Capsule())
                    }
                }
                Text(verbatim: host.baseURLString)
                    .font(codeFont).foregroundStyle(.secondary)
                    .lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 0)
        }
    }

    private func savedHostActions(_ host: MacSavedRemoteHost, active: Bool) -> some View {
        HStack(spacing: 10) {
            if host.hasConversationIdentity, let onOpenHostChats {
                Button { onOpenHostChats(host.id) } label: {
                    Label(AppleContinuityText(locale)("hostTitle"), systemImage: "bubble.left.and.bubble.right")
                }
                .buttonStyle(MacActionButtonStyle())
                .accessibilityHint(Text(verbatim: host.displayName))
                .accessibilityIdentifier("connections.hostChats." + host.id)
            }
            if !active {
                Button(macHostLocalized("Switch", "Switch")) { hostController.switchToSavedHost(host) }
                    .buttonStyle(MacActionButtonStyle())
            }
            Button(role: .destructive) { hostPendingRemoval = host } label: {
                Image(systemName: "trash")
            }
            .buttonStyle(.borderless)
            .foregroundStyle(.secondary)
            .accessibilityLabel(String(localized: "Remove Host"))
            .accessibilityHint(Text(verbatim: host.displayName))
        }
        .controlSize(.regular)
    }

    private var quickConnectCards: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 14) {
                VStack(alignment: .leading, spacing: 12) {
                    Label(relayLabel("connections.remote.pasteTitle"), systemImage: "doc.on.clipboard")
                        .font(cardTitleFont)
                    Text(relayLabel("connections.remote.pasteDesc"))
                        .font(bodyFont)
                        .foregroundStyle(.primary.opacity(0.84))
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button {
                        if hostController.importFromPasteboard(), hostController.canVerifyDraft {
                            pasteHint = nil
                            hostController.startSaveAndVerify(managedServer: managedServer, locale: locale)
                        } else {
                            pasteHint = relayLabel("connections.remote.pasteEmptyHint")
                            remoteMode = .manual
                        }
                    } label: {
                        Label(relayLabel("connections.remote.pasteAction"), systemImage: "arrow.right.circle.fill")
                            .font(.system(size: 15, weight: .semibold))
                    }
                    .buttonStyle(.nolaProminent)
                    .controlSize(.large)
                    .disabled(hostController.isChecking)
                }
                .padding(20)
                .frame(minHeight: 170, alignment: .topLeading)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                VStack(alignment: .leading, spacing: 12) {
                    Label(relayLabel("connections.remote.lanTitle"), systemImage: "bonjour")
                        .font(cardTitleFont)
                    Text(relayLabel("connections.remote.lanDesc"))
                        .font(bodyFont)
                        .foregroundStyle(.primary.opacity(0.84))
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button {
                        if hostController.showsLanDiscovery {
                            lanHostBrowser.stop()
                            hostController.showsLanDiscovery = false
                            inlinePairingHostID = nil
                            inlinePairingToken = ""
                        } else {
                            hostController.showsLanDiscovery = true
                            lanHostBrowser.start()
                        }
                    } label: {
                        Label(
                            relayLabel(hostController.showsLanDiscovery ? "connections.remote.scanStop" : "connections.remote.scanStart"),
                            systemImage: hostController.showsLanDiscovery ? "stop.circle" : "wave.3.right"
                        )
                        .font(.system(size: 15, weight: .medium))
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.large)
                }
                .padding(20)
                .frame(minHeight: 170, alignment: .topLeading)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
            .fixedSize(horizontal: false, vertical: true)

            if hostController.showsLanDiscovery {
                let localInfo = serverInfo
                let filteredHosts = lanHostBrowser.hosts.filter { discovered in
                    !managedServer.isManagedHost(discovered.origin, hostID: discovered.hostId)
                }
                let selfWasFiltered = localInfo != nil && filteredHosts.count < lanHostBrowser.hosts.count
                VStack(alignment: .leading, spacing: 12) {
                    HStack(spacing: 8) {
                        if lanHostBrowser.isSearching { ProgressView().controlSize(.small) }
                        Text(lanHostBrowser.isSearching ? relayLabel("connections.remote.scanSearching") : relayLabel("connections.remote.scanHeading"))
                            .font(labelFont)
                    }
                    if filteredHosts.isEmpty {
                        if selfWasFiltered, let localInfo {
                            Text(String(format: relayLabel("connections.remote.scanFilteredSelf"), localInfo.origin.host ?? localInfo.origin.absoluteString))
                                .font(bodyFont).foregroundStyle(.primary.opacity(0.8))
                        } else {
                            Text(relayLabel("connections.remote.scanEmpty"))
                                .font(bodyFont).foregroundStyle(.primary.opacity(0.75))
                        }
                    } else {
                        ForEach(filteredHosts) { discovered in
                            let isInlinePairing = inlinePairingHostID == discovered.id
                                && hostController.importedHostOrigin == discovered.origin
                                && hostController.hostExpectedID == (discovered.hostId ?? "")
                            VStack(alignment: .leading, spacing: 10) {
                                HStack(spacing: 12) {
                                    Image(systemName: "desktopcomputer").font(.system(size: 16)).foregroundStyle(MacDesignColor.brand)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(discovered.displayName).font(controlFont.weight(.semibold))
                                        Text(verbatim: discovered.origin.absoluteString).font(codeFont).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    if !isInlinePairing {
                                        Button(relayLabel("connections.remote.pairAction")) {
                                            withAnimation(.easeOut(duration: 0.16)) {
                                                inlinePairingHostID = discovered.id
                                                inlinePairingToken = ""
                                                hostController.selectDiscoveredHost(discovered, keepDiscoveryOpen: true)
                                            }
                                        }
                                        .buttonStyle(.nolaProminent)
                                        .controlSize(.regular)
                                    }
                                }
                                if isInlinePairing {
                                    Divider()
                                    Text(relayLabel("connections.remote.pairInlinePrompt"))
                                        .font(.system(size: 14, weight: .medium))
                                        .foregroundStyle(.primary.opacity(0.88))
                                    HStack(spacing: 10) {
                                        SecureField(
                                            macHostLocalized("Access token", "Access token"),
                                            text: $inlinePairingToken,
                                            prompt: Text(macHostLocalized("Access token", "Access token")).foregroundStyle(.secondary)
                                        )
                                        .font(controlFont)
                                        .textFieldStyle(.plain)
                                        .padding(.horizontal, 12)
                                        .frame(maxWidth: .infinity, minHeight: 38)
                                        .background(cleanInputBackground)
                                        .disabled(hostController.isChecking)
                                        Button(macHostLocalized("mac.settings.host.save_verify", "Save & Verify")) {
                                            guard hostController.importedHostOrigin == discovered.origin,
                                                  hostController.hostURL == discovered.origin.absoluteString,
                                                  hostController.hostExpectedID == (discovered.hostId ?? "") else { return }
                                            hostController.hostToken = inlinePairingToken
                                            inlinePairingToken = ""
                                            hostController.markEdited()
                                            hostController.startSaveAndVerify(managedServer: managedServer, locale: locale)
                                        }
                                        .buttonStyle(.nolaProminent)
                                        .controlSize(.regular)
                                        .disabled(hostController.isChecking || inlinePairingToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                        Button(macHostLocalized("Cancel", "Cancel")) {
                                            withAnimation(.easeOut(duration: 0.14)) {
                                                inlinePairingHostID = nil
                                                inlinePairingToken = ""
                                                hostController.cancelAddingHost()
                                            }
                                        }
                                        .buttonStyle(MacActionButtonStyle())
                                        .controlSize(.regular)
                                    }
                                }
                            }
                            .padding(14)
                            .background(colorScheme == .dark ? Color.white.opacity(0.05) : Color.white, in: RoundedRectangle(cornerRadius: 12))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12)
                                    .strokeBorder(isInlinePairing ? MacDesignColor.brand.opacity(0.45) : MacDesignColor.hairline, lineWidth: 1)
                            )
                        }
                    }
                }
                .padding(16)
                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14))
            }

            statusLine
        }
    }

    private var manualConnectCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let pasteHint {
                Label(pasteHint, systemImage: "info.circle")
                    .font(bodyFont)
                    .foregroundStyle(.primary.opacity(0.88))
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(MacDesignColor.brand.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
            }

            statusLine

            VStack(alignment: .leading, spacing: 6) {
                Text(relayLabel("connections.remote.serverUrl")).font(labelFont)
                TextField(
                    relayLabel("connections.remote.serverUrl"),
                    text: Binding(
                        get: { hostController.hostURL },
                        set: { next in
                            var url = hostController.hostURL
                            var tok = hostController.hostToken
                            var expected = hostController.hostExpectedID
                            var origin = hostController.importedHostOrigin
                            guard MacHostURLDraftEdit.apply(newURL: next, hostURL: &url, hostToken: &tok, hostExpectedID: &expected, importedHostOrigin: &origin) else { return }
                            hostController.hostURL = url
                            hostController.hostToken = tok
                            hostController.hostExpectedID = expected
                            hostController.importedHostOrigin = origin
                            hostController.markEdited()
                        }
                    ),
                    prompt: Text(verbatim: "http://192.168.1.10:5001").foregroundStyle(.secondary)
                )
                .font(codeFont)
                .textFieldStyle(.plain)
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity, minHeight: 40)
                .background(cleanInputBackground)
                .disabled(hostController.isChecking)
            }

            VStack(alignment: .leading, spacing: 6) {
                Text(macHostLocalized("Access token", "Access token")).font(labelFont)
                SecureField(
                    macHostLocalized("Access token", "Access token"),
                    text: Binding(
                        get: { hostController.hostToken },
                        set: { next in
                            if next != hostController.hostToken {
                                hostController.importedHostOrigin = nil
                                hostController.hostExpectedID = ""
                            }
                            hostController.hostToken = next
                            hostController.markEdited()
                        }
                    ),
                    prompt: Text(
                        hostController.hasSavedHostToken && hostController.draftMatchesSavedHost
                            ? "••••••••"
                            : macHostLocalized("Access token", "Access token")
                    ).foregroundStyle(.secondary)
                )
                .font(controlFont)
                .textFieldStyle(.plain)
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity, minHeight: 40)
                .background(cleanInputBackground)
                .disabled(hostController.isChecking)
            }

            HStack(alignment: .center, spacing: 12) {
                Label(macHostLocalized("mac.settings.host.security", "The access token is stored in Keychain and is sent only to this host."), systemImage: "lock.shield")
                    .font(.system(size: 13.5))
                    .foregroundStyle(.primary.opacity(0.76))
                Spacer()
                Button {
                    hostController.startSaveAndVerify(managedServer: managedServer, locale: locale)
                } label: {
                    Label(
                        hostController.isChecking
                            ? macHostLocalized("mac.settings.host.status.checking", "Verifying connection…")
                            : macHostLocalized("mac.settings.host.save_verify", "Save & Verify"),
                        systemImage: "checkmark.shield"
                    )
                    .font(.system(size: 15, weight: .semibold))
                }
                .buttonStyle(.nolaProminent)
                .controlSize(.large)
                .disabled(hostController.isChecking || !hostController.canVerifyDraft)
            }

            DisclosureGroup(isExpanded: $cliGuideExpanded) {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 10) {
                        Text(verbatim: "nola server --host 0.0.0.0 --port 5001")
                            .font(codeFont.weight(.medium))
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Button {
                            copyValue("nola server --host 0.0.0.0 --port 5001", tag: "host-cli")
                        } label: {
                            Label(
                                relayLabel(copiedTag == "host-cli" ? "copied" : "copyCmd"),
                                systemImage: copiedTag == "host-cli" ? "checkmark" : "doc.on.doc"
                            )
                            .font(.system(size: 13.5, weight: .medium))
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .controlSize(.regular)
                    }
                    .padding(12)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
                    Text(macHostLocalized("mac.settings.host.guide.copy", "Copy the address and startup access token below. Use a trusted private network or HTTPS."))
                        .font(bodyFont)
                        .foregroundStyle(.primary.opacity(0.86))
                }
                .padding(.top, 10)
            } label: {
                Label(relayLabel("connections.remote.serverStartGuide"), systemImage: "terminal")
                    .font(controlFont.weight(.medium))
            }
            .disclosureGroupStyle(MacRowDisclosureStyle())
        }
        .padding(22)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private var receiverCard: some View {
        MacWorkerSettings(environment: managedServer.environment)
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    @ViewBuilder
    private var statusLine: some View {
        switch hostController.connectionState {
        case .connected(let report):
            Label("\(report.displayName) · \(report.origin)", systemImage: "checkmark.circle.fill")
                .font(bodyFont.weight(.medium))
                .foregroundStyle(MacDesignColor.success)
        case .checking:
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(macHostLocalized("mac.settings.host.status.checking", "Verifying connection…")).font(bodyFont)
            }
        case .failed(let message):
            Label(message, systemImage: "exclamationmark.triangle.fill")
                .font(bodyFont)
                .foregroundStyle(MacDesignColor.danger)
        case .unverified:
            Label(macHostLocalized("mac.settings.host.status.unverified", "Saved, not verified"), systemImage: "network.badge.shield.half.filled")
                .font(bodyFont)
                .foregroundStyle(MacDesignColor.warning)
        case .notConfigured:
            EmptyView()
        }
    }

    // MARK: - Relay Helpers
    private func updateRelayEditor(_ status: MacConnRelayStatusPayload) {
        let official = status.isOfficialRelays
        relayServerMode = official ? .official : .custom
        customRelaysText = official ? "" : status.relays.joined(separator: ", ")
    }

    private func saveCustomRelays() async {
        let relays = customRelaysText
            .split(whereSeparator: { $0 == "," || $0.isNewline })
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        guard !relays.isEmpty else { return }
        await sharing?.configure(["relays": relays])
    }

    private func copyValue(_ value: String, tag: String) {
        copyTimer?.cancel()
        NSPasteboard.general.clearContents()
        copyFailed = !NSPasteboard.general.setString(value, forType: .string)
        copiedTag = copyFailed ? nil : tag
        copyTimer = Task {
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            copiedTag = nil
        }
    }
}
