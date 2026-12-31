// SPDX-License-Identifier: AGPL-3.0-only
import Combine
import Foundation

/// Owns publication of the latest catalog request, including refreshes while a
/// previous source query is still awaiting I/O.
@MainActor
final class MacExtensionsCatalogLoader: ObservableObject {
    private struct CacheKey: Hashable {
        let kinds: Set<MacExtensionItem.Kind>
        let workspacePath: String
    }

    private struct CachedCatalog {
        let items: [MacExtensionItem]
        let hasRemovedBuiltInSkills: Bool
    }

    private static var sharedCache: [CacheKey: CachedCatalog] = [:]
    private let kinds: Set<MacExtensionItem.Kind>

    @Published private(set) var items: [MacExtensionItem] = []
    @Published private(set) var isLoading = false
    @Published private(set) var isRefreshing = false
    @Published private(set) var hostConfigured: Bool?
    @Published var errorMessage: String?
    @Published private(set) var hasRemovedBuiltInSkills = false
    private var generation = UUID()
    private let local: (URL?) async throws -> [MacExtensionItem]
    private let host: (Bool) async throws -> [MacExtensionItem]?
    private let removedSkills: @Sendable () throws -> Bool
    private let useSharedCache: Bool
    private var localKey: CacheKey?

    init(local: @escaping (URL?) async throws -> [MacExtensionItem],
         host: @escaping (Bool) async throws -> [MacExtensionItem]?,
         removedSkills: @escaping @Sendable () throws -> Bool,
         kinds: Set<MacExtensionItem.Kind> = Set(MacExtensionItem.Kind.allCases),
         useSharedCache: Bool = false,
         initialIncludeLocal: Bool = true,
         initialWorkspaceURL: URL? = nil) {
        self.kinds = kinds
        self.local = local
        self.host = host
        self.removedSkills = removedSkills
        self.useSharedCache = useSharedCache
        self.isLoading = true
        if useSharedCache && initialIncludeLocal {
            let key = Self.cacheKey(kinds: kinds, workspaceURL: initialWorkspaceURL)
            if let cached = Self.sharedCache[key] {
                self.localKey = key
                self.isLoading = false
                self.items = cached.items
                self.hasRemovedBuiltInSkills = cached.hasRemovedBuiltInSkills
            }
        }
    }

    private static func cacheKey(kinds: Set<MacExtensionItem.Kind>, workspaceURL: URL?) -> CacheKey {
        CacheKey(
            kinds: kinds,
            workspacePath: workspaceURL?.standardizedFileURL.path ?? ""
        )
    }

    func invalidate() {
        generation = UUID()
        isLoading = false
        isRefreshing = false
    }

    static func invalidateSharedCache() {
        sharedCache.removeAll()
    }

    func load(includeLocal: Bool, includeHost: Bool, workspaceURL: URL?, retry: Bool = false) async {
        let request = UUID()
        generation = request
        let key = Self.cacheKey(kinds: kinds, workspaceURL: workspaceURL)
        // The remote origin can change independently of the workspace. Never
        // share or replay a previous host's catalog under another connection.
        if !includeLocal || localKey != key {
            let cached = includeLocal && useSharedCache ? Self.sharedCache[key] : nil
            items = cached?.items ?? []
            hasRemovedBuiltInSkills = cached?.hasRemovedBuiltInSkills ?? false
            localKey = cached == nil ? nil : key
        } else if items.contains(where: { $0.source == .connectedHost }) {
            items.removeAll { $0.source == .connectedHost }
        }
        hostConfigured = nil
        isRefreshing = true
        isLoading = items.isEmpty && (localKey == nil || includeHost)
        defer {
            if generation == request {
                isLoading = false
                isRefreshing = false
            }
        }
        var failures: [String] = []
        let hostTask: Task<Result<[MacExtensionItem]?, Error>, Never>? = includeHost ? Task {
            do { return .success(try await self.host(retry)) } catch { return .failure(error) }
        } : nil
        defer { hostTask?.cancel() }
        if includeLocal {
            do {
                let localFetch = self.local
                let removedFetch = self.removedSkills
                let wantsRemoved = kinds.contains(.skill)
                async let localItemsTask = localFetch(workspaceURL)
                async let removedTask: Bool = wantsRemoved
                    ? Task.detached(priority: .userInitiated, operation: removedFetch).value : false
                let localItems = try await localItemsTask
                guard generation == request, !Task.isCancelled else { return }
                if items != localItems { items = localItems }
                if !localItems.isEmpty || !includeHost { isLoading = false }
                let removed = try await removedTask
                guard generation == request, !Task.isCancelled else { return }
                localKey = key
                hasRemovedBuiltInSkills = removed
                if useSharedCache {
                    if Self.sharedCache.count >= 12, Self.sharedCache[key] == nil, let old = Self.sharedCache.keys.first {
                        Self.sharedCache.removeValue(forKey: old)
                    }
                    Self.sharedCache[key] = CachedCatalog(items: localItems, hasRemovedBuiltInSkills: removed)
                }
            } catch {
                guard generation == request, !Task.isCancelled else { return }
                failures.append(error.localizedDescription)
            }
        }
        if let hostTask {
            switch await hostTask.value {
            case .success(let remote):
                guard generation == request, !Task.isCancelled else { return }
                hostConfigured = remote != nil
                if let remote { items.append(contentsOf: remote.filter { kinds.contains($0.kind) }) }
            case .failure(let error):
                guard generation == request, !Task.isCancelled else { return }
                failures.append(macRemoteHostUserFacingError(error))
            }
        }
        errorMessage = failures.isEmpty ? nil : failures.joined(separator: "\n")
    }
}
