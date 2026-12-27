// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Combine

nonisolated struct MacModelAcquisitionEvent: Decodable, Sendable {
    struct EngineVariant: Decodable, Equatable, Hashable, Identifiable, Sendable {
        let id, label: String
        let os, arch, backend: String?
        let recommended: Bool?
    }
    struct EngineStatus: Decodable, Equatable, Sendable {
        let engine: String
        let ready, canInstall: Bool
        let guideUrl: String?
        let reason: String
        let availableVariants: [EngineVariant]?
        let recommendedVariant, installedVariant, releaseTag: String?
        let managed: Bool?
    }
    struct SetupResult: Decodable, Sendable {
        let ok: Bool?
        let error, phase: String?
        let downloadedBytes, totalBytes: Int64?
        let speedBytesPerSec, percent: Double?
    }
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
        let repository, revision: String
        let downloadBytes, estimatedMemoryBytes: Int64
        let contextTokens: Int
        let nativeContextKnown: Bool?
        let nativeContextTokens: Int?
        let contextLimitReason, variant, device: String?
        let plan: [String: MacCanonicalJSONValue]

        var stableRowID: String { "\(repository)@\(revision):\(variant ?? "")" }
        var estimates256K: Bool { nativeContextKnown == true && contextTokens >= 262_144 }

        var displayTitle: String {
            var cleaned = repository.split(separator: "/").last.map(String.init) ?? repository
            for suffix in ["-MLX-4bit", "-MLX-8bit", "-MLX-6bit", "-MLX", "-mlx", "-GGUF", "-gguf", "-4bit", "-8bit", "-bf16", "-fp16"] where cleaned.hasSuffix(suffix) {
                cleaned = String(cleaned.dropLast(suffix.count))
            }
            return cleaned.replacingOccurrences(of: "-", with: " ").trimmingCharacters(in: .whitespaces)
        }

        func fitBadge(deviceMemoryBytes: Int64?) -> (label: String, isComfortable: Bool) {
            if let total = deviceMemoryBytes, total > 0 {
                let ratio = Double(estimatedMemoryBytes) / Double(total)
                if ratio <= 0.65 { return (String(localized: "local.acquire.fit.smooth"), true) }
                if ratio <= 0.90 { return (String(localized: "local.acquire.fit.moderate"), true) }
                return (String(localized: "local.acquire.fit.tight"), false)
            }
            return estimatedMemoryBytes <= 6_000_000_000
                ? (String(localized: "local.acquire.fit.smooth"), true)
                : (String(localized: "local.acquire.fit.moderate"), true)
        }

        var contextDescription: String {
            let estimate = contextTokens.formatted()
            if estimates256K { return String(format: String(localized: "local.acquire.context.meets_256k"), estimate) }
            if nativeContextKnown != true || contextLimitReason == "metadata_unknown" {
                return String(format: String(localized: "local.acquire.context.unverified_256k"), estimate)
            }
            if contextLimitReason == "native_limit", let limit = nativeContextTokens, limit < 262_144 {
                return String(format: String(localized: "local.acquire.context.native_limit_256k"), estimate, limit.formatted())
            }
            return String(format: String(localized: "local.acquire.context.below_256k"), estimate)
        }
    }
    struct Installed: Decodable, Sendable { let id: String }

    let engineStatus: EngineStatus?
    let setup: SetupResult?
    let phase, status: String?
    let percent, speedBytesPerSec: Double?
    let error: String?
    let hardware: Hardware?
    let reason, recommendationSource: String?
    let candidates: [Candidate]?
    let model: Installed?
    let downloadedBytes, totalBytes: Int64?
    let removed: Bool?
}

nonisolated struct MacModelAcquisitionClient: Sendable {
    let executable: URL?
    let root: URL
    let environment, engineEnvironment: [String: String]

    init(executable: URL? = Bundle.main.url(forAuxiliaryExecutable: "nola-runtime"),
         root: URL = MacLocalModelProfile.modelsRoot, environment: [String: String]? = nil) {
        self.executable = executable; self.root = root
        let isolated = environment ?? MacAppEnvironment.shared.launchAgentEnvironment(projectURL: MacAppEnvironment.shared.scratchWorkspaceURL)
        self.environment = isolated
        if let environment { engineEnvironment = environment } else {
            var user = isolated
            user["HOME"] = MacAppEnvironment.realUserHomeDirectory.path
            user.removeValue(forKey: "NOLA_HOME")
            let keys = ["NOLA_LLAMA_SERVER", "NOLA_VLLM_BIN", "NOLA_RUNTIMES_DIR", "NOLA_HOME", "NOLA_LLAMA_BACKEND",
                        "NOLA_LLAMA_VARIANT", "TMPDIR", "LANG", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY",
                        "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"]
            for key in keys { user[key] = ProcessInfo.processInfo.environment[key] }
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
        _ engine: MacLocalInferenceEngine, variant: String? = nil,
        event: @escaping @MainActor @Sendable (MacModelAcquisitionEvent) -> Void = { _ in }
    ) async throws -> (status: MacModelAcquisitionEvent.EngineStatus, setupError: String?) {
        var args = ["setup-engine", engine.rawValue, "--install"]
        if let v = variant?.trimmingCharacters(in: .whitespacesAndNewlines), !v.isEmpty { args += ["--variant", v] }
        var env = engineEnvironment; env["NOLA_ALLOW_ENGINE_AUTO_INSTALL"] = "1"
        let result = try await run(arguments: args, environment: env, event: event)
        guard let status = result.engineStatus, status.engine == engine.rawValue else { throw CocoaError(.fileReadCorruptFile) }
        let trimmed = (result.setup?.error ?? result.error)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let setupError = (trimmed?.isEmpty == false) ? trimmed : (result.setup?.ok == false ? String(localized: "local.engine.install_failed_generic") : nil)
        return (status, setupError)
    }

    func removeEngineRuntime(_ engine: MacLocalInferenceEngine) async throws -> MacModelAcquisitionEvent.EngineStatus {
        let result = try await run(arguments: ["remove-engine", engine.rawValue], environment: engineEnvironment)
        if let status = result.engineStatus, status.engine == engine.rawValue { return status }
        if result.removed == true { return try await engineStatus(engine) }
        throw CocoaError(.fileReadCorruptFile)
    }

    func hardware() async throws -> MacModelAcquisitionEvent { try await run(arguments: ["hardware"]) }

    func recommend(engine: MacLocalInferenceEngine, source: String, query: String) async throws -> MacModelAcquisitionEvent {
        try await run(arguments: ["recommend", engine.rawValue, source] + (query.isEmpty ? [] : [query]))
    }

    func confirm(engine: MacLocalInferenceEngine, source: String, candidate: MacModelAcquisitionEvent.Candidate,
                 event: @escaping @MainActor @Sendable (MacModelAcquisitionEvent) -> Void = { _ in }) async throws -> MacModelAcquisitionEvent {
        let plan = try AppleJSONCodec.encoder.encode(candidate.plan)
        return try await run(arguments: ["confirm", engine.rawValue, source, String(decoding: plan, as: UTF8.self)], event: event)
    }

    func remove(_ id: String) async throws {
        guard (try await run(arguments: ["remove", id])).removed == true else { throw CocoaError(.fileReadCorruptFile) }
    }

    private func run(arguments: [String], environment: [String: String]? = nil,
                     event: @escaping @MainActor @Sendable (MacModelAcquisitionEvent) -> Void = { _ in }) async throws -> MacModelAcquisitionEvent {
        guard let executable else { throw CocoaError(.executableNotLoadable) }
        let process = Process()
        process.executableURL = executable; process.arguments = ["model", "acquire"] + arguments
        var env = environment ?? self.environment; env["NOLA_MODELS_ROOT"] = root.path; process.environment = env
        let session = MacLocalAgentProcessSession(process: process, inputPipe: Pipe(), outputPipe: Pipe(), errorPipe: Pipe())
        try Task.checkCancellation(); try session.launch(); try? session.input.close()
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
                    let update = try AppleJSONCodec.decoder.decode(MacModelAcquisitionEvent.self, from: Data(line.utf8))
                    if update.model != nil || update.candidates != nil || update.hardware != nil || update.removed != nil || update.engineStatus != nil || update.setup != nil { final = update }
                    await event(update)
                }
            } catch { await session.shutdownAndDrain(); throw error }
            let exit = await session.waitForExit()
            let detail = await diagnostics.value
            try Task.checkCancellation()
            if exit.status != 0 || exit.signaled { throw MacLocalAgentRuntimeError.processFailed(exit.status, detail) }
            guard let final else { throw CocoaError(.fileReadCorruptFile) }
            return final
        } onCancel: { Task { await session.shutdownAndDrain() } }
    }
}

@MainActor
final class MacLocalModelAcquisition: ObservableObject {
    struct EngineInstallProgress: Equatable {
        var phase: String?
        var downloadedBytes, totalBytes: Int64?
        var speedBytesPerSec, percent: Double?

        var fraction: Double? {
            if let percent, percent.isFinite { return min(1, max(0, percent > 1 ? percent / 100.0 : percent)) }
            if let done = downloadedBytes, let total = totalBytes, total > 0 { return min(1, max(0, Double(done) / Double(total))) }
            return nil
        }
    }

    enum EngineState: Equatable {
        case checking, installing(EngineInstallProgress), removing
        case detected(MacModelAcquisitionEvent.EngineStatus)
        case failed(MacModelAcquisitionEvent.EngineStatus?, String)
        var ready: Bool { if case .detected(let status) = self { return status.ready }; return false }
    }

    struct DownloadTaskState: Identifiable, Equatable {
        enum Status: Equatable {
            case queued, downloading, verifying, failed(String), completed(String)
            var isActive: Bool {
                switch self {
                case .queued, .downloading, .verifying: true
                case .failed, .completed: false
                }
            }
        }
        let id: String
        let candidate: MacModelAcquisitionEvent.Candidate
        let engine: MacLocalInferenceEngine
        let source: String
        var status: Status
        var receivedBytes, totalBytes: Int64
        var speedBytesPerSecond: Double
        var estimatedRemainingSeconds: Double?
        var startedAt: Date
        var fraction: Double { totalBytes > 0 ? min(1, max(0, Double(receivedBytes) / Double(totalBytes))) : 0 }
    }

    static let shared = MacLocalModelAcquisition()
    enum Phase: Equatable { case idle, searching, choosing, installed(String), failed(String) }

    @Published private(set) var engines: [MacLocalInferenceEngine: EngineState] = [:]
    @Published private(set) var engineOperations: Set<MacLocalInferenceEngine> = []
    @Published private(set) var phase: Phase = .idle
    @Published private(set) var candidates: [MacModelAcquisitionEvent.Candidate] = []
    @Published private(set) var hardware: MacModelAcquisitionEvent.Hardware?
    @Published private(set) var hardwareError: String?
    @Published private(set) var reason: String?
    @Published private(set) var recommendationSource: String?
    @Published private(set) var lastInstalledModelID: String?
    @Published var query = ""
    @Published private(set) var activeDownloads: [String: DownloadTaskState] = [:]

    private struct RecommendationCacheKey: Hashable { let engine: MacLocalInferenceEngine; let source, query: String }
    private struct CachedRecommendation {
        let candidates: [MacModelAcquisitionEvent.Candidate]
        let reason, recommendationSource: String?
        let hardware: MacModelAcquisitionEvent.Hardware?
        let cachedAt: Date
    }
    private var recommendedFor: (engine: MacLocalInferenceEngine, source: String, query: String)?
    private var recommendationCache: [RecommendationCacheKey: CachedRecommendation] = [:]
    private var engineCheckedAt: [MacLocalInferenceEngine: Date] = [:]
    private let recommendationCacheTTL: TimeInterval = 1800, engineCacheTTL: TimeInterval = 300
    private let client: MacModelAcquisitionClient
    private var searchTask: Task<Void, Never>?
    private var downloadTasks: [String: Task<Void, Never>] = [:]
    private var engineTasks: [MacLocalInferenceEngine: Task<Void, Never>] = [:]
    private var generation = UUID()

    static var defaultDownloadSource: String { defaultDownloadSource(timeZone: .current, locale: .current) }

    static func defaultDownloadSource(timeZone: TimeZone, locale: Locale) -> String {
        let chinaTZ: Set<String> = ["Asia/Shanghai", "Asia/Chongqing", "Asia/Harbin", "Asia/Urumqi", "Asia/Hong_Kong", "Asia/Macau", "Asia/Taipei", "PRC"]
        let id = locale.identifier.lowercased()
        let isChineseLocale = locale.language.languageCode?.identifier == "zh" || locale.region?.identifier == "CN" || id.hasPrefix("zh")
        if timeZone.secondsFromGMT() == 8 * 3600 && (chinaTZ.contains(timeZone.identifier) || isChineseLocale) { return "modelscope" }
        if locale.region?.identifier == "CN" || id.hasPrefix("zh-hans") || id.hasPrefix("zh_hans") { return "modelscope" }
        return "huggingface"
    }

    static func parseDirectInput(_ raw: String) -> (source: String?, query: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return (nil, "") }
        let prefixes = ["huggingface.co/", "www.huggingface.co/", "hf-mirror.com/", "modelscope.cn/", "www.modelscope.cn/"]
        let urlStr = trimmed.contains("://") ? trimmed : (prefixes.contains(where: { trimmed.hasPrefix($0) }) ? "https://" + trimmed : trimmed)
        if let url = URL(string: urlStr), let host = url.host?.lowercased() {
            let parts = url.pathComponents.filter { $0 != "/" && !$0.isEmpty }
            let repoParts = parts.first == "models" ? Array(parts.dropFirst()) : parts
            if repoParts.count >= 2 {
                if ["huggingface.co", "www.huggingface.co", "hf-mirror.com", "www.hf-mirror.com"].contains(host) {
                    return ("huggingface", "\(repoParts[0])/\(repoParts[1])")
                }
                if ["modelscope.cn", "www.modelscope.cn"].contains(host) {
                    return ("modelscope", "\(repoParts[0])/\(repoParts[1])")
                }
            }
        }
        return (nil, trimmed)
    }

    static func formatGigabytes(_ bytes: Int64) -> String {
        guard bytes > 0 else { return "0 GB" }
        let gb = Double(bytes) / 1_000_000_000.0
        return gb < 0.1 ? "\(Int((Double(bytes) / 1_000_000.0).rounded())) MB" : gb.formatted(.number.precision(.fractionLength(0...1))) + " GB"
    }

    static func formatSpeed(_ bytesPerSecond: Double) -> String {
        guard bytesPerSecond.isFinite, bytesPerSecond > 0 else { return "< 1 KB/s" }
        if bytesPerSecond < 1_000_000 {
            let kb = Int((bytesPerSecond / 1_000.0).rounded())
            return kb < 1 ? "< 1 KB/s" : "\(kb) KB/s"
        }
        if bytesPerSecond < 1_000_000_000 {
            let mb = bytesPerSecond / 1_000_000.0
            return String(format: "%.1f MB/s", mb)
        }
        let gb = bytesPerSecond / 1_000_000_000.0
        return String(format: "%.2f GB/s", gb)
    }

    static func formatETA(_ seconds: Double?) -> String? {
        guard let seconds, seconds.isFinite, seconds >= 1 else { return nil }
        let f = DateComponentsFormatter()
        f.unitsStyle = .abbreviated; f.allowedUnits = seconds.rounded() >= 3600 ? [.hour, .minute] : [.minute, .second]
        f.zeroFormattingBehavior = .dropAll
        return f.string(from: seconds.rounded())
    }

    init(client: MacModelAcquisitionClient = .init()) { self.client = client }

    private func previousStatusIfIdle(for engine: MacLocalInferenceEngine) -> (allowed: Bool, previous: MacModelAcquisitionEvent.EngineStatus?) {
        guard !engineOperations.contains(engine) else { return (false, nil) }
        return switch engines[engine] {
        case .checking, .installing, .removing: (false, nil)
        case .detected(let status): (true, status)
        case .failed(.some(let status), _): (true, status)
        default: (true, nil)
        }
    }

    func checkEngine(_ engine: MacLocalInferenceEngine, install: Bool = false, force: Bool = false) {
        if install { setupEngine(engine); return }
        let (allowed, previous) = previousStatusIfIdle(for: engine)
        guard allowed else { return }
        if !force, previous != nil, case .detected = engines[engine],
           let checkedAt = engineCheckedAt[engine], Date().timeIntervalSince(checkedAt) < engineCacheTTL { return }
        engineOperations.insert(engine)
        if previous == nil { engines[engine] = .checking }
        Task {
            defer { engineOperations.remove(engine) }
            do {
                engines[engine] = .detected(try await client.engineStatus(engine))
                engineCheckedAt[engine] = Date()
            } catch { engines[engine] = .failed(previous, error.localizedDescription) }
        }
    }

    func setupEngine(_ engine: MacLocalInferenceEngine, variant: String? = nil) {
        let (allowed, previous) = previousStatusIfIdle(for: engine)
        guard allowed else { return }
        engineOperations.insert(engine)
        engines[engine] = .installing(EngineInstallProgress(phase: "downloading"))
        let startedAt = Date()
        engineTasks[engine] = Task {
            defer { engineOperations.remove(engine); engineTasks.removeValue(forKey: engine) }
            do {
                let outcome = try await client.setupEngine(engine, variant: variant) { update in
                    guard case .installing(var current) = self.engines[engine] else { return }
                    if let p = update.setup?.phase ?? update.phase { current.phase = p }
                    let done = update.setup?.downloadedBytes ?? update.downloadedBytes
                    if let done { current.downloadedBytes = done }
                    if let size = update.setup?.totalBytes ?? update.totalBytes { current.totalBytes = size }
                    if let pct = update.setup?.percent ?? update.percent { current.percent = pct }
                    if let speed = update.setup?.speedBytesPerSec ?? update.speedBytesPerSec { current.speedBytesPerSec = speed }
                    else if let done, done > 0, Date().timeIntervalSince(startedAt) >= 0.25 {
                        current.speedBytesPerSec = Double(done) / Date().timeIntervalSince(startedAt)
                    }
                    self.engines[engine] = .installing(current)
                }
                engineCheckedAt[engine] = Date()
                engines[engine] = outcome.setupError.map { .failed(outcome.status, $0) } ?? .detected(outcome.status)
                MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            } catch is CancellationError {
                engines[engine] = previous.map(EngineState.detected)
            } catch {
                engines[engine] = .failed(previous, error.localizedDescription)
            }
        }
    }

    func cancelEngineSetup(_ engine: MacLocalInferenceEngine) {
        engineTasks[engine]?.cancel(); engineTasks.removeValue(forKey: engine)
    }

    func removeEngineRuntime(_ engine: MacLocalInferenceEngine) {
        let (allowed, previous) = previousStatusIfIdle(for: engine)
        guard allowed else { return }
        engineOperations.insert(engine); engines[engine] = .removing
        Task {
            defer { engineOperations.remove(engine) }
            do {
                engines[engine] = .detected(try await client.removeEngineRuntime(engine))
                engineCheckedAt[engine] = Date()
                MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            } catch { engines[engine] = .failed(previous, error.localizedDescription) }
        }
    }

    var activeDownloadList: [DownloadTaskState] { activeDownloads.values.sorted { $0.startedAt < $1.startedAt } }
    var inFlightDownloadCount: Int { activeDownloads.values.filter(\.status.isActive).count }
    var hasActiveDownloads: Bool { inFlightDownloadCount > 0 }
    var busy: Bool { phase == .searching }
    var downloading: Bool { hasActiveDownloads }
    func downloadState(for candidate: MacModelAcquisitionEvent.Candidate) -> DownloadTaskState? { activeDownloads[candidate.stableRowID] }

    func loadHardware(force: Bool = false) async {
        guard force || hardware == nil else { return }
        do {
            guard let device = try await client.hardware().hardware else { throw CocoaError(.fileReadCorruptFile) }
            hardware = device; hardwareError = nil
        } catch {
            guard !Task.isCancelled else { return }
            hardwareError = error.localizedDescription
        }
    }

    func reset() {
        generation = UUID(); searchTask?.cancel(); searchTask = nil
        phase = .idle; candidates = []; reason = nil; recommendationSource = nil; recommendedFor = nil
    }

    func updateInputs(engine: MacLocalInferenceEngine, source: String) {
        let name = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if let req = recommendedFor, (req.engine, req.source, req.query) == (engine, source, name) { return }
        reset()
    }

    func recommendOnOpen(engine: MacLocalInferenceEngine, source: String) {
        guard hardware != nil else { return }
        switch phase { case .idle, .installed: recommend(engine: engine, source: source, name: query); default: break }
    }

    func recommend(engine: MacLocalInferenceEngine, source: String, name: String, force: Bool = false) {
        let query = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if !force, let req = recommendedFor, phase == .searching, (req.engine, req.source, req.query) == (engine, source, query) { return }
        let cacheKey = RecommendationCacheKey(engine: engine, source: source, query: query)
        if !force, let cached = recommendationCache[cacheKey], Date().timeIntervalSince(cached.cachedAt) < recommendationCacheTTL {
            generation = UUID(); searchTask?.cancel(); searchTask = nil
            recommendedFor = (engine, source, query); candidates = cached.candidates
            hardware = cached.hardware ?? hardware; reason = cached.reason
            recommendationSource = cached.recommendationSource; phase = .choosing
            return
        }
        reset(); phase = .searching; recommendedFor = (engine, source, query)
        let id = generation
        searchTask = Task {
            do {
                let response = try await client.recommend(engine: engine, source: source, query: query)
                guard generation == id else { return }
                guard let items = response.candidates else { throw CocoaError(.fileReadCorruptFile) }
                candidates = items; hardware = response.hardware ?? hardware
                reason = response.reason; recommendationSource = response.recommendationSource
                recommendationCache[cacheKey] = CachedRecommendation(
                    candidates: items, reason: response.reason, recommendationSource: response.recommendationSource,
                    hardware: response.hardware, cachedAt: Date()
                )
                phase = .choosing
            } catch is CancellationError { return }
            catch { if generation == id { phase = .failed(error.localizedDescription) } }
        }
    }

    func confirm(_ candidate: MacModelAcquisitionEvent.Candidate) {
        guard let request = recommendedFor else { return }
        confirm(candidate, engine: request.engine, source: request.source)
    }

    func confirm(_ candidate: MacModelAcquisitionEvent.Candidate, engine: MacLocalInferenceEngine, source: String) {
        let key = candidate.stableRowID
        if let existing = activeDownloads[key], existing.status.isActive { return }
        let startedAt = Date()
        activeDownloads[key] = DownloadTaskState(
            id: key, candidate: candidate, engine: engine, source: source, status: .downloading,
            receivedBytes: 0, totalBytes: candidate.downloadBytes, speedBytesPerSecond: 0,
            estimatedRemainingSeconds: nil, startedAt: startedAt
        )
        downloadTasks[key] = Task {
            defer { downloadTasks.removeValue(forKey: key) }
            do {
                let response = try await client.confirm(engine: engine, source: source, candidate: candidate) { update in
                    guard var current = self.activeDownloads[key], current.status.isActive else { return }
                    guard update.downloadedBytes != nil || update.totalBytes != nil || update.status != nil || update.phase != nil || update.speedBytesPerSec != nil else { return }
                    let done = update.downloadedBytes ?? current.receivedBytes
                    let size = max(update.totalBytes ?? current.totalBytes, done)
                    current.receivedBytes = done; current.totalBytes = size
                    let isVerifying = update.status == "verifying" || update.phase == "verifying"
                    if isVerifying || (size > 0 && done >= size && update.totalBytes != nil) {
                        current.status = .verifying; current.estimatedRemainingSeconds = nil
                    } else {
                        current.status = .downloading
                        let elapsed = Date().timeIntervalSince(startedAt)
                        let speed: Double
                        if let reported = update.speedBytesPerSec, reported.isFinite, reported > 0 {
                            speed = reported
                        } else if elapsed >= 0.25 && done > 0 {
                            speed = Double(done) / elapsed
                        } else {
                            speed = current.speedBytesPerSecond
                        }
                        current.speedBytesPerSecond = speed
                        current.estimatedRemainingSeconds = (size > done && speed > 0) ? Double(size - done) / speed : nil
                    }
                    self.activeDownloads[key] = current
                }
                guard activeDownloads[key] != nil else { return }
                guard let installed = response.model?.id else { throw CocoaError(.fileReadCorruptFile) }
                MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                if var finished = activeDownloads[key] {
                    finished.status = .completed(installed)
                    finished.receivedBytes = max(finished.receivedBytes, finished.totalBytes)
                    finished.speedBytesPerSecond = 0; finished.estimatedRemainingSeconds = nil
                    activeDownloads[key] = finished
                }
                lastInstalledModelID = installed
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            } catch is CancellationError { activeDownloads.removeValue(forKey: key) }
            catch {
                if var failed = activeDownloads[key] {
                    failed.status = .failed(error.localizedDescription); failed.speedBytesPerSecond = 0
                    failed.estimatedRemainingSeconds = nil; activeDownloads[key] = failed
                }
            }
        }
    }

    func cancelDownload(id: String) { downloadTasks[id]?.cancel(); downloadTasks.removeValue(forKey: id); activeDownloads.removeValue(forKey: id) }
    func cancelAllDownloads() { downloadTasks.values.forEach { $0.cancel() }; downloadTasks.removeAll(); activeDownloads = activeDownloads.filter { !$0.value.status.isActive } }
    func retryDownload(id: String) { guard let e = activeDownloads[id] else { return }; confirm(e.candidate, engine: e.engine, source: e.source) }
    func dismissDownload(id: String) { guard let e = activeDownloads[id], !e.status.isActive else { return }; activeDownloads.removeValue(forKey: id) }
}
