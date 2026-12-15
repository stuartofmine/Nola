// SPDX-License-Identifier: Apache-2.0
import Foundation
import Combine

nonisolated struct MacModelAcquisitionEvent: Decodable, Sendable {
    struct EngineVariant: Decodable, Equatable, Hashable, Identifiable, Sendable {
        let id: String
        let label: String
        let os: String?
        let arch: String?
        let backend: String?
        let recommended: Bool?
    }
    struct EngineStatus: Decodable, Equatable, Sendable {
        let engine: String
        let ready: Bool
        let canInstall: Bool
        let guideUrl: String?
        let reason: String
        let availableVariants: [EngineVariant]?
        let recommendedVariant: String?
        let installedVariant: String?
        let releaseTag: String?
        let managed: Bool?
    }
    struct SetupResult: Decodable, Sendable {
        let ok: Bool?
        let error: String?
        let phase: String?
        let downloadedBytes: Int64?
        let totalBytes: Int64?
        let speedBytesPerSec: Double?
        let percent: Double?
    }
    let engineStatus: EngineStatus?
    let setup: SetupResult?
    let phase: String?
    let percent: Double?
    let speedBytesPerSec: Double?
    let error: String?
    struct Hardware: Decodable, Sendable {
        let cpu: String?
        let cores: Int?
        let memoryBytes: Int64?
        let gpu: String?
        let gpuMemoryBytes: Int64?
        let unifiedMemory: Bool
        let freeDiskBytes: Int64?
    }
    struct Candidate: Decodable, Sendable, Equatable {
        let repository: String
        let revision: String
        let downloadBytes: Int64
        let estimatedMemoryBytes: Int64
        let contextTokens: Int
        let nativeContextKnown: Bool?
        let nativeContextTokens: Int?
        let contextLimitReason: String?
        let variant: String?
        let device: String?
        let plan: [String: MacCanonicalJSONValue]

        var stableRowID: String {
            "\(repository)@\(revision):\(variant ?? "")"
        }

        var estimates256K: Bool { nativeContextKnown == true && contextTokens >= 262_144 }

        var displayTitle: String {
            let repoName = repository.split(separator: "/").last.map(String.init) ?? repository
            let suffixes = ["-MLX-4bit", "-MLX-8bit", "-MLX-6bit", "-MLX", "-mlx", "-GGUF", "-gguf", "-4bit", "-8bit", "-bf16", "-fp16"]
            var cleaned = repoName
            for suffix in suffixes where cleaned.hasSuffix(suffix) {
                cleaned = String(cleaned.dropLast(suffix.count))
            }
            return cleaned.replacingOccurrences(of: "-", with: " ").trimmingCharacters(in: .whitespaces)
        }

        func fitBadge(deviceMemoryBytes: Int64?) -> (label: String, isComfortable: Bool) {
            if let total = deviceMemoryBytes, total > 0 {
                let ratio = Double(estimatedMemoryBytes) / Double(total)
                if ratio <= 0.65 {
                    return (String(localized: "local.acquire.fit.smooth"), true)
                }
                if ratio <= 0.90 {
                    return (String(localized: "local.acquire.fit.moderate"), true)
                }
                return (String(localized: "local.acquire.fit.tight"), false)
            }
            return estimatedMemoryBytes <= 6_000_000_000
                ? (String(localized: "local.acquire.fit.smooth"), true)
                : (String(localized: "local.acquire.fit.moderate"), true)
        }

        var contextDescription: String {
            let estimate = contextTokens.formatted()
            if estimates256K {
                return String(format: String(localized: "local.acquire.context.meets_256k"), estimate)
            }
            if nativeContextKnown != true || contextLimitReason == "metadata_unknown" {
                return String(format: String(localized: "local.acquire.context.unverified_256k"), estimate)
            }
            if contextLimitReason == "native_limit", let limit = nativeContextTokens, limit < 262_144 {
                return String(format: String(localized: "local.acquire.context.native_limit_256k"), estimate, limit.formatted())
            }
            return String(format: String(localized: "local.acquire.context.below_256k"), estimate)
        }
    }
    let hardware: Hardware?
    let reason: String?
    let recommendationSource: String?
    struct Installed: Decodable, Sendable { let id: String }
    let candidates: [Candidate]?
    let model: Installed?
    let downloadedBytes: Int64?
    let totalBytes: Int64?
    let removed: Bool?
}

nonisolated struct MacModelAcquisitionClient: Sendable {
    let executable: URL?
    let root: URL
    let environment: [String: String]
    let engineEnvironment: [String: String]

    init(executable: URL? = Bundle.main.url(forAuxiliaryExecutable: "nola-runtime"),
         root: URL = MacLocalModelProfile.modelsRoot,
         environment: [String: String]? = nil) {
        self.executable = executable
        self.root = root
        let isolated = environment ?? MacAppEnvironment.shared.launchAgentEnvironment(projectURL: MacAppEnvironment.shared.scratchWorkspaceURL)
        self.environment = isolated
        if let environment {
            engineEnvironment = environment
        } else {
            var user = isolated
            user["HOME"] = MacAppEnvironment.realUserHomeDirectory.path
            user.removeValue(forKey: "NOLA_HOME")
            for key in ["NOLA_LLAMA_SERVER", "NOLA_VLLM_BIN", "NOLA_RUNTIMES_DIR", "NOLA_HOME", "NOLA_LLAMA_BACKEND", "NOLA_LLAMA_VARIANT", "TMPDIR", "LANG", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY"] {
                user[key] = ProcessInfo.processInfo.environment[key]
            }
            for key in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
                user[key] = ProcessInfo.processInfo.environment[key]
            }
            engineEnvironment = user
        }
    }

    func engineStatus(_ engine: MacLocalInferenceEngine, install: Bool = false) async throws -> MacModelAcquisitionEvent.EngineStatus {
        if install {
            let outcome = try await setupEngine(engine)
            if let error = outcome.setupError {
                throw NSError(domain: "MacModelAcquisitionClient", code: 1, userInfo: [NSLocalizedDescriptionKey: error])
            }
            return outcome.status
        }
        let result = try await run(arguments: ["engine-status", engine.rawValue], environment: engineEnvironment)
        guard let status = result.engineStatus, status.engine == engine.rawValue else { throw CocoaError(.fileReadCorruptFile) }
        return status
    }

    func setupEngine(
        _ engine: MacLocalInferenceEngine,
        variant: String? = nil,
        event: @escaping @MainActor @Sendable (MacModelAcquisitionEvent) -> Void = { _ in }
    ) async throws -> (status: MacModelAcquisitionEvent.EngineStatus, setupError: String?) {
        var arguments = ["setup-engine", engine.rawValue, "--install"]
        if let variant = variant?.trimmingCharacters(in: .whitespacesAndNewlines), !variant.isEmpty {
            arguments.append(contentsOf: ["--variant", variant])
        }
        var env = engineEnvironment
        env["NOLA_ALLOW_ENGINE_AUTO_INSTALL"] = "1"
        let result = try await run(arguments: arguments, environment: env, event: event)
        guard let status = result.engineStatus, status.engine == engine.rawValue else { throw CocoaError(.fileReadCorruptFile) }
        let rawError = result.setup?.error ?? result.error
        let trimmedError = rawError?.trimmingCharacters(in: .whitespacesAndNewlines)
        let setupError: String?
        if let trimmedError, !trimmedError.isEmpty {
            setupError = trimmedError
        } else if result.setup?.ok == false {
            setupError = String(localized: "local.engine.install_failed_generic")
        } else {
            setupError = nil
        }
        return (status, setupError)
    }

    func removeEngineRuntime(_ engine: MacLocalInferenceEngine) async throws -> MacModelAcquisitionEvent.EngineStatus {
        let result = try await run(arguments: ["remove-engine", engine.rawValue], environment: engineEnvironment)
        if let status = result.engineStatus, status.engine == engine.rawValue {
            return status
        }
        if result.removed == true {
            return try await engineStatus(engine)
        }
        throw CocoaError(.fileReadCorruptFile)
    }

    func hardware() async throws -> MacModelAcquisitionEvent {
        try await run(arguments: ["hardware"])
    }

    func recommend(engine: MacLocalInferenceEngine, source: String, query: String) async throws -> MacModelAcquisitionEvent {
        try await run(arguments: ["recommend", engine.rawValue, source] + (query.isEmpty ? [] : [query]))
    }

    func confirm(engine: MacLocalInferenceEngine, source: String, candidate: MacModelAcquisitionEvent.Candidate,
                 event: @escaping @MainActor @Sendable (MacModelAcquisitionEvent) -> Void = { _ in }) async throws -> MacModelAcquisitionEvent {
        let plan = try JSONEncoder().encode(candidate.plan)
        return try await run(arguments: ["confirm", engine.rawValue, source, String(decoding: plan, as: UTF8.self)], event: event)
    }

    func remove(_ id: String) async throws {
        let result = try await run(arguments: ["remove", id], event: { _ in })
        guard result.removed == true else { throw CocoaError(.fileReadCorruptFile) }
    }

    private func run(arguments: [String], environment: [String: String]? = nil,
                     event: @escaping @MainActor @Sendable (MacModelAcquisitionEvent) -> Void = { _ in }) async throws -> MacModelAcquisitionEvent {
        guard let executable else { throw CocoaError(.executableNotLoadable) }
        let process = Process()
        process.executableURL = executable
        process.arguments = ["model", "acquire"] + arguments
        var env = environment ?? self.environment
        env["NOLA_MODELS_ROOT"] = root.path
        process.environment = env
        let session = MacLocalAgentProcessSession(process: process, inputPipe: Pipe(), outputPipe: Pipe(), errorPipe: Pipe())
        try Task.checkCancellation()
        try session.launch()
        try? session.input.close()
        let diagnostics = Task.detached {
            var output = Data()
            while let chunk = try? session.error.read(upToCount: 16_384), !chunk.isEmpty {
                output.append(chunk)
                if output.count > 8192 { output.removeFirst(output.count - 8192) }
            }
            return String(decoding: output, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        defer { session.releaseResources() }
        return try await withTaskCancellationHandler {
            var final: MacModelAcquisitionEvent?
            do {
                for try await line in session.output.bytes.lines where !line.isEmpty {
                    let update = try JSONDecoder().decode(MacModelAcquisitionEvent.self, from: Data(line.utf8))
                    if update.model != nil || update.candidates != nil || update.hardware != nil || update.removed != nil || update.engineStatus != nil || update.setup != nil { final = update }
                    await event(update)
                }
            } catch {
                await session.shutdownAndDrain()
                throw error
            }
            let exit = await session.waitForExit()
            let detail = await diagnostics.value
            try Task.checkCancellation()
            if exit.status != 0 || exit.signaled {
                throw MacLocalAgentRuntimeError.processFailed(exit.status, detail)
            }
            guard let final else { throw CocoaError(.fileReadCorruptFile) }
            return final
        } onCancel: {
            Task { await session.shutdownAndDrain() }
        }
    }
}

@MainActor
final class MacLocalModelAcquisition: ObservableObject {
    struct EngineInstallProgress: Equatable {
        var phase: String?
        var downloadedBytes: Int64?
        var totalBytes: Int64?
        var speedBytesPerSec: Double?
        var percent: Double?

        var fraction: Double? {
            if let percent, percent.isFinite {
                return min(1, max(0, percent > 1 ? percent / 100.0 : percent))
            }
            if let done = downloadedBytes, let total = totalBytes, total > 0 {
                return min(1, max(0, Double(done) / Double(total)))
            }
            return nil
        }
    }

    enum EngineState: Equatable {
        case checking
        case installing(EngineInstallProgress)
        case removing
        case detected(MacModelAcquisitionEvent.EngineStatus)
        case failed(MacModelAcquisitionEvent.EngineStatus?, String)

        var ready: Bool {
            if case .detected(let status) = self { return status.ready }
            return false
        }
    }

    struct DownloadTaskState: Identifiable, Equatable {
        enum Status: Equatable {
            case queued
            case downloading
            case verifying
            case failed(String)
            case completed(String)

            var isActive: Bool {
                switch self {
                case .queued, .downloading, .verifying: return true
                case .failed, .completed: return false
                }
            }
        }

        let id: String
        let candidate: MacModelAcquisitionEvent.Candidate
        let engine: MacLocalInferenceEngine
        let source: String
        var status: Status
        var receivedBytes: Int64
        var totalBytes: Int64
        var speedBytesPerSecond: Double
        var estimatedRemainingSeconds: Double?
        var startedAt: Date

        var fraction: Double {
            guard totalBytes > 0 else { return 0 }
            return min(1, max(0, Double(receivedBytes) / Double(totalBytes)))
        }
    }

    @Published private(set) var engines: [MacLocalInferenceEngine: EngineState] = [:]
    @Published private(set) var engineOperations: Set<MacLocalInferenceEngine> = []
    static let shared = MacLocalModelAcquisition()
    enum Phase: Equatable { case idle, searching, choosing, installed(String), failed(String) }
    @Published private(set) var phase: Phase = .idle
    @Published private(set) var candidates: [MacModelAcquisitionEvent.Candidate] = []
    @Published private(set) var hardware: MacModelAcquisitionEvent.Hardware?
    @Published private(set) var hardwareError: String?
    @Published private(set) var reason: String?
    @Published private(set) var recommendationSource: String?
    @Published var query = ""
    private var recommendedFor: (engine: MacLocalInferenceEngine, source: String, query: String)?
    @Published private(set) var activeDownloads: [String: DownloadTaskState] = [:]
    @Published private(set) var lastInstalledModelID: String?
    private struct RecommendationCacheKey: Hashable {
        let engine: MacLocalInferenceEngine
        let source: String
        let query: String
    }
    private struct CachedRecommendation {
        let candidates: [MacModelAcquisitionEvent.Candidate]
        let reason: String?
        let recommendationSource: String?
        let hardware: MacModelAcquisitionEvent.Hardware?
        let cachedAt: Date
    }
    private var recommendationCache: [RecommendationCacheKey: CachedRecommendation] = [:]
    private var engineCheckedAt: [MacLocalInferenceEngine: Date] = [:]
    private let recommendationCacheTTL: TimeInterval = 1800
    private let engineCacheTTL: TimeInterval = 300
    private let client: MacModelAcquisitionClient
    private var searchTask: Task<Void, Never>?
    private var downloadTasks: [String: Task<Void, Never>] = [:]
    private var engineTasks: [MacLocalInferenceEngine: Task<Void, Never>] = [:]
    private var generation = UUID()

    static var defaultDownloadSource: String {
        defaultDownloadSource(timeZone: .current, locale: .current)
    }

    static func defaultDownloadSource(timeZone: TimeZone, locale: Locale) -> String {
        let chinaTimeZones: Set<String> = [
            "Asia/Shanghai", "Asia/Chongqing", "Asia/Harbin", "Asia/Urumqi",
            "Asia/Hong_Kong", "Asia/Macau", "Asia/Taipei", "PRC"
        ]
        let isUTC8 = timeZone.secondsFromGMT() == 8 * 3600
        let isChineseLocale = locale.language.languageCode?.identifier == "zh"
            || locale.region?.identifier == "CN"
            || locale.identifier.lowercased().hasPrefix("zh")
        if isUTC8 && (chinaTimeZones.contains(timeZone.identifier) || isChineseLocale) {
            return "modelscope"
        }
        if locale.region?.identifier == "CN" || locale.identifier.lowercased().hasPrefix("zh-hans") || locale.identifier.lowercased().hasPrefix("zh_hans") {
            return "modelscope"
        }
        return "huggingface"
    }

    static func parseDirectInput(_ raw: String) -> (source: String?, query: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return (nil, "") }
        let normalizedURLString = trimmed.contains("://") ? trimmed : (
            (trimmed.hasPrefix("huggingface.co/") || trimmed.hasPrefix("www.huggingface.co/")
             || trimmed.hasPrefix("hf-mirror.com/") || trimmed.hasPrefix("modelscope.cn/")
             || trimmed.hasPrefix("www.modelscope.cn/")) ? "https://" + trimmed : trimmed
        )
        if let url = URL(string: normalizedURLString), let host = url.host?.lowercased() {
            let parts = url.pathComponents.filter { $0 != "/" && !$0.isEmpty }
            if host == "huggingface.co" || host == "www.huggingface.co" || host == "hf-mirror.com" || host == "www.hf-mirror.com" {
                let repoParts = parts.first == "models" ? Array(parts.dropFirst()) : parts
                if repoParts.count >= 2 {
                    return ("huggingface", "\(repoParts[0])/\(repoParts[1])")
                }
            } else if host == "modelscope.cn" || host == "www.modelscope.cn" {
                let repoParts = parts.first == "models" ? Array(parts.dropFirst()) : parts
                if repoParts.count >= 2 {
                    return ("modelscope", "\(repoParts[0])/\(repoParts[1])")
                }
            }
        }
        return (nil, trimmed)
    }

    static func formatGigabytes(_ bytes: Int64) -> String {
        guard bytes > 0 else { return "0 GB" }
        let gb = Double(bytes) / 1_000_000_000.0
        if gb < 0.1 {
            let mb = Double(bytes) / 1_000_000.0
            return "\(Int(mb.rounded())) MB"
        }
        return gb.formatted(.number.precision(.fractionLength(0...1))) + " GB"
    }

    static func formatETA(_ seconds: Double?) -> String? {
        guard let seconds, seconds.isFinite, seconds >= 1 else { return nil }
        let formatter = DateComponentsFormatter()
        formatter.unitsStyle = .abbreviated
        formatter.allowedUnits = seconds.rounded() >= 3600 ? [.hour, .minute] : [.minute, .second]
        formatter.zeroFormattingBehavior = .dropAll
        return formatter.string(from: seconds.rounded())
    }

    init(client: MacModelAcquisitionClient = .init()) { self.client = client }

    func checkEngine(_ engine: MacLocalInferenceEngine, install: Bool = false, force: Bool = false) {
        if install {
            setupEngine(engine)
            return
        }
        guard !engineOperations.contains(engine) else { return }
        let previous: MacModelAcquisitionEvent.EngineStatus?
        switch engines[engine] {
        case .checking, .installing, .removing: return
        case .detected(let status):
            previous = status
            if !force,
               let checkedAt = engineCheckedAt[engine],
               Date().timeIntervalSince(checkedAt) < engineCacheTTL {
                return
            }
        case .failed(.some(let status), _):
            previous = status
        default:
            previous = nil
        }
        engineOperations.insert(engine)
        if previous == nil { engines[engine] = .checking }
        Task {
            defer { engineOperations.remove(engine) }
            do {
                let status = try await client.engineStatus(engine)
                engines[engine] = .detected(status)
                engineCheckedAt[engine] = Date()
            } catch {
                engines[engine] = .failed(previous, error.localizedDescription)
            }
        }
    }

    func setupEngine(_ engine: MacLocalInferenceEngine, variant: String? = nil) {
        guard !engineOperations.contains(engine) else { return }
        let previous: MacModelAcquisitionEvent.EngineStatus?
        switch engines[engine] {
        case .checking, .installing, .removing: return
        case .detected(let status):
            previous = status
        case .failed(.some(let status), _):
            previous = status
        default:
            previous = nil
        }
        engineOperations.insert(engine)
        engines[engine] = .installing(EngineInstallProgress(phase: "downloading"))
        let startedAt = Date()
        let installTask = Task {
            defer {
                engineOperations.remove(engine)
                engineTasks.removeValue(forKey: engine)
            }
            do {
                let outcome = try await client.setupEngine(engine, variant: variant) { update in
                    guard case .installing(var current) = self.engines[engine] else { return }
                    let phase = update.setup?.phase ?? update.phase
                    let done = update.setup?.downloadedBytes ?? update.downloadedBytes
                    let size = update.setup?.totalBytes ?? update.totalBytes
                    let pct = update.setup?.percent ?? update.percent
                    let speed = update.setup?.speedBytesPerSec ?? update.speedBytesPerSec
                    if let phase { current.phase = phase }
                    if let done { current.downloadedBytes = done }
                    if let size { current.totalBytes = size }
                    if let pct { current.percent = pct }
                    if let speed {
                        current.speedBytesPerSec = speed
                    } else if let done, done > 0 {
                        let elapsed = Date().timeIntervalSince(startedAt)
                        if elapsed >= 0.25 {
                            current.speedBytesPerSec = Double(done) / elapsed
                        }
                    }
                    self.engines[engine] = .installing(current)
                }
                engineCheckedAt[engine] = Date()
                if let setupError = outcome.setupError {
                    engines[engine] = .failed(outcome.status, setupError)
                } else {
                    engines[engine] = .detected(outcome.status)
                }
                MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            } catch is CancellationError {
                if let previous {
                    engines[engine] = .detected(previous)
                } else {
                    engines[engine] = nil
                }
            } catch {
                engines[engine] = .failed(previous, error.localizedDescription)
            }
        }
        engineTasks[engine] = installTask
    }

    func cancelEngineSetup(_ engine: MacLocalInferenceEngine) {
        engineTasks[engine]?.cancel()
        engineTasks.removeValue(forKey: engine)
    }

    func removeEngineRuntime(_ engine: MacLocalInferenceEngine) {
        guard !engineOperations.contains(engine) else { return }
        let previous: MacModelAcquisitionEvent.EngineStatus?
        switch engines[engine] {
        case .checking, .installing, .removing: return
        case .detected(let status):
            previous = status
        case .failed(.some(let status), _):
            previous = status
        default:
            previous = nil
        }
        engineOperations.insert(engine)
        engines[engine] = .removing
        Task {
            defer { engineOperations.remove(engine) }
            do {
                let status = try await client.removeEngineRuntime(engine)
                engines[engine] = .detected(status)
                engineCheckedAt[engine] = Date()
                MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            } catch {
                engines[engine] = .failed(previous, error.localizedDescription)
            }
        }
    }

    var activeDownloadList: [DownloadTaskState] {
        activeDownloads.values.sorted { $0.startedAt < $1.startedAt }
    }

    var inFlightDownloadCount: Int {
        activeDownloads.values.filter(\.status.isActive).count
    }

    var hasActiveDownloads: Bool {
        inFlightDownloadCount > 0
    }

    var busy: Bool {
        phase == .searching
    }

    var downloading: Bool {
        hasActiveDownloads
    }

    func downloadState(for candidate: MacModelAcquisitionEvent.Candidate) -> DownloadTaskState? {
        activeDownloads[candidate.stableRowID]
    }

    func loadHardware(force: Bool = false) async {
        if !force && hardware != nil { return }
        do {
            let snapshot = try await client.hardware()
            guard let device = snapshot.hardware else { throw CocoaError(.fileReadCorruptFile) }
            hardware = device
            hardwareError = nil
        } catch {
            guard !Task.isCancelled else { return }
            hardwareError = error.localizedDescription
        }
    }

    func reset() {
        generation = UUID()
        searchTask?.cancel()
        searchTask = nil
        phase = .idle
        candidates = []
        reason = nil
        recommendationSource = nil
        recommendedFor = nil
    }

    func updateInputs(engine: MacLocalInferenceEngine, source: String) {
        let name = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if let request = recommendedFor, (request.engine, request.source, request.query) == (engine, source, name) { return }
        reset()
    }

    func recommendOnOpen(engine: MacLocalInferenceEngine, source: String) {
        guard hardware != nil else { return }
        switch phase {
        case .idle, .installed: break
        default: return
        }
        recommend(engine: engine, source: source, name: query)
    }

    func recommend(engine: MacLocalInferenceEngine, source: String, name: String, force: Bool = false) {
        let query = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if !force, let request = recommendedFor, phase == .searching,
           (request.engine, request.source, request.query) == (engine, source, query) { return }
        let cacheKey = RecommendationCacheKey(engine: engine, source: source, query: query)
        if !force, let cached = recommendationCache[cacheKey],
           Date().timeIntervalSince(cached.cachedAt) < recommendationCacheTTL {
            generation = UUID()
            searchTask?.cancel()
            searchTask = nil
            recommendedFor = (engine, source, query)
            candidates = cached.candidates
            hardware = cached.hardware ?? hardware
            reason = cached.reason
            recommendationSource = cached.recommendationSource
            phase = .choosing
            return
        }
        reset()
        phase = .searching
        recommendedFor = (engine, source, query)
        let id = generation
        searchTask = Task {
            do {
                let response = try await client.recommend(engine: engine, source: source, query: query)
                guard generation == id else { return }
                guard let items = response.candidates else { throw CocoaError(.fileReadCorruptFile) }
                candidates = items
                hardware = response.hardware ?? hardware
                reason = response.reason
                recommendationSource = response.recommendationSource
                recommendationCache[cacheKey] = CachedRecommendation(
                    candidates: items,
                    reason: response.reason,
                    recommendationSource: response.recommendationSource,
                    hardware: response.hardware,
                    cachedAt: Date()
                )
                phase = .choosing
            } catch is CancellationError {
                return
            } catch {
                if generation == id { phase = .failed(error.localizedDescription) }
            }
        }
    }

    func confirm(_ candidate: MacModelAcquisitionEvent.Candidate) {
        guard let request = recommendedFor else { return }
        confirm(candidate, engine: request.engine, source: request.source)
    }

    func confirm(
        _ candidate: MacModelAcquisitionEvent.Candidate,
        engine: MacLocalInferenceEngine,
        source: String
    ) {
        let key = candidate.stableRowID
        if let existing = activeDownloads[key], existing.status.isActive {
            return
        }
        let startedAt = Date()
        activeDownloads[key] = DownloadTaskState(
            id: key,
            candidate: candidate,
            engine: engine,
            source: source,
            status: .downloading,
            receivedBytes: 0,
            totalBytes: candidate.downloadBytes,
            speedBytesPerSecond: 0,
            estimatedRemainingSeconds: nil,
            startedAt: startedAt
        )
        let dlTask = Task {
            defer { downloadTasks.removeValue(forKey: key) }
            do {
                let response = try await client.confirm(engine: engine, source: source, candidate: candidate) { update in
                    guard var current = self.activeDownloads[key], current.status.isActive else { return }
                    if let done = update.downloadedBytes, let size = update.totalBytes {
                        current.receivedBytes = done
                        current.totalBytes = size
                        if size > 0 && done >= size {
                            current.status = .verifying
                            current.estimatedRemainingSeconds = nil
                        } else {
                            current.status = .downloading
                            let elapsed = Date().timeIntervalSince(startedAt)
                            if elapsed >= 0.25 && done > 0 {
                                let speed = Double(done) / elapsed
                                current.speedBytesPerSecond = speed
                                if size > done && speed > 0 {
                                    current.estimatedRemainingSeconds = Double(size - done) / speed
                                } else {
                                    current.estimatedRemainingSeconds = nil
                                }
                            }
                        }
                        self.activeDownloads[key] = current
                    }
                }
                guard activeDownloads[key] != nil else { return }
                guard let installed = response.model?.id else { throw CocoaError(.fileReadCorruptFile) }
                MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                if var finished = activeDownloads[key] {
                    finished.status = .completed(installed)
                    finished.receivedBytes = max(finished.receivedBytes, finished.totalBytes)
                    finished.speedBytesPerSecond = 0
                    finished.estimatedRemainingSeconds = nil
                    activeDownloads[key] = finished
                }
                lastInstalledModelID = installed
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            } catch is CancellationError {
                activeDownloads.removeValue(forKey: key)
            } catch {
                if var failed = activeDownloads[key] {
                    failed.status = .failed(error.localizedDescription)
                    failed.speedBytesPerSecond = 0
                    failed.estimatedRemainingSeconds = nil
                    activeDownloads[key] = failed
                }
            }
        }
        downloadTasks[key] = dlTask
    }

    func cancelDownload(id: String) {
        downloadTasks[id]?.cancel()
        downloadTasks.removeValue(forKey: id)
        activeDownloads.removeValue(forKey: id)
    }

    func cancelAllDownloads() {
        for task in downloadTasks.values {
            task.cancel()
        }
        downloadTasks.removeAll()
        activeDownloads = activeDownloads.filter { !$0.value.status.isActive }
    }

    func retryDownload(id: String) {
        guard let existing = activeDownloads[id] else { return }
        confirm(existing.candidate, engine: existing.engine, source: existing.source)
    }

    func dismissDownload(id: String) {
        guard let existing = activeDownloads[id], !existing.status.isActive else { return }
        activeDownloads.removeValue(forKey: id)
    }
}
