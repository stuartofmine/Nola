// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ModelDownloader logic in the iOS service layer.
// - Interfaces:
//   - ModelDownloader
// - APIs:
//   - none
//
//
//  ModelDownloader.swift
//  Nola
//
//  Manages downloading and caching of local ML models
//

import Foundation
import Combine
import CryptoKit

public final class ModelDownloader: ObservableObject {
    
    public enum DownloadState: Equatable {
        case notDownloaded, downloading(progress: Double), downloaded, failed(error: String), paused
    }

    public enum ModelSource: String, CaseIterable, Identifiable, Sendable {
        case modelscope, huggingface
        public var id: String { rawValue }
        private static let defaultsKey = "nola.local_model.download_source"

        public static func defaultSource(timeZone: TimeZone = .current, locale: Locale = .current, preferredLanguages: [String] = Locale.preferredLanguages) -> ModelSource {
            let chinaTZs: Set<String> = ["asia/shanghai", "asia/chongqing", "asia/harbin", "asia/urumqi", "asia/beijing"]
            let firstLang = preferredLanguages.first?.lowercased() ?? ""
            let localeID = locale.identifier.lowercased()
            let hasChinese = firstLang.hasPrefix("zh-hans") || firstLang.hasPrefix("zh-cn")
                || ["zh_hans", "zh-hans", "zh_cn", "zh-cn"].contains { localeID.contains($0) }
            if timeZone.secondsFromGMT() == 8 * 3600 || chinaTZs.contains(timeZone.identifier.lowercased()) || locale.region?.identifier.uppercased() == "CN" || hasChinese {
                return .modelscope
            }
            return .huggingface
        }

        public static var preferred: ModelSource {
            UserDefaults.standard.string(forKey: defaultsKey).flatMap(ModelSource.init(rawValue:)) ?? defaultSource()
        }
        static func persistPreferred(_ source: ModelSource) { UserDefaults.standard.set(source.rawValue, forKey: defaultsKey) }
        public var displayName: String {
            self == .huggingface ? "Hugging Face" : NSLocalizedString("model.download.source.modelscope", value: "ModelScope (recommended in China)", comment: "ModelScope download source option")
        }
    }

    public enum ModelType: String, CaseIterable {
        case qwen3_5_0_8b = "mlx-community/Qwen3.5-0.8B-MLX-4bit"
        case qwen3_5_4b = "mlx-community/Qwen3.5-4B-MLX-4bit"

        var displayName: String { self == .qwen3_5_0_8b ? "Qwen3.5 0.8B (4-bit)" : "Qwen3.5 4B (4-bit)" }
        var description: String {
            self == .qwen3_5_0_8b
                ? NSLocalizedString("Fast, compact, and suitable for lightweight conversations.", comment: "Local model description")
                : NSLocalizedString("Recommended for higher-quality writing, reasoning, and tool use.", comment: "Local model description")
        }
        var estimatedSize: Int64 { totalSize }
        var contextWindowTokens: Int { 65_536 }
        var nativeContextWindowTokens: Int { 262_144 }
        var estimatedRuntimeBytesAt64K: Int64 { self == .qwen3_5_0_8b ? 3_000_000_000 : 7_000_000_000 }
        var recommendedUnifiedMemoryBytes: UInt64 { self == .qwen3_5_0_8b ? 5_500_000_000 : 7_500_000_000 }
        public func isRecommended(forPhysicalMemoryBytes memoryBytes: UInt64) -> Bool {
            self == .qwen3_5_0_8b ? memoryBytes < ModelType.qwen3_5_4b.recommendedUnifiedMemoryBytes : memoryBytes >= recommendedUnifiedMemoryBytes
        }
        var isRecommendedForCurrentDevice: Bool { isRecommended(forPhysicalMemoryBytes: ProcessInfo.processInfo.physicalMemory) }
        var huggingfaceRepo: String { rawValue }
        var modelscopeRepo: String { self == .qwen3_5_0_8b ? "lmstudio-community/Qwen3.5-0.8B-MLX-4bit" : "lmstudio-community/Qwen3.5-4B-MLX-4bit" }
        var huggingfaceURL: String { "https://huggingface.co/\(huggingfaceRepo)" }
        var modelscopeURL: String { "https://modelscope.cn/models/\(modelscopeRepo)" }
        var mlxModelName: String? { rawValue }
        #if os(iOS)
        public var canonicalModelInfo: ModelInfo { ModelInfo(id: rawValue, name: displayName, source: "local", isLocal: true) }
        #endif

        nonisolated var requiredFiles: [(name: String, size: Int64, sha256: String)] {
            Self.qwen35Files(weightBytes: self == .qwen3_5_0_8b ? 625_229_487 : 3_030_000_000)
        }

        private nonisolated static func qwen35Files(weightBytes: Int64) -> [(name: String, size: Int64, sha256: String)] {
            [("config.json", 4_000, ""), ("model.safetensors", weightBytes, ""), ("model.safetensors.index.json", 72_000, ""),
             ("chat_template.jinja", 8_000, ""), ("tokenizer.json", 20_000_000, ""), ("tokenizer_config.json", 12_000, ""),
             ("vocab.json", 6_720_000, ""), ("preprocessor_config.json", 2_000, ""), ("processor_config.json", 2_000, ""),
             ("video_preprocessor_config.json", 2_000, "")]
        }

        var totalSize: Int64 { requiredFiles.reduce(0) { $0 + $1.size } }

        nonisolated func validatesDownloadedFiles(at directory: URL) -> Bool {
            let fm = FileManager.default
            let receipts = ModelDownloader.loadVerifiedReceipts(in: directory)
            for file in requiredFiles {
                let url = directory.appendingPathComponent(file.name)
                guard let size = (try? fm.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.int64Value, size > 0 else { return false }
                if file.name == "model.safetensors", ModelDownloader.isVerifiedShardOnDisk(at: url, fileName: file.name, expectedHash: file.sha256, receipts: receipts) == nil { return false }
                if file.name.hasSuffix(".json") {
                    guard let data = try? Data(contentsOf: url), (try? JSONSerialization.jsonObject(with: data)) != nil else { return false }
                }
            }
            let indexURL = directory.appendingPathComponent("model.safetensors.index.json")
            guard let indexData = try? Data(contentsOf: indexURL),
                  let index = try? JSONSerialization.jsonObject(with: indexData) as? [String: Any],
                  let weightMap = index["weight_map"] as? [String: String], !weightMap.isEmpty else { return false }
            return Set(weightMap.values).allSatisfy { fm.fileExists(atPath: directory.appendingPathComponent($0).path) }
        }

        func pageURL(from source: ModelSource) -> String { source == .huggingface ? huggingfaceURL : modelscopeURL }
        func fileURL(fileName: String, source: ModelSource) -> URL? {
            source == .huggingface
                ? URL(string: "https://huggingface.co/\(huggingfaceRepo)/resolve/main/\(fileName)")
                : URL(string: "https://modelscope.cn/models/\(modelscopeRepo)/resolve/master/\(fileName)")
        }
    }
    
    @Published public private(set) var state: DownloadState = .notDownloaded
    @Published public private(set) var downloadedModels: Set<ModelType> = []
    @Published public private(set) var incompleteModels: Set<ModelType> = []
    @Published public var preferredSource: ModelSource = .preferred {
        didSet {
            if preferredSource != oldValue {
                ModelSource.persistPreferred(preferredSource)
            }
        }
    }
    
    @Published public private(set) var downloadSpeed: Double = 0
    @Published public private(set) var downloadedBytes: Int64 = 0
    @Published public private(set) var totalBytes: Int64 = 0
    @Published public private(set) var diskUsage: Int64 = 0

    // Convenience flag for UI
    public var isDownloading: Bool {
        if case .downloading = state { return true }
        return false
    }

    public var activeModel: ModelType? {
        currentModel
    }

    public func isTransferring(_ model: ModelType) -> Bool {
        activeModel == model && isDownloading
    }

    public func isPaused(_ model: ModelType) -> Bool {
        guard activeModel == model else { return false }
        if case .paused = state { return true }
        return false
    }
    
    private let logger: Logger
    private let transfers = IOSModelBackgroundTransfers.shared
    private var activeDownloadTask: URLSessionDownloadTask?
    private var progressObservation: NSKeyValueObservation?
    // resume data is stored per-model + per-file on disk to avoid conflicts
    private var currentDownloadingFile: String? // filename currently downloading
    @Published private var currentModel: ModelType?
    @Published private var downloadInFlight = false
    @Published private var savingPauseCheckpoint = false

    var canResumeDownload: Bool { isPaused && !downloadInFlight && !savingPauseCheckpoint }
    var canStartDownload: Bool { currentModel == nil && !downloadInFlight && !savingPauseCheckpoint }
    private var currentSource: ModelSource = .preferred
    private var isPaused: Bool = false
    private enum ControlError: Error {
        case paused
    }
    private var lastProgressUpdate = Date()
    private var lastDownloadedBytes: Int64 = 0
    private var isCancelled = false
    private var diskUsageUpdateTask: Task<Void, Never>?
    private var validationTask: Task<Void, Never>?
    // No Rust: Swift-only download implementation
    
    public init(logger: Logger) {
        self.logger = logger
        refreshDownloadedModelsAsync()
        scheduleDiskUsageUpdate(reason: "init")
    }

    /// Reattach to the system-owned task after iOS relaunches the application.
    func restoreDownload() {
        guard canStartDownload, let intent = transfers.intent else { return }
        Task {
            guard canStartDownload, let latest = transfers.intent,
                  latest.model == intent.model, latest.source == intent.source else { return }
            try? await downloadModel(intent.model, source: intent.source)
        }
    }

    // MARK: - Public Methods
    
    /// Check which models are already downloaded
    public func checkDownloadedModels() {
        if case .downloading = state {
            return
        }
        let scan = Self.scanModelsOnDisk()
        applyDownloadedModels(scan.downloaded, incomplete: scan.incomplete)
    }

    /// Compute downloaded models without mutating published state (safe for background use)
    public nonisolated func computeDownloadedModels() -> Set<ModelType> {
        Self.scanModelsOnDisk().downloaded
    }

    /// Apply downloaded model snapshot to published state
    public func applyDownloadedModels(_ downloaded: Set<ModelType>, incomplete: Set<ModelType> = []) {
        downloadedModels = downloaded
        incompleteModels = incomplete
        if case .downloading = state { return }
        if case .paused = state { return }
        state = downloaded.isEmpty ? .notDownloaded : .downloaded
        syncDownloadedModelsWithSelectionManager(downloaded)
    }

    private func syncDownloadedModelsWithSelectionManager(_ downloaded: Set<ModelType>) {
        #if os(iOS)
        let downloadedIDs = Set(downloaded.map(\.rawValue))
        let existingLocal = ModelSelectionManager.getAvailableModels().filter(\.isLocal)
        let existingLocalIDs = Set(existingLocal.map(\.id))
        for model in downloaded where !existingLocalIDs.contains(model.rawValue) {
            ModelSelectionManager.addModel(model.canonicalModelInfo)
        }
        for stale in existingLocal where !downloadedIDs.contains(stale.id) {
            ModelSelectionManager.removeModel(stale)
        }
        #endif
    }

    /// Refresh downloaded models off the main thread so large JSON tokenizer/vocab
    /// validation never blocks SwiftUI rendering or download progress ticks.
    public func refreshDownloadedModelsAsync() {
        validationTask?.cancel()
        validationTask = Task.detached(priority: .utility) { [weak self] in
            let scan = Self.scanModelsOnDisk()
            guard !Task.isCancelled, let self else { return }
            await MainActor.run {
                guard !self.isDownloading else { return }
                self.applyDownloadedModels(scan.downloaded, incomplete: scan.incomplete)
            }
        }
    }
    
    /// Return cached validation state so SwiftUI body and progress ticks never perform disk I/O.
    public func isModelDownloaded(_ model: ModelType) -> Bool {
        downloadedModels.contains(model)
    }

    /// Return cached incomplete-directory state without synchronous FileManager calls in SwiftUI body.
    public func hasIncompleteDownload(_ model: ModelType) -> Bool {
        incompleteModels.contains(model) && !downloadedModels.contains(model)
    }

    private nonisolated struct VerifiedFileReceipt: Codable, Equatable, Sendable {
        let size: Int64
        let mtime: Double
        let sha256: String
    }

    private nonisolated static let verifiedReceiptFilename = ".nola-verified.json"

    private nonisolated static func verifiedReceiptURL(in modelPath: URL) -> URL {
        modelPath.appendingPathComponent(verifiedReceiptFilename)
    }

    private nonisolated static func loadVerifiedReceipts(in modelPath: URL) -> [String: VerifiedFileReceipt] {
        guard let data = try? Data(contentsOf: verifiedReceiptURL(in: modelPath)),
              let receipts = try? AppleJSONCodec.decoder.decode([String: VerifiedFileReceipt].self, from: data) else { return [:] }
        return receipts
    }

    private nonisolated static func saveVerifiedReceipts(_ receipts: [String: VerifiedFileReceipt], in modelPath: URL) {
        guard let data = try? AppleJSONCodec.encoder.encode(receipts) else { return }
        try? data.write(to: verifiedReceiptURL(in: modelPath), options: .atomic)
    }

    private nonisolated static func fileMetadata(at url: URL) -> (size: Int64, mtime: Double)? {
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
              let size = (attributes[.size] as? NSNumber)?.int64Value,
              let modifiedDate = attributes[.modificationDate] as? Date else {
            return nil
        }
        return (size, modifiedDate.timeIntervalSince1970)
    }

    private nonisolated static func receiptMatches(
        _ receipt: VerifiedFileReceipt,
        size: Int64,
        mtime: Double,
        expectedHash: String
    ) -> Bool {
        receipt.size == size
            && abs(receipt.mtime - mtime) < 0.001
            && receipt.sha256.lowercased() == expectedHash.lowercased()
    }

    private nonisolated static func isVerifiedShardOnDisk(
        at url: URL,
        fileName: String,
        expectedHash: String,
        receipts: [String: VerifiedFileReceipt],
        justDownloaded: Bool = false
    ) -> VerifiedFileReceipt? {
        guard let metadata = fileMetadata(at: url), metadata.size > 0 else {
            return nil
        }
        let normalizedHash = expectedHash.lowercased()
        if !normalizedHash.isEmpty {
            if let receipt = receipts[fileName],
               receiptMatches(receipt, size: metadata.size, mtime: metadata.mtime, expectedHash: normalizedHash) {
                return receipt
            }
            guard let actualHash = try? calculateSHA256(for: url),
                  actualHash.lowercased() == normalizedHash else {
                return nil
            }
            return VerifiedFileReceipt(size: metadata.size, mtime: metadata.mtime, sha256: normalizedHash)
        }

        if fileName.hasSuffix(".json") {
            guard let data = try? Data(contentsOf: url),
                  (try? JSONSerialization.jsonObject(with: data)) != nil else {
                return nil
            }
            return VerifiedFileReceipt(size: metadata.size, mtime: metadata.mtime, sha256: "")
        }
        if fileName != "model.safetensors", let receipt = receipts[fileName],
           receiptMatches(receipt, size: metadata.size, mtime: metadata.mtime, expectedHash: "") {
            return receipt
        }
        if fileName == "model.safetensors" ? weightPayloadIsComplete(at: url, fileSize: metadata.size) : justDownloaded {
            return VerifiedFileReceipt(size: metadata.size, mtime: metadata.mtime, sha256: "")
        }
        return nil
    }

    /// Old installations may have no transfer receipt. Safetensors records the
    /// payload extent in its header; neither reading nor hashing the weights is necessary.
    nonisolated static func weightPayloadIsComplete(at url: URL, fileSize: Int64) -> Bool {
        guard let file = try? FileHandle(forReadingFrom: url) else { return false }
        defer { try? file.close() }
        guard let prefix = try? file.read(upToCount: 8), prefix.count == 8 else { return false }
        let headerBytes = prefix.enumerated().reduce(UInt64(0)) { $0 | (UInt64($1.element) << (8 * $1.offset)) }
        guard headerBytes > 0, headerBytes <= 100_000_000, fileSize > 8 + Int64(headerBytes),
              let data = try? file.read(upToCount: Int(headerBytes)), data.count == headerBytes,
              let entries = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return false }
        let payloadBytes = fileSize - 8 - Int64(headerBytes)
        var end: Int64 = 0
        for (name, entry) in entries where name != "__metadata__" {
            guard let tensor = entry as? [String: Any], let offsets = tensor["data_offsets"] as? [Int64],
                  offsets.count == 2, offsets[0] >= 0, offsets[0] <= offsets[1], offsets[1] <= payloadBytes else { return false }
            end = max(end, offsets[1])
        }
        return end == payloadBytes
    }

    /// Validate a model directory on disk (safe to run off @MainActor).
    public nonisolated static func validateDownloadedModelOnDisk(_ model: ModelType, at modelPath: URL) -> Bool {
        guard model.validatesDownloadedFiles(at: modelPath) else {
            return false
        }
        let needsHashVerification = model.requiredFiles.contains { !$0.sha256.isEmpty }
        var receipts = needsHashVerification ? loadVerifiedReceipts(in: modelPath) : [:]
        var receiptsDirty = false

        for fileInfo in model.requiredFiles {
            let filePath = modelPath.appendingPathComponent(fileInfo.name)
            guard let metadata = fileMetadata(at: filePath), metadata.size > 0 else {
                return false
            }
            if !fileInfo.sha256.isEmpty {
                let expectedHash = fileInfo.sha256.lowercased()
                if let receipt = receipts[fileInfo.name],
                   receiptMatches(receipt, size: metadata.size, mtime: metadata.mtime, expectedHash: expectedHash) {
                    continue
                }
                guard let actualHash = try? calculateSHA256(for: filePath),
                      actualHash.lowercased() == expectedHash else {
                    return false
                }
                receipts[fileInfo.name] = VerifiedFileReceipt(
                    size: metadata.size,
                    mtime: metadata.mtime,
                    sha256: expectedHash
                )
                receiptsDirty = true
            }
        }
        if receiptsDirty {
            saveVerifiedReceipts(receipts, in: modelPath)
        }
        return true
    }

    private nonisolated static func scanModelsOnDisk() -> (downloaded: Set<ModelType>, incomplete: Set<ModelType>) {
        let fileManager = FileManager.default
        var downloaded: Set<ModelType> = []
        var incomplete: Set<ModelType> = []
        for modelType in ModelType.allCases {
            let path = Self.modelPath(for: modelType)
            if validateDownloadedModelOnDisk(modelType, at: path) {
                downloaded.insert(modelType)
            } else if fileManager.fileExists(atPath: path.path) {
                incomplete.insert(modelType)
            }
        }
        return (downloaded, incomplete)
    }
    
    /// Get the local path for a model
    public nonisolated static func modelPath(for model: ModelType) -> URL {
        let cacheDir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        return cacheDir.appendingPathComponent("models/\(model.rawValue)")
    }

    public nonisolated func getModelPath(for model: ModelType) -> URL {
        Self.modelPath(for: model)
    }
    
    /// Download a model
    public func downloadModel(_ model: ModelType) async throws {
        try await downloadModel(model, source: preferredSource)
    }

    private func downloadModel(_ model: ModelType, source: ModelSource) async throws {
        guard !downloadInFlight, !savingPauseCheckpoint, !isPaused else { logger.log(.warn, "ModelDownloader", "Download already in progress"); return }
        downloadInFlight = true
        transfers.setIntent(model, source: source)
        defer { downloadInFlight = false; transfers.clearIntent() }
        currentModel = model; currentSource = source; isCancelled = false

        let modelDirectory = getModelPath(for: model)
        let alreadyDownloaded = await Task.detached(priority: .utility) { Self.validateDownloadedModelOnDisk(model, at: modelDirectory) }.value
        guard !isCancelled else { return }
        if alreadyDownloaded {
            logger.log(.info, "ModelDownloader", "Model already downloaded")
            await MainActor.run {
                downloadedModels.insert(model)
                incompleteModels.remove(model)
                currentDownloadingFile = nil
                currentModel = nil
                state = .downloaded
                syncDownloadedModelsWithSelectionManager(downloadedModels)
            }
            return
        }
        guard hasEnoughDiskSpace(for: model) else {
            let error = String(format: NSLocalizedString("model.downloader.insufficient_disk_space", value: "Insufficient disk space. At least %@ is required.", comment: ""), formatBytes(model.estimatedSize * 2))
            logger.log(.error, "ModelDownloader", error)
            await MainActor.run { currentDownloadingFile = nil; currentModel = nil; state = .failed(error: error) }
            return
        }
        await MainActor.run { state = .downloading(progress: 0); totalBytes = model.totalSize; downloadedBytes = 0; downloadSpeed = 0; lastDownloadedBytes = 0; lastProgressUpdate = Date() }
        logger.log(.info, "ModelDownloader", "Starting download", metadata: ["model": model.rawValue, "source": source.displayName, "files": "\(model.requiredFiles.count)", "totalSize": formatBytes(model.totalSize)])

        do {
            let modelPath = getModelPath(for: model)
            try FileManager.default.createDirectory(at: modelPath, withIntermediateDirectories: true)
            var accumulatedBytes: Int64 = 0, verifiedReceipts = Self.loadVerifiedReceipts(in: modelPath)
            for (index, fileInfo) in model.requiredFiles.enumerated() {
                guard let fileURL = model.fileURL(fileName: fileInfo.name, source: source) else {
                    throw NSError(domain: "ModelDownloader", code: -2, userInfo: [NSLocalizedDescriptionKey: "Invalid download URL for \(fileInfo.name)"])
                }
                let destinationURL = modelPath.appendingPathComponent(fileInfo.name)
                let receiptsSnapshot = verifiedReceipts
                let existingReceipt = await Task.detached(priority: .utility) { Self.isVerifiedShardOnDisk(at: destinationURL, fileName: fileInfo.name, expectedHash: fileInfo.sha256, receipts: receiptsSnapshot) }.value
                if isCancelled { throw CancellationError() }
                if let existingReceipt {
                    verifiedReceipts[fileInfo.name] = existingReceipt; Self.saveVerifiedReceipts(verifiedReceipts, in: modelPath)
                    accumulatedBytes += fileInfo.size
                    let skippedProgress = model.totalSize > 0 ? max(0.0, min(0.99, Double(accumulatedBytes) / Double(model.totalSize))) : 0.0
                    await MainActor.run {
                        guard !self.isPaused, !self.isCancelled else { return }
                        self.downloadedBytes = accumulatedBytes; self.lastDownloadedBytes = accumulatedBytes; self.state = .downloading(progress: skippedProgress)
                    }
                    logger.log(.info, "ModelDownloader", "Reusing verified local shard", metadata: ["file": fileInfo.name, "progress": "\(index + 1)/\(model.requiredFiles.count)"])
                    continue
                }
                logger.log(.info, "ModelDownloader", "Downloading file", metadata: ["file": fileInfo.name, "size": formatBytes(fileInfo.size), "progress": "\(index + 1)/\(model.requiredFiles.count)"])
                let maxRetries = 3
                var attemptCount = 0, downloadSucceeded = false
                while attemptCount < maxRetries && !downloadSucceeded {
                    attemptCount += 1
                    if isPaused { throw ControlError.paused }
                    if isCancelled { throw NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled, userInfo: [NSLocalizedDescriptionKey: L10n.string("model_downloader.error.download_cancelled")]) }
                    do {
                        if attemptCount > 1 {
                            try? FileManager.default.removeItem(at: destinationURL)
                            await MainActor.run {
                                self.lastDownloadedBytes = accumulatedBytes
                                self.lastProgressUpdate = Date()
                                self.downloadSpeed = 0
                            }
                            logger.log(.info, "ModelDownloader", "Retrying download", metadata: ["file": fileInfo.name, "attempt": "\(attemptCount)/\(maxRetries)"])
                        }
                        try await downloadSingleFile(from: fileURL, fileName: fileInfo.name, to: destinationURL, fileSize: fileInfo.size, previousBytes: accumulatedBytes, totalBytes: model.totalSize)
                        logger.log(.info, "ModelDownloader", "Verifying file integrity", metadata: ["file": fileInfo.name])
                        let receipt = await Task.detached(priority: .utility) { Self.isVerifiedShardOnDisk(at: destinationURL, fileName: fileInfo.name, expectedHash: fileInfo.sha256, receipts: [:], justDownloaded: true) }.value
                        if isCancelled { throw CancellationError() }
                        if let receipt {
                            verifiedReceipts[fileInfo.name] = receipt; Self.saveVerifiedReceipts(verifiedReceipts, in: modelPath)
                            logger.log(.info, "ModelDownloader", "File verified", metadata: ["file": fileInfo.name]); downloadSucceeded = true
                        } else {
                            logger.log(.warn, "ModelDownloader", "File verification failed", metadata: ["file": fileInfo.name, "attempt": "\(attemptCount)/\(maxRetries)"])
                            if attemptCount >= maxRetries {
                                throw NSError(domain: "ModelDownloader", code: -1, userInfo: [NSLocalizedDescriptionKey: L10n.format("model_downloader.error.file_download_failed_after_retries_format", fileInfo.name, maxRetries)])
                            }
                        }
                    } catch {
                        if (error as? ControlError) == .paused || isCancelled || (error as NSError).code == NSURLErrorCancelled { throw error }
                        logger.log(.error, "ModelDownloader", "Download failed", metadata: ["file": fileInfo.name, "attempt": "\(attemptCount)/\(maxRetries)", "error": error.localizedDescription])
                        if attemptCount >= maxRetries { throw error }
                        try await Task.sleep(nanoseconds: 1_000_000_000)
                    }
                }
                accumulatedBytes += fileInfo.size
            }
            if isCancelled { throw CancellationError() }
            if isPaused { throw ControlError.paused }
            Self.saveVerifiedReceipts(verifiedReceipts, in: modelPath)
            await MainActor.run {
                downloadedModels.insert(model); incompleteModels.remove(model); state = .downloaded
                #if os(iOS)
                ModelSelectionManager.addModel(model.canonicalModelInfo)
                #endif
                scheduleDiskUsageUpdate(reason: "downloadCompleted")
            }
            if let model = currentModel { try? FileManager.default.removeItem(at: resumeDataDirectory(for: model)) }
            isPaused = false; currentDownloadingFile = nil; currentModel = nil
            logger.log(.info, "ModelDownloader", "Download completed successfully", metadata: ["model": model.rawValue, "files": "\(model.requiredFiles.count)"])
        } catch {
            if (error as? ControlError) == .paused {
                logger.log(.info, "ModelDownloader", "Download paused by user")
                await MainActor.run { state = .paused }
                return
            }
            if isCancelled {
                try? FileManager.default.removeItem(at: getModelPath(for: model))
                logger.log(.info, "ModelDownloader", "Download cancelled")
                await MainActor.run {
                    incompleteModels.remove(model); state = .notDownloaded; downloadedBytes = 0; totalBytes = 0; downloadSpeed = 0; lastDownloadedBytes = 0
                    currentDownloadingFile = nil; currentModel = nil; scheduleDiskUsageUpdate(reason: "downloadCancelled")
                }
                return
            }
            logger.log(.error, "ModelDownloader", "Download failed", metadata: ["error": error.localizedDescription])
            await MainActor.run {
                incompleteModels.insert(model); state = .failed(error: error.localizedDescription); downloadSpeed = 0
                currentDownloadingFile = nil; currentModel = nil; scheduleDiskUsageUpdate(reason: "downloadFailed")
            }
            throw error
        }
    }
    
    private func finalizeModelDeletion(_ model: ModelType) {
        downloadedModels.remove(model)
        incompleteModels.remove(model)
        #if os(iOS)
        ModelSelectionManager.removeModel(model.canonicalModelInfo)
        #endif
        if downloadedModels.isEmpty { state = .notDownloaded }
        scheduleDiskUsageUpdate(reason: "removeModel")
        logger.log(.info, "ModelDownloader", "Model deleted", metadata: ["model": model.rawValue])
    }

    /// Delete a downloaded model
    private nonisolated static func legacyHubModelPath(for model: ModelType) -> URL {
        let cacheDir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        return cacheDir.appendingPathComponent("huggingface/models/\(model.rawValue)")
    }

    public func deleteModel(_ model: ModelType) throws {
        let modelPath = getModelPath(for: model)
        let legacyPath = Self.legacyHubModelPath(for: model)
        let hasPrimary = FileManager.default.fileExists(atPath: modelPath.path)
        let hasLegacy = FileManager.default.fileExists(atPath: legacyPath.path)
        guard hasPrimary || hasLegacy else {
            logger.log(.warn, "ModelDownloader", "Model not found for deletion"); return
        }
        if hasPrimary { try FileManager.default.removeItem(at: modelPath) }
        if hasLegacy { try? FileManager.default.removeItem(at: legacyPath) }
        finalizeModelDeletion(model)
    }

    /// Delete a downloaded model off the main actor so multi-GB directory removal never blocks UI.
    @MainActor
    public func deleteModelAsync(_ model: ModelType) async throws {
        let modelPath = getModelPath(for: model)
        let legacyPath = Self.legacyHubModelPath(for: model)
        let deleted = try await Task.detached(priority: .userInitiated) {
            let hasPrimary = FileManager.default.fileExists(atPath: modelPath.path)
            let hasLegacy = FileManager.default.fileExists(atPath: legacyPath.path)
            guard hasPrimary || hasLegacy else { return false }
            if hasPrimary { try FileManager.default.removeItem(at: modelPath) }
            if hasLegacy { try? FileManager.default.removeItem(at: legacyPath) }
            return true
        }.value
        guard deleted else { logger.log(.warn, "ModelDownloader", "Model not found for deletion"); return }
        finalizeModelDeletion(model)
    }
    
    public func cancelDownload() {
        let cancelledModel = currentModel
        isCancelled = true; transfers.clearIntent()
        progressObservation?.invalidate(); progressObservation = nil
        activeDownloadTask?.cancel(); activeDownloadTask = nil
        isPaused = false; downloadedBytes = 0; totalBytes = 0; downloadSpeed = 0; lastDownloadedBytes = 0
        state = .notDownloaded; currentDownloadingFile = nil; currentModel = nil
        if let cancelledModel { try? FileManager.default.removeItem(at: getModelPath(for: cancelledModel)) }
        scheduleDiskUsageUpdate(reason: "clearAll")
        logger.log(.info, "ModelDownloader", "Download cancelled")
    }

    public func pauseDownload() {
        guard !isPaused, let task = activeDownloadTask, let model = currentModel, let fileName = currentDownloadingFile else { return }
        transfers.clearIntent(); savingPauseCheckpoint = true; isPaused = true
        progressObservation?.invalidate(); progressObservation = nil; state = .paused
        task.cancel { data in
            Task { @MainActor in
                defer { self.savingPauseCheckpoint = false }
                guard !self.isCancelled else { return }
                if let d = data {
                    do {
                        try self.saveResumeDataToDisk(d, for: model, fileName: fileName)
                        self.logger.log(.info, "ModelDownloader", "Saved resumeData to disk", metadata: ["model": model.rawValue, "file": fileName])
                    } catch { self.logger.log(.warn, "ModelDownloader", "Failed to save resumeData", metadata: ["error": error.localizedDescription]) }
                } else { self.logger.log(.warn, "ModelDownloader", "No resumeData produced when pausing or missing context") }
                if self.activeDownloadTask === task { self.activeDownloadTask = nil }
            }
        }
        logger.log(.info, "ModelDownloader", "Download paused")
    }

    public func resumeDownload() {
        guard canResumeDownload else { return }
        isPaused = false
        logger.log(.info, "ModelDownloader", "Resuming download")
        guard let model = currentModel else { logger.log(.warn, "ModelDownloader", "No model to resume"); return }
        Task {
            guard currentModel == model, !isCancelled else { return }
            do { try await downloadModel(model, source: currentSource) }
            catch { self.logger.log(.error, "ModelDownloader", "Resume failed", metadata: ["error": error.localizedDescription]) }
        }
    }
    
    /// Get total size of downloaded models (scans actual files on disk)
    public func getTotalDownloadedSize() -> Int64 { Self.computeTotalDownloadedSize() }

    private func scheduleDiskUsageUpdate(reason: String) {
        diskUsageUpdateTask?.cancel()
        diskUsageUpdateTask = Task.detached(priority: .utility) { [weak self] in
            guard let self else { return }
            let size = Self.computeTotalDownloadedSize()
            guard !Task.isCancelled else { return }
            await MainActor.run { self.diskUsage = size }
        }
    }

    private nonisolated static func computeTotalDownloadedSize() -> Int64 {
        let modelsDir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("models")
        return FileManager.default.fileExists(atPath: modelsDir.path) ? computeDirectorySize(at: modelsDir) : 0
    }

    private nonisolated static func computeDirectorySize(at dir: URL) -> Int64 {
        guard let enumerator = FileManager.default.enumerator(at: dir, includingPropertiesForKeys: [.fileSizeKey, .isDirectoryKey], options: [.skipsHiddenFiles]) else { return 0 }
        var totalSize: Int64 = 0
        for case let fileURL as URL in enumerator {
            if let v = try? fileURL.resourceValues(forKeys: [.fileSizeKey, .isDirectoryKey]), v.isDirectory == false, let size = v.fileSize {
                totalSize += Int64(size)
            }
        }
        return totalSize
    }
    
    // MARK: - Private Methods

    private func downloadSingleFile(from url: URL, fileName: String, to destinationURL: URL, fileSize: Int64, previousBytes: Int64, totalBytes: Int64) async throws {
        let key = url.absoluteString
        let recovered = (await transfers.session.allTasks).compactMap { $0 as? URLSessionDownloadTask }
            .first { $0.taskDescription == key && ($0.state == .running || $0.state == .suspended) }
        return try await withCheckedThrowingContinuation { continuation in
            if isCancelled {
                recovered?.cancel()
                continuation.resume(throwing: NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled, userInfo: [NSLocalizedDescriptionKey: L10n.string("model_downloader.error.download_cancelled")]))
                return
            }
            self.currentDownloadingFile = fileName
            let usedResume = self.currentModel.flatMap { transfers.recoveredResumeData(for: key) ?? (try? self.loadResumeDataFromDisk(for: $0, fileName: fileName)) }
            let finishTask: @MainActor (Result<Void, Error>) -> Void = { result in
                self.progressObservation?.invalidate(); self.progressObservation = nil; self.activeDownloadTask = nil
                continuation.resume(with: result)
            }
            let completion: @Sendable (URL?, URLResponse?, Error?) -> Void = { temporaryURL, response, error in
                if let error {
                    let resumeData = (error as NSError).userInfo[NSURLSessionDownloadTaskResumeData] as? Data
                    Task { @MainActor in
                        if let resumeData, !self.isCancelled, let model = self.currentModel { try? self.saveResumeDataToDisk(resumeData, for: model, fileName: fileName) }
                        finishTask(.failure(self.isPaused ? ControlError.paused : error))
                    }
                    return
                }
                if let http = response as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
                    Task { @MainActor in finishTask(.failure(NSError(domain: NSURLErrorDomain, code: NSURLErrorBadServerResponse, userInfo: [NSLocalizedDescriptionKey: "HTTP \(http.statusCode)"]))) }
                    return
                }
                guard let temporaryURL else {
                    Task { @MainActor in finishTask(.failure(NSError(domain: "ModelDownloader", code: -1, userInfo: [NSLocalizedDescriptionKey: L10n.string("model_downloader.error.no_downloaded_file_found")]))) }
                    return
                }
                do {
                    try FileManager.default.createDirectory(at: destinationURL.deletingLastPathComponent(), withIntermediateDirectories: true)
                    if FileManager.default.fileExists(atPath: destinationURL.path) { try FileManager.default.removeItem(at: destinationURL) }
                    try FileManager.default.moveItem(at: temporaryURL, to: destinationURL)
                    Task { @MainActor in
                        if let model = self.currentModel { try? self.removeResumeDataFromDisk(for: model, fileName: fileName) }
                        finishTask(.success(()))
                    }
                } catch { Task { @MainActor in finishTask(.failure(error)) } }
            }
            if let staged = transfers.stagedFile(for: key), FileManager.default.fileExists(atPath: staged.path) { completion(staged, nil, nil); return }
            let task: URLSessionDownloadTask
            if let recovered { task = recovered }
            else if let resume = usedResume {
                let candidate = transfers.session.downloadTask(withResumeData: resume)
                let scheme = candidate.originalRequest?.url?.scheme?.lowercased()
                if scheme == nil || scheme == "http" || scheme == "https" { task = candidate }
                else { candidate.cancel(); task = transfers.session.downloadTask(with: url) }
            } else { task = transfers.session.downloadTask(with: url) }
            task.taskDescription = key
            self.activeDownloadTask = task
            let handleProgress: @MainActor @Sendable (Int64) -> Void = { fileBytesWritten in
                guard !self.isPaused, !self.isCancelled, self.activeDownloadTask === task else { return }
                let clampedFileBytes = max(0, min(fileBytesWritten, fileSize))
                let totalDownloaded = previousBytes + clampedFileBytes
                self.downloadedBytes = totalDownloaded
                let overall = totalBytes > 0 ? Double(totalDownloaded) / Double(totalBytes) : 0
                let now = Date(), elapsed = now.timeIntervalSince(self.lastProgressUpdate)
                if elapsed >= 1 {
                    let delta = max(0, totalDownloaded - self.lastDownloadedBytes)
                    self.downloadSpeed = Double(delta) / elapsed
                    self.lastDownloadedBytes = totalDownloaded; self.lastProgressUpdate = now
                    if fileSize > 10_000_000 {
                        self.logger.log(.debug, "ModelDownloader", "Progress update", metadata: [
                            "progress": String(format: "%.1f%%", overall * 100), "downloaded": self.formatBytes(totalDownloaded),
                            "total": self.formatBytes(totalBytes), "speed": self.formatBytes(Int64(self.downloadSpeed)) + "/s"
                        ])
                    }
                }
                self.state = .downloading(progress: max(0.0, min(0.99, overall)))
            }
            transfers.observe(task, progress: { totalBytesWritten, _ in
                handleProgress(totalBytesWritten)
            }, completion: completion)
            self.progressObservation = task.progress.observe(\.fractionCompleted, options: [.new]) { progress, _ in
                let fileBytes = Int64(Double(fileSize) * progress.fractionCompleted)
                Task { @MainActor in
                    handleProgress(fileBytes)
                }
            }
            task.resume()
            transfers.finishBackgroundWakeIfReady()
        }
    }

    private func hasEnoughDiskSpace(for model: ModelType) -> Bool {
        guard let freeSpace = (try? FileManager.default.attributesOfFileSystem(forPath: NSHomeDirectory()))?[.systemFreeSize] as? Int64 else { return false }
        return freeSpace > model.estimatedSize * 2
    }

    private func resumeDataDirectory(for model: ModelType) -> URL { getModelPath(for: model).appendingPathComponent("resume", isDirectory: true) }
    private func resumeDataFileURL(for model: ModelType, fileName: String) -> URL {
        resumeDataDirectory(for: model).appendingPathComponent("\(fileName.replacingOccurrences(of: "/", with: "_")).resume")
    }
    private func saveResumeDataToDisk(_ data: Data, for model: ModelType, fileName: String) throws {
        try FileManager.default.createDirectory(at: resumeDataDirectory(for: model), withIntermediateDirectories: true)
        try data.write(to: resumeDataFileURL(for: model, fileName: fileName), options: .atomic)
    }
    private func loadResumeDataFromDisk(for model: ModelType, fileName: String) throws -> Data? {
        let url = resumeDataFileURL(for: model, fileName: fileName)
        return FileManager.default.fileExists(atPath: url.path) ? try Data(contentsOf: url) : nil
    }
    private func removeResumeDataFromDisk(for model: ModelType, fileName: String) throws {
        let url = resumeDataFileURL(for: model, fileName: fileName)
        if FileManager.default.fileExists(atPath: url.path) { try FileManager.default.removeItem(at: url) }
    }
    private func getModelSize(_ model: ModelType) -> Int64? {
        let size = Self.computeDirectorySize(at: getModelPath(for: model))
        return size > 0 ? size : nil
    }
    private func formatBytes(_ bytes: Int64) -> String { ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file) }

    private nonisolated static func calculateSHA256(for fileURL: URL) throws -> String {
        guard let fileHandle = try? FileHandle(forReadingFrom: fileURL) else {
            throw NSError(domain: "ModelDownloader", code: -1, userInfo: [NSLocalizedDescriptionKey: L10n.string("model_downloader.error.unable_to_open_file")])
        }
        defer { try? fileHandle.close() }
        var hasher = SHA256()
        while autoreleasepool(invoking: {
            let data = fileHandle.readData(ofLength: 1024 * 1024)
            guard !data.isEmpty else { return false }
            hasher.update(data: data)
            return true
        }) {}
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
    
    /// Verify file integrity by comparing SHA256 hash


}

/// CFNetwork retains a background transfer across suspension and system termination.
/// Delegate delivery is serialized on the main queue. A finished file outlives its
/// temporary delegate URL even when the application has not rebuilt its model service.
@MainActor
final class IOSModelBackgroundTransfers: NSObject, @preconcurrency URLSessionDownloadDelegate {
    static let shared = IOSModelBackgroundTransfers(sessionID: identifier, defaults: .standard)
    static let identifier = (Bundle.main.bundleIdentifier ?? "nola") + ".model-downloads"
    private let sessionID: String
    private let defaults: UserDefaults
    private let storageRoot: URL?
    init(sessionID: String, defaults: UserDefaults, storageRoot: URL? = nil) {
        self.sessionID = sessionID
        self.defaults = defaults
        self.storageRoot = storageRoot
    }

    private let intentKey = "nola.model-download.in-flight"
    typealias Completion = @Sendable (URL?, URLResponse?, Error?) -> Void
    typealias ProgressHandler = @MainActor @Sendable (Int64, Int64) -> Void
    private var observers: [Int: Completion] = [:]
    private var progressHandlers: [Int: ProgressHandler] = [:]
    private var stagingErrors: [Int: Error] = [:]
    var eventsDelivered: (() -> Void)?
    private var backgroundBatchEnded = false
    private var wakeDeadline: Task<Void, Never>?

    lazy var session: URLSession = {
        let config = URLSessionConfiguration.background(withIdentifier: sessionID)
        config.sessionSendsLaunchEvents = true
        config.timeoutIntervalForResource = 7 * 24 * 60 * 60
        return URLSession(configuration: config, delegate: self, delegateQueue: .main)
    }()

    var intent: (model: ModelDownloader.ModelType, source: ModelDownloader.ModelSource)? {
        guard let values = defaults.stringArray(forKey: intentKey), values.count == 2,
              let model = ModelDownloader.ModelType(rawValue: values[0]),
              let source = ModelDownloader.ModelSource(rawValue: values[1]) else { return nil }
        return (model, source)
    }

    func setIntent(_ model: ModelDownloader.ModelType, source: ModelDownloader.ModelSource) {
        defaults.set([model.rawValue, source.rawValue], forKey: intentKey)
    }

    func clearIntent() {
        defaults.removeObject(forKey: intentKey)
        finishBackgroundWakeIfReady()
    }

    func observe(
        _ task: URLSessionDownloadTask,
        progress: ProgressHandler? = nil,
        completion: @escaping Completion
    ) {
        observers[task.taskIdentifier] = completion
        if let progress {
            progressHandlers[task.taskIdentifier] = progress
        }
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didWriteData bytesWritten: Int64,
        totalBytesWritten: Int64,
        totalBytesExpectedToWrite: Int64
    ) {
        progressHandlers[downloadTask.taskIdentifier]?(totalBytesWritten, totalBytesExpectedToWrite)
    }

    func stagedFile(for key: String) -> URL? {
        guard let intent, let file = intent.model.requiredFiles.first(where: {
            intent.model.fileURL(fileName: $0.name, source: intent.source)?.absoluteString == key
        }) else { return nil }
        return (storageRoot?.appendingPathComponent(intent.model.rawValue) ?? ModelDownloader.modelPath(for: intent.model))
            .appendingPathComponent(".transfers")
            .appendingPathComponent(intent.source.rawValue)
            .appendingPathComponent(file.name)
    }

    func recoveredResumeData(for key: String) -> Data? {
        guard let resume = stagedFile(for: key)?.appendingPathExtension("resume") else { return nil }
        return try? Data(contentsOf: resume)
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask,
                    didFinishDownloadingTo location: URL) {
        guard let http = downloadTask.response as? HTTPURLResponse, (200...299).contains(http.statusCode),
              let key = downloadTask.taskDescription, let output = stagedFile(for: key) else { return }
        do {
            let manager = FileManager.default
            if http.statusCode == 200, http.expectedContentLength >= 0,
               http.value(forHTTPHeaderField: "Content-Encoding") == nil {
                let size = try location.resourceValues(forKeys: [.fileSizeKey]).fileSize
                guard size.map(Int64.init) == http.expectedContentLength else { throw URLError(.cannotDecodeContentData) }
            }
            try manager.createDirectory(at: output.deletingLastPathComponent(), withIntermediateDirectories: true)
            if manager.fileExists(atPath: output.path) {
                _ = try manager.replaceItemAt(output, withItemAt: location)
            } else {
                try manager.moveItem(at: location, to: output)
            }
            try? manager.removeItem(at: output.appendingPathExtension("resume"))
        } catch { stagingErrors[downloadTask.taskIdentifier] = error }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        progressHandlers.removeValue(forKey: task.taskIdentifier)
        let failure = stagingErrors.removeValue(forKey: task.taskIdentifier) ?? error
        let staged = task.taskDescription.flatMap(stagedFile(for:))
        if let observer = observers.removeValue(forKey: task.taskIdentifier) {
            observer(staged, task.response, failure)
        } else if let staged, let error = error as NSError?,
                  let resume = error.userInfo[NSURLSessionDownloadTaskResumeData] as? Data {
            // The OS can deliver a network failure before the app's runner reattaches.
            try? FileManager.default.createDirectory(at: staged.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? resume.write(to: staged.appendingPathExtension("resume"), options: .atomic)
        }
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        guard eventsDelivered != nil else { return }
        backgroundBatchEnded = true
        finishBackgroundWakeIfReady()
        if backgroundBatchEnded {
            // Let the runner enqueue the next shard before UIKit suspends us.
            // Release the OS wake even if the store or runner cannot start.
            wakeDeadline?.cancel()
            wakeDeadline = Task {
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
                finishBackgroundWake()
            }
        }
    }

    func finishBackgroundWakeIfReady() {
        if backgroundBatchEnded && (intent == nil || !observers.isEmpty) { finishBackgroundWake() }
    }

    private func finishBackgroundWake() {
        wakeDeadline?.cancel()
        wakeDeadline = nil
        backgroundBatchEnded = false
        let completion = eventsDelivered
        eventsDelivered = nil
        completion?()
    }
}
