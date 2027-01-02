// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements DataManager logic in the iOS service layer.
// - Interfaces:
//   - DataManager
// - APIs:
//   - none
//
//
//  DataManager.swift
//  Nola
//
//  Data export and cleanup management.
//

import Foundation

/// Data management service for export and cleanup
public final class DataManager {
    private let logger: Logger
    private var applicationRuntime: IOSApplicationRuntime?
    
    public init(logger: Logger) { self.logger = logger }

    func attachCanonicalServices(
        applicationRuntime: IOSApplicationRuntime
    ) {
        self.applicationRuntime = applicationRuntime
    }
    
    // MARK: - Export Data
    
    nonisolated struct Export: Sendable {
        let data: Data
        let partial: Bool
    }

    @MainActor
    func prepareExport() async -> Export? {
        let runtime = applicationRuntime
        let logger = self.logger
        return await Task.detached(priority: .userInitiated) {
            Self.buildExportData(logger: logger, runtime: runtime)
        }.value
    }

    public func exportData() -> Data? {
        Self.buildExportData(logger: logger, runtime: applicationRuntime)?.data
    }

    private nonisolated static let exported = ["urlDataSources", "conversations", "memories", "skills", "mcpServers", "promptTemplates", "scheduledTasks", "scheduledTaskRuns"]

    private nonisolated static func buildExportData(
        logger: Logger, runtime: IOSApplicationRuntime?
    ) -> Export? {
        var issues: [String: String] = [:]
        var totals: [String: Int] = [:]
        var counts: [String: Int] = [:]
        logger.log(.info, "DataManager", NSLocalizedString("autogen.DataManager.b2556e9c", comment: "AUTOGEN"))
        
        var exportData: [String: Any] = [:]
        exportData["exportDate"] = ISO8601DateFormatter().string(from: Date())
        exportData["version"] = "1"
        
        // Export UserDefaults data (excluding sensitive keys)
        let defaults = UserDefaults.standard
        var settings: [String: Any] = [:]
        
        // App settings (only safe, serializable types)
        settings["lookAheadDays"] = defaults.integer(forKey: "lookAheadDays")
        settings["hasCompletedOnboarding"] = defaults.bool(forKey: "hasCompletedOnboarding")
        
        exportData["settings"] = settings
        
        // Export canonical data sources, conversations, memories, templates, skills, and MCP servers (excluding secrets)
        let iso = ISO8601DateFormatter()
        if let runtime {
            do {
                let canonicalSources = try runtime.listDataSources()
                exportData["urlDataSources"] = canonicalSources.map { source -> [String: Any] in
                    var dict: [String: Any] = [
                        "id": source.id,
                        "name": source.name,
                        "kind": source.kind.rawValue,
                        "url": source.configuration.location,
                        "accessPolicy": source.accessPolicy,
                        "enabled": source.defaultEnabled,
                        "lifecycle": source.lifecycle.rawValue,
                        "privacy": source.privacy
                    ]
                    if let lastReadMs = source.lastSuccessfulReadAtMs {
                        dict["lastFetchDate"] = iso.string(from: Date(timeIntervalSince1970: TimeInterval(lastReadMs) / 1000))
                    }
                    if let diagnostic = source.readState.diagnostic {
                        dict["lastError"] = diagnostic
                    }
                    return dict
                }
            } catch {
                issues["urlDataSources"] = "read_failed"
                logger.log(.warn, "DataManager", "Failed to export canonical data sources", metadata: ["error": error.localizedDescription])
            }

            do {
                let conversations = try runtime.listConversations()
                exportData["conversations"] = conversations.map { conv -> [String: Any] in
                    var dict: [String: Any] = [
                        "id": conv.id,
                        "title": conv.title,
                        "createdAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(conv.createdAtMs) / 1000)),
                        "updatedAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(conv.updatedAtMs) / 1000))
                    ]
                    let key = "messages/" + conv.id
                    var pages: [[[String: Any]]] = []
                    var count = 0
                    do {
                        try runtime.readConversationWindows(id: conv.id) { page in
                            guard let total = Int(exactly: page.totalMessageCount) else {
                                throw IOSApplicationRuntimeError.invalidResponse
                            }
                            totals[key] = total
                            let messages = page.projection.messages
                            pages.append(messages.map { message -> [String: Any] in
                                let text = message.parts.compactMap { part -> String? in
                                    switch part {
                                    case .text(let value): return value.isDisclosed ? value.markdown : nil
                                    case .uiAction(let value): return value.summary
                                    case .historical(_, _, let value): return value.timelineText
                                    default: return nil
                                    }
                                }.joined(separator: "\n\n")
                                let id = UUID(uuidString: message.messageID)
                                    ?? IOSCanonicalMessageIdentity.stableUUID(for: message.messageID)
                                return ["id": id.uuidString, "role": message.role.rawValue, "text": text,
                                        "createdAt": iso.string(from: Date(timeIntervalSince1970: Double(message.createdAtMs) / 1000))]
                            })
                            count += messages.count
                            return true
                        }
                        if count != totals[key] { issues[key] = "count_mismatch" }
                    } catch {
                        issues[key] = "read_failed_or_changed"
                    }
                    counts[key] = count
                    dict["messages"] = pages.reversed().flatMap { $0 }
                    return dict
                }
            } catch {
                issues["conversations"] = "read_failed"
                logger.log(.warn, "DataManager", "Failed to export canonical conversations", metadata: ["error": error.localizedDescription])
            }

            do {
                let memories = try runtime.listMemories(limit: Int.max).filter { $0.deletedAtMs == nil }
                exportData["memories"] = memories.map { item -> [String: Any] in
                    var dict: [String: Any] = [
                        "id": item.id,
                        "scope": item.record.scope,
                        "kind": item.record.kind,
                        "content": item.record.content,
                        "tags": item.record.tags,
                        "createdAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(item.createdAtMs) / 1000)),
                        "updatedAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(item.updatedAtMs) / 1000))
                    ]
                    if let summary = item.record.summary {
                        dict["summary"] = summary
                    }
                    return dict
                }
            } catch {
                issues["memories"] = "read_failed"
                logger.log(.warn, "DataManager", "Failed to export canonical memories", metadata: ["error": error.localizedDescription])
            }

            do {
                let skills = try runtime.listSkills().filter { $0.source == .user && $0.deletedAtMs == nil }
                exportData["skills"] = skills.map { skill -> [String: Any] in
                    [
                        "id": skill.id,
                        "displayName": skill.displayName,
                        "summary": skill.summary,
                        "category": skill.category,
                        "instructionsText": skill.instructionsText,
                        "enabled": skill.enabled,
                        "createdAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(skill.createdAtMs) / 1000)),
                        "updatedAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(skill.updatedAtMs) / 1000))
                    ]
                }
            } catch {
                issues["skills"] = "read_failed"
                logger.log(.warn, "DataManager", "Failed to export canonical skills", metadata: ["error": error.localizedDescription])
            }

            do {
                let servers = try runtime.listMCPServers().filter { $0.deletedAtMs == nil }
                exportData["mcpServers"] = servers.map { server -> [String: Any] in
                    [
                        "id": server.id,
                        "displayName": server.displayName,
                        "enabled": server.enabled,
                        "createdAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(server.createdAtMs) / 1000)),
                        "updatedAt": iso.string(from: Date(timeIntervalSince1970: TimeInterval(server.updatedAtMs) / 1000))
                    ]
                }
            } catch {
                issues["mcpServers"] = "read_failed"
                logger.log(.warn, "DataManager", "Failed to export canonical MCP servers", metadata: ["error": error.localizedDescription])
            }

            // Instructions that earlier versions kept as templates.
            do {
                let saved = try runtime.productSetting(key: "prompt.templates").map { try JSONSerialization.jsonObject(with: Data($0.valueJSON.utf8)) }
                if let templates = (saved as? [String: Any])?["customTemplates"] as? [[String: Any]], !templates.isEmpty { exportData["promptTemplates"] = templates }
            } catch { issues["promptTemplates"] = "read_failed" }

            do {
                exportData["scheduledTasks"] = try runtime.scheduledTasks().map { task -> [String: Any] in
                    var dict: [String: Any] = ["id": task.id, "name": task.name, "prompt": task.prompt, "enabled": task.enabled,
                                               "frequency": task.schedule.frequency, "schedule": task.scheduleText]
                    dict["sourceId"] = task.sourceID
                    dict["model"] = task.model
                    return dict
                }
            } catch { issues["scheduledTasks"] = "read_failed" }

            do {
                var runs: [[String: Any]] = [], cursor: AppleActivityCursor?
                repeat {
                    let page = try IOSWorkspaceReadFacts.activity(runtime: runtime, query: AppleActivityQuery(
                        source: "automation", needs_response: false, query: "", cursor: cursor, limit: 200))
                    runs += page.entries.map { ["id": $0.run_id, "task": $0.title, "status": $0.status, "summary": $0.summary, "endedAt": iso.string(from: $0.date)] }
                    cursor = page.next_cursor
                } while cursor != nil
                exportData["scheduledTaskRuns"] = runs
            } catch { issues["scheduledTaskRuns"] = "read_failed" }
        } else {
            for key in Self.exported { issues[key] = "unavailable" }
        }

        for key in Self.exported {
            let count = (exportData[key] as? [[String: Any]])?.count ?? 0
            counts[key] = count
            if issues[key] == nil { totals[key] = count }
        }
        exportData["exportReport"] = ["partial": !issues.isEmpty, "errors": issues,
                                      "totals": totals, "exported": counts] as [String: Any]

        // Export health data aggregation settings (note: raw HealthKit samples are not exported per privacy policy)
        // Only export user-configured health data settings and aggregation preferences
        var healthSettings: [String: Any] = [:]
        healthSettings["healthDataEnabled"] = defaults.bool(forKey: "healthDataEnabled")
        healthSettings["healthDataTypes"] = defaults.stringArray(forKey: "healthDataTypes") ?? []
        exportData["healthSettings"] = healthSettings
        
        // Note: Aggregated health metrics (steps, sleep, etc.) that were used for summaries
        // should be handled by the application's data retention policy and not exported
        // unless explicitly approved by the user. Reference: HealthKit Privacy Guidelines.
        
        do {
            // Try to serialize to catch any remaining issues
            let jsonData = try JSONSerialization.data(withJSONObject: exportData, options: [.prettyPrinted, .sortedKeys])
            logger.log(.info, "DataManager", NSLocalizedString("autogen.DataManager.76d44f70", comment: "AUTOGEN"), metadata: ["size": "\(jsonData.count) bytes"])
            return Export(data: jsonData, partial: !issues.isEmpty)
        } catch let error as NSError {
            logger.log(.error, "DataManager", NSLocalizedString("autogen.DataManager.c2dd674e", comment: "AUTOGEN"), metadata: [
                "error": error.localizedDescription,
                "domain": error.domain,
                "code": "\(error.code)"
            ])
            
            // Try to identify problematic keys
            for (key, value) in exportData {
                if JSONSerialization.isValidJSONObject([key: value]) {
                    logger.log(.debug, "DataManager", NSLocalizedString("autogen.DataManager.138108a7", comment: "AUTOGEN"), metadata: ["key": key])
                } else {
                    logger.log(.error, "DataManager", NSLocalizedString("autogen.DataManager.8018989a", comment: "AUTOGEN"), metadata: [
                        "key": key,
                        "type": "\(type(of: value))"
                    ])
                }
            }
            
            return nil
        }
    }
    
    // MARK: - Clear Data
    
    /// Clear all user data and reset to factory settings off the main actor.
    @MainActor
    public func clearAllDataAsync() async {
        let logger = self.logger
        await Task.detached(priority: .userInitiated) {
            Self.performClearAllData(logger: logger)
        }.value
    }

    private nonisolated static func performClearAllData(logger: Logger) {
        logger.log(.warn, "DataManager", NSLocalizedString("autogen.DataManager.640e954b", comment: "AUTOGEN"))
        
        let defaults = UserDefaults.standard
        
        // List of keys to clear (keep hasCompletedOnboarding intact so Settings stays mounted
        // while async local-data teardown completes and surfaces its result banner).
        let keysToRemove = [
            // App settings
            "lookAheadDays",
            
            // Advanced features
            "urlDataSources",
            
            // Logger
            "logger.minLevel",
            "logger.entries"
        ]
        
        for key in keysToRemove {
            defaults.removeObject(forKey: key)
        }
        
        // Clear Keychain (API credentials)
        clearKeychain(logger: logger)
        _ = IOSPairedHostRoster.clearAll()

        // Earlier versions kept results of tasks in files of their own.
        try? FileManager.default.removeItem(at: .applicationSupportDirectory.appending(path: "NolaStorage"))

        if let attachmentsDir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)
            .first?.appendingPathComponent("ChatAttachments", isDirectory: true),
           FileManager.default.fileExists(atPath: attachmentsDir.path) {
            try? FileManager.default.removeItem(at: attachmentsDir)
        }
        
        // Reset Core Data (if needed in future)
        // clearCoreData()
        
        logger.log(.info, "DataManager", NSLocalizedString("autogen.DataManager.f56bfab6", comment: "AUTOGEN"))
    }
    

    public nonisolated static func computeDataSize(databaseURL dbURL: URL) -> String {
        let fm = FileManager.default
        var totalSize: Int64 = 0

        let databaseFiles = [
            dbURL,
            URL(fileURLWithPath: dbURL.path + "-wal"),
            URL(fileURLWithPath: dbURL.path + "-shm")
        ]
        for fileURL in databaseFiles {
            totalSize += Self.fileSize(at: fileURL, fileManager: fm)
        }

        var directories: [URL] = []
        if let docs = fm.urls(for: .documentDirectory, in: .userDomainMask).first {
            directories.append(docs.appendingPathComponent("ChatAttachments", isDirectory: true))
            directories.append(docs.appendingPathComponent("NolaStorage", isDirectory: true))
        }
        if let appSupport = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            directories.append(appSupport.appendingPathComponent("NolaStorage", isDirectory: true))
        }
        if let caches = fm.urls(for: .cachesDirectory, in: .userDomainMask).first {
            directories.append(caches.appendingPathComponent("models", isDirectory: true))
        }

        for dir in directories {
            totalSize += Self.directorySize(at: dir, fileManager: fm)
        }

        let formatter = ByteCountFormatter()
        formatter.allowedUnits = [.useKB, .useMB, .useGB]
        formatter.countStyle = .file
        return formatter.string(fromByteCount: totalSize)
    }

    private nonisolated static func fileSize(at url: URL, fileManager: FileManager) -> Int64 {
        guard fileManager.fileExists(atPath: url.path),
              let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileAllocatedSizeKey, .fileSizeKey]),
              values.isRegularFile == true else {
            return 0
        }
        return Int64(values.fileAllocatedSize ?? values.fileSize ?? 0)
    }

    private nonisolated static func directorySize(at url: URL, fileManager: FileManager) -> Int64 {
        guard fileManager.fileExists(atPath: url.path),
              let enumerator = fileManager.enumerator(
                  at: url,
                  includingPropertiesForKeys: [.isRegularFileKey, .fileAllocatedSizeKey, .fileSizeKey],
                  options: [.skipsHiddenFiles]
              ) else {
            return 0
        }
        var total: Int64 = 0
        for case let fileURL as URL in enumerator {
            guard let values = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .fileAllocatedSizeKey, .fileSizeKey]),
                  values.isRegularFile == true else {
                continue
            }
            total += Int64(values.fileAllocatedSize ?? values.fileSize ?? 0)
        }
        return total
    }
    
    // MARK: - HealthKit Export (Optional)
    
    
    // MARK: - Private Helpers
    
    private nonisolated static func clearKeychain(logger: Logger) {
        let keychainServices = [
            "nola.llm",
            "com.nola.llm",
            "nola.cloud-model",
            ModelSelectionManager.webHostTokenService,
            ModelSelectionManager.pairedWebHostIdentityService,
            "com.nola.datasource.imap",
            "nola.bing"
        ]

        for service in keychainServices {
            let query: [String: Any] = [
                kSecClass as String: kSecClassGenericPassword,
                kSecAttrService as String: service
            ]
            SecItemDelete(query as CFDictionary)
        }

        ModelSelectionManager.clearSessionCredentials()
        logger.log(.debug, "DataManager", NSLocalizedString("autogen.DataManager.19498a0c", comment: "AUTOGEN"))
    }
}
