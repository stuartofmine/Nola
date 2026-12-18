// SPDX-License-Identifier: Apache-2.0
import Combine
import Foundation

/// Owns publication of the latest catalog request, including refreshes while a
/// previous source query is still awaiting I/O.
@MainActor
final class MacExtensionsCatalogLoader: ObservableObject {
    private struct CacheKey: Hashable {
        let includeHost: Bool
        let workspacePath: String
    }

    private struct CachedCatalog {
        let items: [MacExtensionItem]
        let hasRemovedBuiltInSkills: Bool
    }

    private static var sharedCache: [CacheKey: CachedCatalog] = [:]
    private static var lastSharedCatalog: CachedCatalog?

    @Published private(set) var items: [MacExtensionItem] = []
    @Published private(set) var isLoading = false
    @Published private(set) var isRefreshing = false
    @Published var errorMessage: String?
    @Published private(set) var hasRemovedBuiltInSkills = false
    private var generation = UUID()
    private let local: (URL?) async throws -> [MacExtensionItem]
    private let host: () async throws -> [MacExtensionItem]
    private let removedSkills: () throws -> Bool
    private let useSharedCache: Bool

    init(local: @escaping (URL?) async throws -> [MacExtensionItem],
         host: @escaping () async throws -> [MacExtensionItem],
         removedSkills: @escaping () throws -> Bool,
         useSharedCache: Bool = false,
         initialIncludeHost: Bool = false,
         initialWorkspaceURL: URL? = nil) {
        self.local = local
        self.host = host
        self.removedSkills = removedSkills
        self.useSharedCache = useSharedCache
        if useSharedCache {
            let key = Self.cacheKey(includeHost: initialIncludeHost, workspaceURL: initialWorkspaceURL)
            if let cached = Self.sharedCache[key] ?? Self.lastSharedCatalog {
                self.items = cached.items
                self.hasRemovedBuiltInSkills = cached.hasRemovedBuiltInSkills
            }
        }
    }

    private static func cacheKey(includeHost: Bool, workspaceURL: URL?) -> CacheKey {
        CacheKey(
            includeHost: includeHost,
            workspacePath: workspaceURL?.standardizedFileURL.path ?? ""
        )
    }

    func invalidate() {
        generation = UUID()
        isLoading = false
        isRefreshing = false
    }

    func load(includeHost: Bool, workspaceURL: URL?) async {
        let request = UUID()
        generation = request
        let key = Self.cacheKey(includeHost: includeHost, workspaceURL: workspaceURL)
        if useSharedCache, items.isEmpty, let cached = Self.sharedCache[key] ?? Self.lastSharedCatalog {
            items = cached.items
            hasRemovedBuiltInSkills = cached.hasRemovedBuiltInSkills
        }
        isRefreshing = true
        isLoading = items.isEmpty
        defer {
            if generation == request {
                isLoading = false
                isRefreshing = false
            }
        }
        do {
            var merged = try await local(workspaceURL)
            guard generation == request, !Task.isCancelled else { return }
            if includeHost { merged.append(contentsOf: try await host()) }
            guard generation == request, !Task.isCancelled else { return }
            let removed = try removedSkills()
            items = merged
            hasRemovedBuiltInSkills = removed
            errorMessage = nil
            if useSharedCache {
                let entry = CachedCatalog(items: merged, hasRemovedBuiltInSkills: removed)
                Self.sharedCache[key] = entry
                Self.lastSharedCatalog = entry
            }
        } catch {
            guard generation == request, !Task.isCancelled else { return }
            errorMessage = error.localizedDescription
        }
    }
}
