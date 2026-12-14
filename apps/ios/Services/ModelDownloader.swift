// SPDX-License-Identifier: Apache-2.0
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
        case notDownloaded
        case downloading(progress: Double)
        case downloaded
        case failed(error: String)
        case paused
    }
    
    public enum ModelSource: String, CaseIterable, Identifiable, Sendable {
        case modelscope
        case huggingface

        public var id: String { rawValue }

        private static let defaultsKey = "nola.local_model.download_source"

        public static func defaultSource(
            timeZone: TimeZone = .current,
            locale: Locale = .current,
            preferredLanguages: [String] = Locale.preferredLanguages
        ) -> ModelSource {
            let isUTCPlus8 = timeZone.secondsFromGMT() == 8 * 3600
            let tzID = timeZone.identifier.lowercased()
            let isChinaTimeZone = tzID == "asia/shanghai"
                || tzID == "asia/chongqing"
                || tzID == "asia/harbin"
                || tzID == "asia/urumqi"
                || tzID == "asia/beijing"
            let regionCode = locale.region?.identifier.uppercased()
            let localeID = locale.identifier.lowercased()
            let hasChineseLanguage = preferredLanguages.first?.lowercased().hasPrefix("zh-hans") == true
                || preferredLanguages.first?.lowercased().hasPrefix("zh-cn") == true
                || localeID.contains("zh_hans")
                || localeID.contains("zh-hans")
                || localeID.contains("zh_cn")
                || localeID.contains("zh-cn")
            if isUTCPlus8 || isChinaTimeZone || regionCode == "CN" || hasChineseLanguage {
                return .modelscope
            }
            return .huggingface
        }

        public static var preferred: ModelSource {
            if let stored = UserDefaults.standard.string(forKey: defaultsKey),
               let source = ModelSource(rawValue: stored) {
                return source
            }
            return defaultSource()
        }

        static func persistPreferred(_ source: ModelSource) {
            UserDefaults.standard.set(source.rawValue, forKey: defaultsKey)
        }

        public var displayName: String {
            switch self {
            case .huggingface:
                return "Hugging Face"
            case .modelscope:
                return NSLocalizedString(
                    "model.download.source.modelscope",
                    value: "ModelScope (recommended in China)",
                    comment: "ModelScope download source option"
                )
            }
        }
    }
    
    public enum ModelType: String, CaseIterable {
        case qwen3_5_0_8b = "mlx-community/Qwen3.5-0.8B-MLX-4bit"
        case qwen3_5_4b = "mlx-community/Qwen3.5-4B-MLX-4bit"
        
        var displayName: String {
            switch self {
            case .qwen3_5_0_8b: return "Qwen3.5 0.8B (4-bit)"
            case .qwen3_5_4b: return "Qwen3.5 4B (4-bit)"
            }
        }
        
        var description: String {
            switch self {
            case .qwen3_5_0_8b:
                return NSLocalizedString("Fast, compact, and suitable for lightweight conversations.", comment: "Local model description")
            case .qwen3_5_4b:
                return NSLocalizedString("Recommended for higher-quality writing, reasoning, and tool use.", comment: "Local model description")
            }
        }
        
        // Estimated size used for disk checks. Keep consistent with `totalSize` (sum of requiredFiles).
        var estimatedSize: Int64 {
            return totalSize
        }

        var contextWindowTokens: Int { 65_536 }
        var nativeContextWindowTokens: Int { 262_144 }

        var estimatedRuntimeBytesAt64K: Int64 {
            switch self {
            case .qwen3_5_0_8b: return 3_000_000_000
            case .qwen3_5_4b: return 7_000_000_000
            }
        }

        var recommendedUnifiedMemoryBytes: UInt64 {
            switch self {
            case .qwen3_5_0_8b: return 5_500_000_000 // 6 GB-class iOS devices
            case .qwen3_5_4b: return 7_500_000_000   // 8 GB+ iOS devices
            }
        }

        public func isRecommended(forPhysicalMemoryBytes memoryBytes: UInt64) -> Bool {
            switch self {
            case .qwen3_5_0_8b:
                return memoryBytes < ModelType.qwen3_5_4b.recommendedUnifiedMemoryBytes
            case .qwen3_5_4b:
                return memoryBytes >= recommendedUnifiedMemoryBytes
            }
        }

        var isRecommendedForCurrentDevice: Bool {
            isRecommended(forPhysicalMemoryBytes: ProcessInfo.processInfo.physicalMemory)
        }
        
        var huggingfaceURL: String {
            switch self {
            case .qwen3_5_0_8b: return "https://huggingface.co/mlx-community/Qwen3.5-0.8B-MLX-4bit"
            case .qwen3_5_4b: return "https://huggingface.co/mlx-community/Qwen3.5-4B-MLX-4bit"
            }
        }
        
        var modelscopeURL: String {
            switch self {
            case .qwen3_5_0_8b: return "https://modelscope.cn/models/lmstudio-community/Qwen3.5-0.8B-MLX-4bit"
            case .qwen3_5_4b: return "https://modelscope.cn/models/lmstudio-community/Qwen3.5-4B-MLX-4bit"
            }
        }
        
        var huggingfaceRepo: String {
            switch self {
            case .qwen3_5_0_8b: return "mlx-community/Qwen3.5-0.8B-MLX-4bit"
            case .qwen3_5_4b: return "mlx-community/Qwen3.5-4B-MLX-4bit"
            }
        }

        // Map downloader model types to MLX/LMModel names used by MLXService.availableModels
        // This enables precise binding between a downloaded model and the local LMModel identity.
        var mlxModelName: String? {
            switch self {
            case .qwen3_5_0_8b: return rawValue
            case .qwen3_5_4b: return rawValue
            }
        }

        #if os(iOS)
        public var canonicalModelInfo: ModelInfo {
            ModelInfo(
                id: rawValue,
                name: displayName,
                source: "local",
                isLocal: true
            )
        }
        #endif
        
        var modelscopeRepo: String {
            switch self {
            case .qwen3_5_0_8b: return "lmstudio-community/Qwen3.5-0.8B-MLX-4bit"
            case .qwen3_5_4b: return "lmstudio-community/Qwen3.5-4B-MLX-4bit"
            }
        }
        
        nonisolated var requiredFiles: [(name: String, size: Int64, sha256: String)] {
            // These estimates are for space planning and progress only.
            switch self {
            case .qwen3_5_0_8b: return Self.qwen35Files(weightBytes: 625_229_487)
            case .qwen3_5_4b: return Self.qwen35Files(weightBytes: 3_030_000_000)
            }
        }

        private nonisolated static func qwen35Files(weightBytes: Int64) -> [(name: String, size: Int64, sha256: String)] {
            [
                ("config.json", 4_000, ""),
                ("model.safetensors", weightBytes, ""),
                ("model.safetensors.index.json", 72_000, ""),
                ("chat_template.jinja", 8_000, ""),
                ("tokenizer.json", 20_000_000, ""),
                ("tokenizer_config.json", 12_000, ""),
                ("vocab.json", 6_720_000, ""),
                ("preprocessor_config.json", 2_000, ""),
                ("processor_config.json", 2_000, ""),
                ("video_preprocessor_config.json", 2_000, "")
            ]
        }
        
        var totalSize: Int64 {
            return requiredFiles.reduce(0) { $0 + $1.size }
        }

        nonisolated func validatesDownloadedFiles(at directory: URL) -> Bool {
            let fileManager = FileManager.default
            let receipts = ModelDownloader.loadVerifiedReceipts(in: directory)
            for file in requiredFiles {
                let url = directory.appendingPathComponent(file.name)
                guard let attributes = try? fileManager.attributesOfItem(atPath: url.path),
                      let size = attributes[.size] as? NSNumber,
                      size.int64Value > 0 else {
                    return false
                }
                if file.name == "model.safetensors",
                   ModelDownloader.isVerifiedShardOnDisk(at: url, fileName: file.name,
                        expectedHash: file.sha256, receipts: receipts) == nil { return false }
                if file.name.hasSuffix(".json") {
                    guard let data = try? Data(contentsOf: url),
                          (try? JSONSerialization.jsonObject(with: data)) != nil else {
                        return false
                    }
                }
            }

            let indexURL = directory.appendingPathComponent("model.safetensors.index.json")
            guard let indexData = try? Data(contentsOf: indexURL),
                  let index = try? JSONSerialization.jsonObject(with: indexData) as? [String: Any],
                  let weightMap = index["weight_map"] as? [String: String],
                  !weightMap.isEmpty else {
                return false
            }
            return Set(weightMap.values).allSatisfy {
                fileManager.fileExists(atPath: directory.appendingPathComponent($0).path)
            }
        }
        
        func pageURL(from source: ModelSource) -> String {
            switch source {
            case .huggingface:
                return huggingfaceURL
            case .modelscope:
                return modelscopeURL
            }
        }
        
        func fileURL(fileName: String, source: ModelSource) -> URL? {
            switch source {
            case .huggingface:
                return URL(string: "https://huggingface.co/\(huggingfaceRepo)/resolve/main/\(fileName)")
            case .modelscope:
                return URL(string: "https://modelscope.cn/models/\(modelscopeRepo)/resolve/master/\(fileName)")
            }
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
        guard !downloaded.isEmpty else { return }
        let existingLocalIDs = Set(ModelSelectionManager.getAvailableModels().filter(\.isLocal).map(\.id))
        for model in downloaded where !existingLocalIDs.contains(model.rawValue) {
            ModelSelectionManager.addModel(model.canonicalModelInfo)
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
        let url = verifiedReceiptURL(in: modelPath)
        guard let data = try? Data(contentsOf: url),
              let receipts = try? JSONDecoder().decode([String: VerifiedFileReceipt].self, from: data) else {
            return [:]
        }
        return receipts
    }

    private nonisolated static func saveVerifiedReceipts(_ receipts: [String: VerifiedFileReceipt], in modelPath: URL) {
        let url = verifiedReceiptURL(in: modelPath)
        guard let data = try? JSONEncoder().encode(receipts) else { return }
        try? data.write(to: url, options: .atomic)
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
        guard !downloadInFlight, !savingPauseCheckpoint, !isPaused else {
            logger.log(.warn, "ModelDownloader", "Download already in progress")
            return
        }

        downloadInFlight = true
        transfers.setIntent(model, source: source)
        defer { downloadInFlight = false; transfers.clearIntent() }
        // mark current model for resume semantics
        currentModel = model
        currentSource = source
        
        isCancelled = false
        
        // Check if already downloaded off the main thread
        let modelDirectory = getModelPath(for: model)
        let alreadyDownloaded = await Task.detached(priority: .utility) {
            Self.validateDownloadedModelOnDisk(model, at: modelDirectory)
        }.value
        guard !isCancelled else { return }
        if alreadyDownloaded {
            logger.log(.info, "ModelDownloader", "Model already downloaded")
            await MainActor.run {
                downloadedModels.insert(model)
                incompleteModels.remove(model)
                currentDownloadingFile = nil
                currentModel = nil
                state = .downloaded
            }
            return
        }
        
        // Check available disk space
        guard hasEnoughDiskSpace(for: model) else {
            let error = String(
                format: NSLocalizedString(
                    "model.downloader.insufficient_disk_space",
                    value: "Insufficient disk space. At least %@ is required.",
                    comment: "Insufficient disk space for model download"
                ),
                formatBytes(model.estimatedSize * 2)
            )
            logger.log(.error, "ModelDownloader", error)
            await MainActor.run {
                currentDownloadingFile = nil
                currentModel = nil
                state = .failed(error: error)
            }
            return
        }
        
        await MainActor.run {
            state = .downloading(progress: 0)
            totalBytes = model.totalSize
            downloadedBytes = 0
            downloadSpeed = 0
            lastDownloadedBytes = 0
            lastProgressUpdate = Date()
        }
        
        logger.log(.info, "ModelDownloader", "Starting download", metadata: [
            "model": model.rawValue,
            "source": source.displayName,
            "files": "\(model.requiredFiles.count)",
            "totalSize": formatBytes(model.totalSize)
        ])
        
        do {
            let modelPath = getModelPath(for: model)
            try FileManager.default.createDirectory(at: modelPath, withIntermediateDirectories: true)
            
            var accumulatedBytes: Int64 = 0
            var verifiedReceipts = Self.loadVerifiedReceipts(in: modelPath)
            for (index, fileInfo) in model.requiredFiles.enumerated() {
                guard let fileURL = model.fileURL(fileName: fileInfo.name, source: source) else {
                    throw NSError(domain: "ModelDownloader", code: -2, userInfo: [
                        NSLocalizedDescriptionKey: "Invalid download URL for \(fileInfo.name)"
                    ])
                }
                let destinationURL = modelPath.appendingPathComponent(fileInfo.name)

                let receiptsSnapshot = verifiedReceipts
                let existingReceipt = await Task.detached(priority: .utility) {
                    Self.isVerifiedShardOnDisk(
                        at: destinationURL,
                        fileName: fileInfo.name,
                        expectedHash: fileInfo.sha256,
                        receipts: receiptsSnapshot
                    )
                }.value
                if isCancelled { throw CancellationError() }
                if let existingReceipt {
                    verifiedReceipts[fileInfo.name] = existingReceipt
                    Self.saveVerifiedReceipts(verifiedReceipts, in: modelPath)
                    accumulatedBytes += fileInfo.size
                    let skippedProgress = model.totalSize > 0
                        ? max(0.0, min(0.99, Double(accumulatedBytes) / Double(model.totalSize)))
                        : 0.0
                    await MainActor.run {
                        guard !self.isPaused, !self.isCancelled else { return }
                        self.downloadedBytes = accumulatedBytes
                        self.lastDownloadedBytes = accumulatedBytes
                        self.state = .downloading(progress: skippedProgress)
                    }
                    logger.log(.info, "ModelDownloader", "Reusing verified local shard", metadata: [
                        "file": fileInfo.name,
                        "progress": "\(index + 1)/\(model.requiredFiles.count)"
                    ])
                    continue
                }
                
                logger.log(.info, "ModelDownloader", "Downloading file", metadata: [
                    "file": fileInfo.name,
                    "size": formatBytes(fileInfo.size),
                    "progress": "\(index + 1)/\(model.requiredFiles.count)"
                ])
                
                let maxRetries = 3
                var attemptCount = 0
                var downloadSucceeded = false
                
                while attemptCount < maxRetries && !downloadSucceeded {
                    attemptCount += 1
                    if isPaused { throw ControlError.paused }
                    if isCancelled {
                        throw NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled, userInfo: [
                            NSLocalizedDescriptionKey: L10n.string("model_downloader.error.download_cancelled")
                        ])
                    }
                    
                        do {
                            if attemptCount > 1 {
                                try? FileManager.default.removeItem(at: destinationURL)
                                logger.log(.info, "ModelDownloader", "Retrying download", metadata: [
                                    "file": fileInfo.name,
                                    "attempt": "\(attemptCount)/\(maxRetries)"
                                ])
                            }
                            try await downloadSingleFile(
                                from: fileURL,
                                fileName: fileInfo.name,
                                to: destinationURL,
                                fileSize: fileInfo.size,
                                previousBytes: accumulatedBytes,
                                totalBytes: model.totalSize
                            )
                        logger.log(.info, "ModelDownloader", "Verifying file integrity", metadata: ["file": fileInfo.name])
                        let receipt = await Task.detached(priority: .utility) {
                            Self.isVerifiedShardOnDisk(at: destinationURL, fileName: fileInfo.name,
                                expectedHash: fileInfo.sha256, receipts: [:], justDownloaded: true)
                        }.value
                        if isCancelled { throw CancellationError() }
                        if let receipt {
                            verifiedReceipts[fileInfo.name] = receipt
                            Self.saveVerifiedReceipts(verifiedReceipts, in: modelPath)
                            logger.log(.info, "ModelDownloader", "File verified", metadata: ["file": fileInfo.name])
                            downloadSucceeded = true
                        } else {
                            logger.log(.warn, "ModelDownloader", "File verification failed", metadata: [
                                "file": fileInfo.name,
                                "attempt": "\(attemptCount)/\(maxRetries)"
                            ])
                            
                            if attemptCount >= maxRetries {
                                throw NSError(domain: "ModelDownloader", code: -1, userInfo: [
                                    NSLocalizedDescriptionKey: L10n.format("model_downloader.error.file_download_failed_after_retries_format", fileInfo.name, maxRetries)
                                ])
                            }
                        }
                        
                        } catch {
                        if (error as? ControlError) == .paused || isCancelled || (error as NSError).code == NSURLErrorCancelled {
                            throw error
                        }
                        
                        logger.log(.error, "ModelDownloader", "Download failed", metadata: [
                            "file": fileInfo.name,
                            "attempt": "\(attemptCount)/\(maxRetries)",
                            "error": error.localizedDescription
                        ])
                        
                        if attemptCount >= maxRetries {
                            throw error
                        }
                        
                        try await Task.sleep(nanoseconds: 1_000_000_000)
                    }
                }
                
                accumulatedBytes += fileInfo.size
            }

            if isCancelled { throw CancellationError() }
            if isPaused { throw ControlError.paused }
            Self.saveVerifiedReceipts(verifiedReceipts, in: modelPath)

            await MainActor.run {
                downloadedModels.insert(model)
                incompleteModels.remove(model)
                state = .downloaded
                #if os(iOS)
                ModelSelectionManager.addModel(model.canonicalModelInfo)
                #endif
                scheduleDiskUsageUpdate(reason: "downloadCompleted")
            }

            // clear resume state on success: remove any resume data persisted for this model
            if let model = currentModel {
                try? FileManager.default.removeItem(at: resumeDataDirectory(for: model))
            }
            isPaused = false
            currentDownloadingFile = nil
            currentModel = nil
            
            logger.log(.info, "ModelDownloader", "Download completed successfully", metadata: [
                "model": model.rawValue,
                "files": "\(model.requiredFiles.count)"
            ])
        } catch {
            // If paused, keep partial files and don't treat as failure
            if let controlError = error as? ControlError, controlError == .paused {
                logger.log(.info, "ModelDownloader", "Download paused by user")
                await MainActor.run {
                    state = .paused
                }
                return
            }

            if isCancelled {
                // Explicit cancellation discards the model directory cleanly.
                try? FileManager.default.removeItem(at: getModelPath(for: model))
                logger.log(.info, "ModelDownloader", "Download cancelled")
                await MainActor.run {
                    incompleteModels.remove(model)
                    state = .notDownloaded
                    downloadedBytes = 0
                    totalBytes = 0
                    downloadSpeed = 0
                    lastDownloadedBytes = 0
                    currentDownloadingFile = nil
                    currentModel = nil
                    scheduleDiskUsageUpdate(reason: "downloadCancelled")
                }
                return
            }

            // Preserve already-downloaded valid shard files and resume data across
            // transient errors so retrying does not discard multi-GB progress.
            logger.log(.error, "ModelDownloader", "Download failed", metadata: ["error": error.localizedDescription])
            
            await MainActor.run {
                incompleteModels.insert(model)
                state = .failed(error: error.localizedDescription)
                downloadSpeed = 0
                currentDownloadingFile = nil
                currentModel = nil
                scheduleDiskUsageUpdate(reason: "downloadFailed")
            }
            throw error
        }
    }
    
    /// Delete a downloaded model
    public func deleteModel(_ model: ModelType) throws {
        let modelPath = getModelPath(for: model)
        
        guard FileManager.default.fileExists(atPath: modelPath.path) else {
            logger.log(.warn, "ModelDownloader", "Model not found for deletion")
            return
        }
        
        try FileManager.default.removeItem(at: modelPath)
        downloadedModels.remove(model)
        incompleteModels.remove(model)
        #if os(iOS)
        ModelSelectionManager.removeModel(model.canonicalModelInfo)
        #endif
        
        if downloadedModels.isEmpty {
            state = .notDownloaded
        }
        
        scheduleDiskUsageUpdate(reason: "removeModel")
        
        logger.log(.info, "ModelDownloader", "Model deleted", metadata: ["model": model.rawValue])
    }

    /// Delete a downloaded model off the main actor so multi-GB directory removal never blocks UI.
    @MainActor
    public func deleteModelAsync(_ model: ModelType) async throws {
        let modelPath = getModelPath(for: model)
        let deleted = try await Task.detached(priority: .userInitiated) {
            guard FileManager.default.fileExists(atPath: modelPath.path) else { return false }
            try FileManager.default.removeItem(at: modelPath)
            return true
        }.value

        guard deleted else {
            logger.log(.warn, "ModelDownloader", "Model not found for deletion")
            return
        }

        downloadedModels.remove(model)
        incompleteModels.remove(model)
        #if os(iOS)
        ModelSelectionManager.removeModel(model.canonicalModelInfo)
        #endif

        if downloadedModels.isEmpty {
            state = .notDownloaded
        }

        scheduleDiskUsageUpdate(reason: "removeModel")
        logger.log(.info, "ModelDownloader", "Model deleted", metadata: ["model": model.rawValue])
    }
    
    /// Cancel ongoing download
    public func cancelDownload() {
        let cancelledModel = currentModel
        isCancelled = true
        transfers.clearIntent()
        // Cancel means discard. Pause is the explicit resumable operation.
        progressObservation?.invalidate()
        progressObservation = nil
        activeDownloadTask?.cancel()
        activeDownloadTask = nil
        isPaused = false
        
        downloadedBytes = 0
        totalBytes = 0
        downloadSpeed = 0
        lastDownloadedBytes = 0
        
        state = .notDownloaded
        currentDownloadingFile = nil
        currentModel = nil

        if let cancelledModel {
            try? FileManager.default.removeItem(at: getModelPath(for: cancelledModel))
        }

        scheduleDiskUsageUpdate(reason: "clearAll")
        
        logger.log(.info, "ModelDownloader", "Download cancelled")
        // No Rust cleanup required for Swift-only downloads
    }
    
    /// Pause download
    public func pauseDownload() {
        guard !isPaused, let task = activeDownloadTask, let model = currentModel, let fileName = currentDownloadingFile else { return }
        transfers.clearIntent()
        savingPauseCheckpoint = true
        isPaused = true
        progressObservation?.invalidate()
        progressObservation = nil
        state = .paused

        let resumeHandler: (Data?) -> Void = { data in
            Task { @MainActor in
                defer { self.savingPauseCheckpoint = false }
                guard !self.isCancelled else { return }
                if let d = data {
                    do {
                        try self.saveResumeDataToDisk(d, for: model, fileName: fileName)
                        self.logger.log(.info, "ModelDownloader", "Saved resumeData to disk", metadata: ["model": model.rawValue, "file": fileName])
                    } catch {
                        self.logger.log(.warn, "ModelDownloader", "Failed to save resumeData", metadata: ["error": error.localizedDescription])
                    }
                } else {
                    self.logger.log(.warn, "ModelDownloader", "No resumeData produced when pausing or missing context")
                }
                if self.activeDownloadTask === task {
                    self.activeDownloadTask = nil
                }
            }
        }

        task.cancel(byProducingResumeData: resumeHandler)
        logger.log(.info, "ModelDownloader", "Download paused")
    }
    
    /// Resume download
    public func resumeDownload() {
        // If we have resume data and a current model, restart the download flow
        guard canResumeDownload else { return }
        isPaused = false
        logger.log(.info, "ModelDownloader", "Resuming download")
        if let model = currentModel {
            Task {
                guard currentModel == model, !isCancelled else { return }
                do {
                    try await downloadModel(model, source: currentSource)
                } catch {
                    self.logger.log(.error, "ModelDownloader", "Resume failed", metadata: ["error": error.localizedDescription])
                }
            }
        } else {
            logger.log(.warn, "ModelDownloader", "No model to resume")
        }
    }
    
    /// Get total size of downloaded models (scans actual files on disk)
    public func getTotalDownloadedSize() -> Int64 {
        let cacheDir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        let modelsDir = cacheDir.appendingPathComponent("models")
        
        guard FileManager.default.fileExists(atPath: modelsDir.path) else {
            return 0
        }
        
        var totalSize: Int64 = 0
        
        guard let enumerator = FileManager.default.enumerator(
            at: modelsDir,
            includingPropertiesForKeys: [.fileSizeKey, .isDirectoryKey],
            options: [.skipsHiddenFiles]
        ) else {
            return 0
        }
        
        for case let fileURL as URL in enumerator {
            guard let resourceValues = try? fileURL.resourceValues(forKeys: [.fileSizeKey, .isDirectoryKey]),
                  let isDirectory = resourceValues.isDirectory,
                  !isDirectory,  // Count file size only for regular files.
                  let fileSize = resourceValues.fileSize else {
                continue
            }
            totalSize += Int64(fileSize)
        }
        
        return totalSize
    }
    
    /// Update cached disk usage (call after file operations)
    ///
    /// Important: This must not run on the main thread because it can enumerate large
    /// directories and block UI/startup.
    private func scheduleDiskUsageUpdate(reason: String) {
        diskUsageUpdateTask?.cancel()
        diskUsageUpdateTask = Task.detached(priority: .utility) { [weak self] in
            guard let self else { return }
            let size = Self.computeTotalDownloadedSize()
            guard !Task.isCancelled else { return }
            await MainActor.run {
                self.diskUsage = size
            }
        }
    }

    private nonisolated static func computeTotalDownloadedSize() -> Int64 {
        let fm = FileManager.default
        let cacheDir = fm.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        let modelsDir = cacheDir.appendingPathComponent("models")
        return Self.computeDirectorySize(at: modelsDir)
    }

    private nonisolated static func computeDirectorySize(at dir: URL) -> Int64 {
        var totalSize: Int64 = 0

        guard let enumerator = FileManager.default.enumerator(
            at: dir,
            includingPropertiesForKeys: [.fileSizeKey, .isDirectoryKey],
            options: [.skipsHiddenFiles]
        ) else {
            return 0
        }

        for case let fileURL as URL in enumerator {
            guard let resourceValues = try? fileURL.resourceValues(forKeys: [.fileSizeKey, .isDirectoryKey]),
                  let isDirectory = resourceValues.isDirectory,
                  !isDirectory,
                  let fileSize = resourceValues.fileSize else {
                continue
            }
            totalSize += Int64(fileSize)
        }

        return totalSize
    }
    
    // MARK: - Private Methods

    /// Download a single file with native URLSession progress and resume support.
    private func downloadSingleFile(from url: URL, fileName: String, to destinationURL: URL, fileSize: Int64, previousBytes: Int64, totalBytes: Int64) async throws {
        let key = url.absoluteString
        let previousTasks = await transfers.session.allTasks
        let recovered = previousTasks.compactMap { $0 as? URLSessionDownloadTask }.first {
            $0.taskDescription == key && ($0.state == .running || $0.state == .suspended)
        }
        return try await withCheckedThrowingContinuation { continuation in
            if isCancelled {
                recovered?.cancel()
                continuation.resume(throwing: NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled, userInfo: [NSLocalizedDescriptionKey: L10n.string("model_downloader.error.download_cancelled")]))
                return
            }

            // Track current downloading file
            self.currentDownloadingFile = fileName

            // If we have resume data for the current download file on disk, try resuming
            var usedResume: Data? = nil
            if let model = self.currentModel {
                usedResume = transfers.recoveredResumeData(for: key) ?? (try? self.loadResumeDataFromDisk(for: model, fileName: fileName))
            }

            let completion: @Sendable (URL?, URLResponse?, Error?) -> Void = { temporaryURL, response, error in
                if let error {
                    let resumeData = (error as NSError).userInfo[NSURLSessionDownloadTaskResumeData] as? Data
                    Task { @MainActor in
                        if let resumeData, !self.isCancelled, let model = self.currentModel {
                            try? self.saveResumeDataToDisk(resumeData, for: model, fileName: fileName)
                        }
                        self.progressObservation?.invalidate()
                        self.progressObservation = nil
                        self.activeDownloadTask = nil
                        continuation.resume(throwing: self.isPaused ? ControlError.paused : error)
                    }
                    return
                }
                if let http = response as? HTTPURLResponse,
                   !(200...299).contains(http.statusCode) {
                    Task { @MainActor in
                        self.progressObservation?.invalidate()
                        self.progressObservation = nil
                        self.activeDownloadTask = nil
                        continuation.resume(throwing: NSError(
                            domain: NSURLErrorDomain,
                            code: NSURLErrorBadServerResponse,
                            userInfo: [NSLocalizedDescriptionKey: "HTTP \(http.statusCode)"]
                        ))
                    }
                    return
                }
                guard let temporaryURL else {
                    Task { @MainActor in
                        self.progressObservation?.invalidate()
                        self.progressObservation = nil
                        self.activeDownloadTask = nil
                        continuation.resume(throwing: NSError(
                            domain: "ModelDownloader",
                            code: -1,
                            userInfo: [NSLocalizedDescriptionKey: L10n.string("model_downloader.error.no_downloaded_file_found")]
                        ))
                    }
                    return
                }
                do {
                    // URLSession owns the temporary file only while this
                    // completion callback is running. Moving it after an actor
                    // hop lets CFNetwork delete it first.
                    try FileManager.default.createDirectory(
                        at: destinationURL.deletingLastPathComponent(),
                        withIntermediateDirectories: true
                    )
                    if FileManager.default.fileExists(atPath: destinationURL.path) {
                        try FileManager.default.removeItem(at: destinationURL)
                    }
                    try FileManager.default.moveItem(at: temporaryURL, to: destinationURL)
                    Task { @MainActor in
                        self.progressObservation?.invalidate()
                        self.progressObservation = nil
                        self.activeDownloadTask = nil
                        if let model = self.currentModel {
                            try? self.removeResumeDataFromDisk(for: model, fileName: fileName)
                        }
                        continuation.resume(returning: ())
                    }
                } catch {
                    Task { @MainActor in
                        self.progressObservation?.invalidate()
                        self.progressObservation = nil
                        self.activeDownloadTask = nil
                        continuation.resume(throwing: error)
                    }
                }
            }

            if let staged = transfers.stagedFile(for: key), FileManager.default.fileExists(atPath: staged.path) {
                completion(staged, nil, nil)
                return
            }
            let task: URLSessionDownloadTask
            if let recovered { task = recovered }
            else if let resume = usedResume {
                let candidate = transfers.session.downloadTask(withResumeData: resume)
                let hasDisallowedScheme: Bool
                if let candidateURL = candidate.originalRequest?.url {
                    let scheme = candidateURL.scheme?.lowercased()
                    hasDisallowedScheme = scheme != "http" && scheme != "https"
                } else {
                    hasDisallowedScheme = false
                }
                if !hasDisallowedScheme { task = candidate }
                else {
                    candidate.cancel()
                    task = transfers.session.downloadTask(with: url)
                }
            }
            else { task = transfers.session.downloadTask(with: url) }
            task.taskDescription = key
            transfers.observe(task, completion: completion)
            self.activeDownloadTask = task
            self.progressObservation = task.progress.observe(\.fractionCompleted, options: [.new]) { progress, _ in
                let currentFileBytes = Int64(Double(fileSize) * progress.fractionCompleted)
                let totalDownloaded = previousBytes + currentFileBytes
                Task { @MainActor in
                    guard !self.isPaused, !self.isCancelled, self.activeDownloadTask === task else { return }
                    self.downloadedBytes = totalDownloaded
                    let overallProgress = totalBytes > 0 ? Double(totalDownloaded) / Double(totalBytes) : 0
                    let now = Date()
                    let timeElapsed = now.timeIntervalSince(self.lastProgressUpdate)
                    if timeElapsed >= 1 {
                        let bytesDownloaded = totalDownloaded - self.lastDownloadedBytes
                        self.downloadSpeed = Double(bytesDownloaded) / timeElapsed
                        self.lastDownloadedBytes = totalDownloaded
                        self.lastProgressUpdate = now
                        if fileSize > 10_000_000 {
                            self.logger.log(.debug, "ModelDownloader", "Progress update", metadata: [
                                "progress": String(format: "%.1f%%", overallProgress * 100),
                                "downloaded": self.formatBytes(totalDownloaded),
                                "total": self.formatBytes(totalBytes),
                                "speed": self.formatBytes(Int64(self.downloadSpeed)) + "/s"
                            ])
                        }
                    }
                    let clampedProgress = max(0.0, min(0.99, overallProgress))
                    self.state = .downloading(progress: clampedProgress)
                }
            }
            task.resume()
            transfers.finishBackgroundWakeIfReady()
        }
    }
    
    private func hasEnoughDiskSpace(for model: ModelType) -> Bool {
        guard let attributes = try? FileManager.default.attributesOfFileSystem(forPath: NSHomeDirectory()),
              let freeSpace = attributes[.systemFreeSize] as? Int64 else {
            return false
        }
        
        // Need at least 2x the model size (for download + extraction)
        return freeSpace > model.estimatedSize * 2
    }

    // MARK: - Resume data persistence (per model/file)

    private func resumeDataDirectory(for model: ModelType) -> URL {
        let modelPath = getModelPath(for: model)
        let resumeDir = modelPath.appendingPathComponent("resume", isDirectory: true)
        return resumeDir
    }

    private func resumeDataFileURL(for model: ModelType, fileName: String) -> URL {
        let sanitized = fileName.replacingOccurrences(of: "/", with: "_")
        return resumeDataDirectory(for: model).appendingPathComponent("\(sanitized).resume")
    }

    private func saveResumeDataToDisk(_ data: Data, for model: ModelType, fileName: String) throws {
        let dir = resumeDataDirectory(for: model)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = resumeDataFileURL(for: model, fileName: fileName)
        try data.write(to: url, options: .atomic)
    }

    private func loadResumeDataFromDisk(for model: ModelType, fileName: String) throws -> Data? {
        let url = resumeDataFileURL(for: model, fileName: fileName)
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        return try Data(contentsOf: url)
    }

    private func removeResumeDataFromDisk(for model: ModelType, fileName: String) throws {
        let url = resumeDataFileURL(for: model, fileName: fileName)
        if FileManager.default.fileExists(atPath: url.path) {
            try FileManager.default.removeItem(at: url)
        }
    }
    
    private func getModelSize(_ model: ModelType) -> Int64? {
        let modelPath = getModelPath(for: model)
        
        var totalSize: Int64 = 0
        
        guard let enumerator = FileManager.default.enumerator(at: modelPath, includingPropertiesForKeys: [.fileSizeKey], options: [.skipsHiddenFiles]) else {
            return nil
        }
        
        for case let fileURL as URL in enumerator {
            guard let attributes = try? fileURL.resourceValues(forKeys: [.fileSizeKey]),
                  let fileSize = attributes.fileSize else {
                continue
            }
            totalSize += Int64(fileSize)
        }
        
        return totalSize > 0 ? totalSize : nil
    }
    
    private func formatBytes(_ bytes: Int64) -> String {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        return formatter.string(fromByteCount: bytes)
    }
    
    /// Calculate SHA256 hash of a file
    private nonisolated static func calculateSHA256(for fileURL: URL) throws -> String {
        let bufferSize = 1024 * 1024 // 1 MB buffer
        
        guard let fileHandle = try? FileHandle(forReadingFrom: fileURL) else {
            throw NSError(domain: "ModelDownloader", code: -1, userInfo: [NSLocalizedDescriptionKey: L10n.string("model_downloader.error.unable_to_open_file")])
        }
        
        defer {
            try? fileHandle.close()
        }
        
        var hasher = SHA256()
        
        while autoreleasepool(invoking: {
            let data = fileHandle.readData(ofLength: bufferSize)
            if data.count > 0 {
                hasher.update(data: data)
                return true
            } else {
                return false
            }
        }) {}
        
        let digest = hasher.finalize()
        return digest.map { String(format: "%02x", $0) }.joined()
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
    private var observers: [Int: Completion] = [:]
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

    func observe(_ task: URLSessionDownloadTask, completion: @escaping Completion) {
        observers[task.taskIdentifier] = completion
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
