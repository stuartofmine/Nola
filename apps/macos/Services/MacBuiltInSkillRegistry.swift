// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Registers Mac-only built-in Skills and exposes them to the local Agent Host safely.

import Foundation

nonisolated enum MacSkillFunctionalCategory: String, CaseIterable, Sendable {
    case documents
    case dataAnalysis = "data-analysis"
    case designPresentations = "design-presentations"
    case communication
    case planningAutomation = "planning-automation"
    case knowledgeResearch = "knowledge-research"
    case workspace, custom

    var localizedTitle: String {
        switch self {
        case .documents: String(localized: "Documents")
        case .dataAnalysis: String(localized: "Data & Analysis")
        case .designPresentations: String(localized: "Design & Presentations")
        case .communication: String(localized: "Communication")
        case .planningAutomation: String(localized: "Planning & Automation")
        case .knowledgeResearch: String(localized: "Knowledge & Research")
        case .workspace: String(localized: "Workspace")
        case .custom: String(localized: "Custom Skills")
        }
    }

    var symbol: String {
        switch self {
        case .documents: "doc.text"
        case .dataAnalysis: "chart.xyaxis.line"
        case .designPresentations: "paintbrush"
        case .communication: "bubble.left.and.bubble.right"
        case .planningAutomation: "calendar.badge.clock"
        case .knowledgeResearch: "books.vertical"
        case .workspace: "folder"
        case .custom: "shippingbox"
        }
    }
}

nonisolated enum MacBuiltInSkillID: String, CaseIterable, Codable, Sendable {
    case word = "word-document-authoring"
    case excel = "excel-workbook-authoring"
    case powerpoint = "powerpoint-presentation-authoring"
    case pdf = "work-with-pdf"
    case figma = "collaborate-in-figma"
    case dataAnalysis = "analyze-data"
    case deepResearch = "conduct-deep-research"
    case documentReview = "review-documents"
    case imageOCR = "extract-image-text"
    case meetings = "assist-meetings"
    case scheduleTasks = "plan-schedule-tasks"
    case knowledgeMemory = "curate-knowledge-memory"
    case fileOrganization = "organize-files"
    case automations = "design-automations"
    case email = "assist-email"
    case academicReader = "nature-reader"
    case scientificWriting = "nature-writing"
    case academicPolishing = "nature-polishing"
    case manuscriptReviewer = "nature-reviewer"
    case reviewerResponse = "nature-response"
    case statisticsAudit = "nature-statistics"
    case referenceVerifier = "nature-ref-verifier"
    case paperToPresentation = "nature-paper2ppt"
    case implementCode = "implement-code"
    case reviewCode = "review-code"
    case testSoftware = "test-software"
    case createVisualArt = "create-visual-art"
    case openSourceModel = "install-open-source-model"

    var resourceDirectory: String {
        switch self {
        case .word: "word"
        case .excel: "excel"
        case .powerpoint: "powerpoint"
        default: rawValue
        }
    }

    var localizedTitle: String {
        switch self {
        case .word: String(localized: "Create Word Document")
        case .excel: String(localized: "Create Excel Workbook")
        case .powerpoint: String(localized: "Create PowerPoint Presentation")
        case .pdf: String(localized: "Work with PDF")
        case .figma: String(localized: "Collaborate in Figma")
        case .dataAnalysis: String(localized: "Analyze Data")
        case .deepResearch: String(localized: "Conduct Deep Research")
        case .documentReview: String(localized: "Review Documents")
        case .imageOCR: String(localized: "Extract Text from Images")
        case .meetings: String(localized: "Assist with Meetings")
        case .scheduleTasks: String(localized: "Plan Schedule and Tasks")
        case .knowledgeMemory: String(localized: "Curate Knowledge and Memory")
        case .fileOrganization: String(localized: "Organize Files")
        case .automations: String(localized: "Design Automations")
        case .email: String(localized: "Assist with Email")
        case .academicReader: String(localized: "Read Scientific Papers")
        case .scientificWriting: String(localized: "Write Scientific Manuscripts")
        case .academicPolishing: String(localized: "Polish Academic Writing")
        case .manuscriptReviewer: String(localized: "Review Scientific Manuscripts")
        case .reviewerResponse: String(localized: "Respond to Peer Review")
        case .statisticsAudit: String(localized: "Audit Statistical Reporting")
        case .referenceVerifier: String(localized: "Verify Academic References")
        case .paperToPresentation: String(localized: "Turn Papers into Presentations")
        case .implementCode: String(localized: "Implement code")
        case .reviewCode: String(localized: "Review code")
        case .testSoftware: String(localized: "Test software")
        case .createVisualArt: String(localized: "Create visual art")
        case .openSourceModel: String(localized: "Install Open-Source Model")
        }
    }

    var localizedSummary: String {
        switch self {
        case .word: String(localized: "Create polished, editable Word documents with structured headings, tables, and verified output.")
        case .excel: String(localized: "Build editable Excel workbooks with formulas, formatting, charts, and validation.")
        case .powerpoint: String(localized: "Design editable PowerPoint presentations with clear narrative, consistent layouts, and verified output.")
        case .pdf: String(localized: "Read, transform, OCR, redact, and validate PDF files without compromising the original.")
        case .figma: String(localized: "Inspect and improve Figma designs while preserving components, variables, and layout behavior.")
        case .dataAnalysis: String(localized: "Clean, analyze, visualize, and explain datasets with reproducible methods and validation.")
        case .deepResearch: String(localized: "Research complex questions with current primary sources, cross-checking, and precise citations.")
        case .documentReview: String(localized: "Review and compare important documents with traceable findings, risks, and revisions.")
        case .imageOCR: String(localized: "Extract and verify structured text, tables, and fields from images and scans.")
        case .meetings: String(localized: "Turn meeting material into reliable summaries, decisions, actions, and follow-ups.")
        case .scheduleTasks: String(localized: "Build conflict-aware plans and safely manage authorized calendars, tasks, and reminders.")
        case .knowledgeMemory: String(localized: "Curate durable personal knowledge with consent, provenance, correction, and expiry controls.")
        case .fileOrganization: String(localized: "Classify and organize workspace files through reversible plans and verified operations.")
        case .automations: String(localized: "Design observable, permission-aware automations with safe testing and failure handling.")
        case .email: String(localized: "Summarize threads and prepare grounded email drafts, sending only after confirmation.")
        case .academicReader: String(localized: "Read complete scientific papers with bilingual, figure-aware, source-grounded output.")
        case .scientificWriting: String(localized: "Plan and draft evidence-bounded scientific manuscripts and submission materials.")
        case .academicPolishing: String(localized: "Polish academic prose without changing claims, evidence strength, or author intent.")
        case .manuscriptReviewer: String(localized: "Run a traceable pre-submission review across novelty, rigor, evidence, and readability.")
        case .reviewerResponse: String(localized: "Build point-by-point reviewer responses with action tracking and evidence boundaries.")
        case .statisticsAudit: String(localized: "Audit statistical design and reporting for transparent, reproducible manuscript claims.")
        case .referenceVerifier: String(localized: "Cross-check academic references and report field-level conflicts without inventing metadata.")
        case .paperToPresentation: String(localized: "Transform papers into editable, evidence-linked presentations with slide-level QA.")
        case .implementCode, .reviewCode, .testSoftware, .createVisualArt: localizedTitle
        case .openSourceModel: String(localized: "Find a hardware-compatible model variant, then download, configure, and validate it safely.")
        }
    }

    var routingDescription: String {
        switch self {
        case .word: "Create or edit Word documents (`.docx`)"
        case .excel: "Create or edit Excel workbooks (`.xlsx`)"
        case .powerpoint: "Create or edit PowerPoint presentations (`.pptx`)"
        case .pdf: "Read, create, transform, OCR, redact, or validate PDF files"
        case .figma: "Inspect, audit, prototype, or edit Figma designs and design systems"
        case .dataAnalysis: "Clean, analyze, visualize, or explain structured datasets"
        case .deepResearch: "Conduct current, cited, cross-source web or academic research"
        case .documentReview: "Review, compare, critique, or redline important documents"
        case .imageOCR: "Extract structured text, tables, or fields from images and scans"
        case .meetings: "Prepare meetings or turn meeting material into decisions and actions"
        case .scheduleTasks: "Plan or change calendars, tasks, reminders, and focus time"
        case .knowledgeMemory: "Store, merge, correct, retrieve, or forget durable personal knowledge"
        case .fileOrganization: "Classify, rename, move, deduplicate, or archive workspace files"
        case .automations: "Design, test, enable, or explain scheduled and event-driven automations"
        case .email: "Search, summarize, draft, reply to, or send authorized email"
        case .academicReader: "Read or translate complete scientific papers with figures and source anchors"
        case .scientificWriting: "Plan, draft, or restructure scientific manuscripts and submission materials"
        case .academicPolishing: "Polish or translate academic prose without overstating the evidence"
        case .manuscriptReviewer: "Simulate a rigorous, traceable pre-submission scientific review"
        case .reviewerResponse: "Draft or audit point-by-point reviewer and editor responses"
        case .statisticsAudit: "Audit manuscript statistics, reporting, sample units, and uncertainty"
        case .referenceVerifier: "Verify academic references, DOI metadata, and citation consistency"
        case .paperToPresentation: "Turn a scientific paper into an editable, source-grounded presentation"
        case .implementCode: "Inspect repository guidance, implement focused code changes and verify behavior with actual tools"
        case .reviewCode: "Review code changes for correctness, compatibility, security and missing regression coverage"
        case .testSoftware: "Design and execute meaningful software tests, diagnose failures and verify fixes"
        case .createVisualArt: "Plan and create requested visual art using available image or vector tools, then inspect the result"
        case .openSourceModel: "Find, download, configure, and validate a hardware-compatible open-source model variant"
        }
    }

    var usesSharedResearchReferences: Bool {
        switch self {
        case .academicReader, .scientificWriting, .academicPolishing, .manuscriptReviewer,
             .reviewerResponse, .statisticsAudit, .referenceVerifier, .paperToPresentation: true
        default: false
        }
    }

    var functionalCategory: MacSkillFunctionalCategory {
        switch self {
        case .word, .pdf, .documentReview, .imageOCR: .documents
        case .excel, .dataAnalysis, .statisticsAudit: .dataAnalysis
        case .powerpoint, .figma, .paperToPresentation, .createVisualArt: .designPresentations
        case .email, .meetings: .communication
        case .scheduleTasks, .automations: .planningAutomation
        case .fileOrganization, .openSourceModel, .implementCode, .reviewCode, .testSoftware: .workspace
        case .deepResearch, .knowledgeMemory, .academicReader, .scientificWriting,
             .academicPolishing, .manuscriptReviewer, .reviewerResponse, .referenceVerifier: .knowledgeResearch
        }
    }
}

nonisolated struct MacBuiltInSkillDescriptor: Identifiable, Hashable, Sendable {
    let id: MacBuiltInSkillID
    let title: String
    let summary: String
    let instructionURL: URL
}

nonisolated enum MacBuiltInSkillRegistry {
    private static let managedStart = "<!-- NOLA_MAC_BUILTIN_SKILLS_START -->"
    private static let managedEnd = "<!-- NOLA_MAC_BUILTIN_SKILLS_END -->"
    private struct HiddenSkillSetting: Codable { let schemaVersion: Int; let ids: [String] }
    private static let installationLock = NSLock()

    static var builtInSkillOverridesRootURL: URL {
        MacAppEnvironment.shared.configDirectory.appendingPathComponent("built-in-skill-overrides", isDirectory: true)
    }

    static var builtInSkillsCacheRootURL: URL {
        MacAppEnvironment.shared.configDirectory.appendingPathComponent("BuiltInSkillsCache", isDirectory: true)
    }

    static var resourceRootURL: URL? {
        if let bundled = Bundle.main.url(forResource: "NolaBuiltInSkills", withExtension: "bundle") { return bundled }
        let devBundle = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Resources", isDirectory: true)
            .appendingPathComponent("NolaBuiltInSkills.bundle", isDirectory: true)
        return FileManager.default.fileExists(atPath: devBundle.path) ? devBundle : nil
    }

    static var descriptors: [MacBuiltInSkillDescriptor] { descriptors(overridesRootURL: builtInSkillOverridesRootURL) }

    private static func skillFileURL(in root: URL, for id: MacBuiltInSkillID) -> URL {
        root.appendingPathComponent(id.resourceDirectory, isDirectory: true).appendingPathComponent("SKILL.md", isDirectory: false)
    }

    static func descriptors(
        overridesRootURL: URL,
        resourceRootURL: URL? = MacBuiltInSkillRegistry.resourceRootURL
    ) -> [MacBuiltInSkillDescriptor] {
        guard let root = resourceRootURL else { return [] }
        return MacBuiltInSkillID.allCases.compactMap { id in
            let bundledURL = skillFileURL(in: root, for: id)
            guard FileManager.default.fileExists(atPath: bundledURL.path) else { return nil }
            let overrideURL = skillFileURL(in: overridesRootURL, for: id)
            let url = FileManager.default.fileExists(atPath: overrideURL.path) ? overrideURL : bundledURL
            return MacBuiltInSkillDescriptor(id: id, title: id.localizedTitle, summary: id.localizedSummary, instructionURL: url)
        }
    }

    static func instructionURL(for id: MacBuiltInSkillID, overridesRootURL: URL = builtInSkillOverridesRootURL) -> URL? {
        descriptors(overridesRootURL: overridesRootURL).first(where: { $0.id == id })?.instructionURL
    }

    static func hasOverride(
        for id: MacBuiltInSkillID,
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: (any MacSkillCatalogApplicationClient)? = nil
    ) -> Bool {
        if FileManager.default.fileExists(atPath: skillFileURL(in: overridesRootURL, for: id).path) { return true }
        let activeStore = store ?? (overridesRootURL == builtInSkillOverridesRootURL ? MacApplicationPort.shared : nil)
        guard let activeStore, let record = try? activeStore.skillEditor(id.rawValue)?.record else { return false }
        if record.instructionsRef.hasPrefix("file://\(overridesRootURL.standardizedFileURL.path)") { return true }
        if let root = resourceRootURL,
           let bundledText = try? String(contentsOf: skillFileURL(in: root, for: id), encoding: .utf8),
           record.instructionsText != bundledText { return true }
        return false
    }

    private static func stageBundledCompanionResources(
        for id: MacBuiltInSkillID, into directory: URL,
        resourceRootURL: URL? = MacBuiltInSkillRegistry.resourceRootURL
    ) throws {
        guard let bundledDir = resourceRootURL?.appendingPathComponent(id.resourceDirectory, isDirectory: true),
              FileManager.default.fileExists(atPath: bundledDir.path) else { return }
        let fm = FileManager.default
        let companions = try fm.contentsOfDirectory(at: bundledDir, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])
            .filter { $0.lastPathComponent != "SKILL.md" }
        for sourceURL in companions {
            let destURL = directory.appendingPathComponent(sourceURL.lastPathComponent, isDirectory: sourceURL.hasDirectoryPath)
            if fm.fileExists(atPath: destURL.path) { try fm.removeItem(at: destURL) }
            try fm.copyItem(at: sourceURL, to: destURL)
        }
    }

    @discardableResult
    static func saveOverride(
        _ content: String, for id: MacBuiltInSkillID,
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared
    ) throws -> URL {
        let dir = overridesRootURL.appendingPathComponent(id.resourceDirectory, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try stageBundledCompanionResources(for: id, into: dir)
        let url = dir.appendingPathComponent("SKILL.md", isDirectory: false)
        try content.write(to: url, atomically: true, encoding: .utf8)
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        try? synchronizeCatalog(overridesRootURL: overridesRootURL, store: store)
        return url
    }

    static func resetOverride(
        for id: MacBuiltInSkillID,
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: (any MacSkillCatalogApplicationClient)? = nil
    ) throws {
        let dir = overridesRootURL.appendingPathComponent(id.resourceDirectory, isDirectory: true)
        if FileManager.default.fileExists(atPath: dir.path) { try FileManager.default.removeItem(at: dir) }
        if let activeStore = store ?? (overridesRootURL == builtInSkillOverridesRootURL ? MacApplicationPort.shared : nil) {
            try? synchronizeCatalog(overridesRootURL: overridesRootURL, store: activeStore)
        }
    }

    static func synchronizeCatalog(
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared,
        resourceRootURL: URL? = MacBuiltInSkillRegistry.resourceRootURL
    ) throws {
        _ = try canonicalRecords(overridesRootURL: overridesRootURL, store: store, resourceRootURL: resourceRootURL)
    }

    static func materializedInstructionURL(
        for id: MacBuiltInSkillID, record: AppleCanonicalSkill,
        cacheRootURL: URL = builtInSkillsCacheRootURL,
        resourceRootURL: URL? = MacBuiltInSkillRegistry.resourceRootURL
    ) throws -> URL {
        if let url = URL(string: record.instructionsRef), url.isFileURL { return url }
        guard let url = URL(string: record.instructionsRef), url.scheme == "nola" else {
            throw CocoaError(.fileReadUnsupportedScheme)
        }
        let dir = cacheRootURL.appendingPathComponent(id.rawValue, isDirectory: true)
        let fileURL = dir.appendingPathComponent("SKILL.md", isDirectory: false)
        let data = Data(record.instructionsText.utf8)
        if let existing = try? Data(contentsOf: fileURL), existing == data {
            return fileURL
        }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try stageBundledCompanionResources(for: id, into: dir, resourceRootURL: resourceRootURL)
        try data.write(to: fileURL, options: .atomic)
        return fileURL
    }

    static func extensionItems(
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared,
        skills: [AppleCanonicalSkill]? = nil
    ) throws -> [MacExtensionItem] {
        let catalog = try skills ?? store.listSkills()
        let records = Dictionary(uniqueKeysWithValues: catalog.filter { $0.source == .builtIn }.map { ($0.id, $0) })
        let removed = try hiddenSkillIDs(store: store)
        return try MacBuiltInSkillID.allCases.compactMap { id in
            guard !removed.contains(id), let record = records[id.rawValue] else { return nil }
            let url = try materializedInstructionURL(for: id, record: record)
            return MacExtensionItem(
                id: "builtin-skill:\(id.rawValue)", kind: .skill, source: .builtIn,
                title: id.localizedTitle, detail: id.localizedSummary, path: url.path, isEnabled: record.enabled
            )
        }
    }

    static func skillID(forExtensionItemID itemID: String) -> MacBuiltInSkillID? {
        let prefix = "builtin-skill:"
        guard itemID.hasPrefix(prefix) else { return nil }
        return MacBuiltInSkillID(rawValue: String(itemID.dropFirst(prefix.count)))
    }

    static func setEnabled(
        _ enabled: Bool, for id: MacBuiltInSkillID,
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared
    ) throws {
        _ = try canonicalRecords(overridesRootURL: overridesRootURL, store: store)
        guard let expected = try store.skillEditor(id.rawValue) else { throw CocoaError(.fileReadNoSuchFile) }
        _ = try store.setSkillEnabled(expected, enabled: enabled, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
    }

    static func remove(
        _ id: MacBuiltInSkillID,
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared
    ) throws {
        _ = try canonicalRecords(overridesRootURL: overridesRootURL, store: store)
        guard let expected = try store.skillEditor(id.rawValue) else { throw CocoaError(.fileReadNoSuchFile) }
        let visibility = try store.productSetting(key: MacProductSettingKeys.hiddenBuiltInSkills)
        _ = try store.removeBuiltInSkill(expected, visibilityRevision: visibility?.revision, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
    }

    static func restoreBuiltInSkills(
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared
    ) throws {
        for id in MacBuiltInSkillID.allCases {
            let dir = overridesRootURL.appendingPathComponent(id.resourceDirectory, isDirectory: true)
            if FileManager.default.fileExists(atPath: dir.path) { try FileManager.default.removeItem(at: dir) }
        }
        let records = try canonicalRecords(overridesRootURL: overridesRootURL, store: store)
        let visibility = try store.productSetting(key: MacProductSettingKeys.hiddenBuiltInSkills)
        let snapshots = try records.keys.sorted().map { id in
            guard let expected = try store.skillEditor(id) else { throw CocoaError(.fileReadNoSuchFile) }
            return expected
        }
        _ = try store.restoreBuiltInSkills(snapshots, visibilityRevision: visibility?.revision, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
    }

    static func hasRemovedSkills(store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared) throws -> Bool {
        try !hiddenSkillIDs(store: store).isEmpty
    }

    static func activeDescriptors(
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared,
        skills: [AppleCanonicalSkill]? = nil
    ) throws -> [MacBuiltInSkillDescriptor] {
        try extensionItems(store: store, skills: skills).compactMap { item in
            guard item.isEnabled, let id = skillID(forExtensionItemID: item.id), let path = item.path else { return nil }
            return MacBuiltInSkillDescriptor(id: id, title: item.title, summary: item.detail, instructionURL: URL(fileURLWithPath: path))
        }
    }

    static func allowedDirectoryArguments(projectURL: URL, store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared) throws -> [String] {
        allowedDirectoryArguments(projectURL: projectURL, activeSkills: try activeDescriptors(store: store))
    }

    static func allowedDirectoryArguments(projectURL: URL, activeSkills: [MacBuiltInSkillDescriptor]) -> [String] {
        var dirs = [projectURL.standardizedFileURL] + activeSkills.map { $0.instructionURL.deletingLastPathComponent().standardizedFileURL }
        if activeSkills.contains(where: { $0.id.usesSharedResearchReferences }), let root = resourceRootURL {
            dirs.append(root.appendingPathComponent("nature-shared", isDirectory: true).standardizedFileURL)
        }
        var seen = Set<String>()
        return dirs.filter { seen.insert($0.path).inserted }.flatMap { ["--allow-dir", $0.path] }
    }

    static func skillDirectoryArguments(store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared) throws -> [String] {
        skillDirectoryArguments(activeSkills: try activeDescriptors(store: store))
    }

    static func skillDirectoryArguments(activeSkills: [MacBuiltInSkillDescriptor]) -> [String] {
        var seen = Set<String>()
        let dirs = activeSkills.map { $0.instructionURL.deletingLastPathComponent().standardizedFileURL }.filter { seen.insert($0.path).inserted }
        return dirs.isEmpty ? ["--no-skills"] : dirs.flatMap { ["--skill-dir", $0.path] }
    }

    static func installTrustedRouter() throws {
        try installTrustedRouter(configurationDirectory: MacAppEnvironment.shared.configDirectory, activeSkills: try activeDescriptors())
    }

    static func installTrustedRouter(configurationDirectory: URL, activeSkills _: [MacBuiltInSkillDescriptor]) throws {
        guard resourceRootURL != nil else { return }
        installationLock.lock(); defer { installationLock.unlock() }
        try FileManager.default.createDirectory(at: configurationDirectory, withIntermediateDirectories: true)
        let targetURL = configurationDirectory.appendingPathComponent("AGENTS.md")
        let existing = (try? String(contentsOf: targetURL, encoding: .utf8)) ?? ""
        let updated = removingManagedBlock(from: existing)
        guard updated != existing else { return }
        if updated.isEmpty { try FileManager.default.removeItem(at: targetURL) }
        else { try updated.write(to: targetURL, atomically: true, encoding: .utf8) }
    }

    private static func canonicalRecords(
        overridesRootURL: URL = builtInSkillOverridesRootURL,
        store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared,
        resourceRootURL: URL? = MacBuiltInSkillRegistry.resourceRootURL
    ) throws -> [String: AppleCanonicalSkill] {
        _ = try hiddenSkillIDs(store: store)
        let packages = descriptors(overridesRootURL: overridesRootURL, resourceRootURL: resourceRootURL)
        let present = Set(packages.map(\.id))
        let missing = MacBuiltInSkillID.allCases.filter { !present.contains($0) }
        guard missing.isEmpty else {
            throw CocoaError(.fileReadNoSuchFile, userInfo: [
                NSFilePathErrorKey: missing.map { "\(resourceRootURL?.path ?? "NolaBuiltInSkills.bundle")/\($0.resourceDirectory)/SKILL.md" }.joined(separator: "\n")
            ])
        }
        let storedBuiltIns = try store.listSkills().filter { $0.source == .builtIn }
        let storedByID = Dictionary(uniqueKeysWithValues: storedBuiltIns.map { ($0.id, $0) })
        let updates: [MacCanonicalSkillInput] = try packages.map { descriptor in
            guard let text = String(data: try Data(contentsOf: descriptor.instructionURL), encoding: .utf8) else {
                throw MacBuiltInSkillRegistryError.invalidInstructionEncoding(descriptor.id.rawValue)
            }
            let instructionRef = descriptor.instructionURL.standardizedFileURL.absoluteString
            let version = (storedByID[descriptor.id.rawValue].flatMap {
                $0.instructionsRef == instructionRef && $0.instructionsText == text ? $0.version : nil
            }) ?? "v1-\(UUID().uuidString.lowercased())"
            let ts = Int64((try descriptor.instructionURL.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate?.timeIntervalSince1970 ?? 0) * 1_000)
            return MacCanonicalSkillInput(
                id: descriptor.id.rawValue, source: .builtIn, version: version, displayName: descriptor.id.rawValue,
                summary: descriptor.id.routingDescription, category: descriptor.id.functionalCategory.rawValue,
                instructionsRef: instructionRef, instructionsText: text, requiredTools: [],
                defaultMode: .inline, enabled: true, createdAtMs: ts, updatedAtMs: ts
            )
        }
        let isCurrent = catalog(updates, matches: storedBuiltIns)
        if !updates.isEmpty, !isCurrent { _ = try store.synchronizeBuiltInSkills(updates) }
        let records = isCurrent ? storedBuiltIns : try store.listSkills().filter { $0.source == .builtIn }
        return Dictionary(uniqueKeysWithValues: records.map { ($0.id, $0) })
    }

    private static func catalog(_ inputs: [MacCanonicalSkillInput], matches records: [AppleCanonicalSkill]) -> Bool {
        guard inputs.count == records.count else { return false }
        let byID = Dictionary(uniqueKeysWithValues: records.map { ($0.id, $0) })
        return inputs.allSatisfy { input in
            guard let r = byID[input.id] else { return false }
            return r.source == input.source && r.version == input.version && r.displayName == input.displayName
                && r.summary == input.summary && r.category == input.category && r.instructionsRef == input.instructionsRef
                && r.instructionsText == input.instructionsText && r.requiredTools == input.requiredTools && r.defaultMode == input.defaultMode
        }
    }

    private static func hiddenSkillIDs(store: any MacSkillCatalogApplicationClient = MacApplicationPort.shared) throws -> Set<MacBuiltInSkillID> {
        guard let setting = try store.productSetting(key: MacProductSettingKeys.hiddenBuiltInSkills) else { return [] }
        guard let data = setting.valueJSON.data(using: .utf8) else { throw MacBuiltInSkillRegistryError.invalidSettingEncoding }
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw MacBuiltInSkillRegistryError.invalidSettingPayload }
        let unknownFields = Set(object.keys).subtracting(["schemaVersion", "ids"])
        guard unknownFields.isEmpty else { throw MacBuiltInSkillRegistryError.unknownSettingFields(unknownFields.sorted()) }
        let decoded = try AppleJSONCodec.decoder.decode(HiddenSkillSetting.self, from: data)
        guard decoded.schemaVersion == 1 else { throw MacBuiltInSkillRegistryError.unsupportedSettingSchema(decoded.schemaVersion) }
        let unknownIDs = decoded.ids.filter { MacBuiltInSkillID(rawValue: $0) == nil }
        guard unknownIDs.isEmpty else { throw MacBuiltInSkillRegistryError.unknownSkillIDs(unknownIDs) }
        return Set(decoded.ids.compactMap(MacBuiltInSkillID.init(rawValue:)))
    }

    private static func removingManagedBlock(from existing: String) -> String {
        guard let start = existing.range(of: managedStart),
              let end = existing.range(of: managedEnd, range: start.upperBound..<existing.endIndex) else { return existing }
        var output = existing
        output.removeSubrange(start.lowerBound..<end.upperBound)
        let trimmed = output.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "" : trimmed + "\n"
    }
}

nonisolated enum MacBuiltInSkillRegistryError: LocalizedError, Equatable {
    case invalidInstructionEncoding(String), invalidSettingEncoding, invalidSettingPayload
    case unknownSettingFields([String]), unsupportedSettingSchema(Int), unknownSkillIDs([String])

    var errorDescription: String? {
        switch self {
        case .invalidInstructionEncoding(let id): "Built-in Skill instructions are not valid UTF-8: \(id)."
        case .invalidSettingEncoding: "Built-in Skill settings are not valid UTF-8."
        case .invalidSettingPayload: "Built-in Skill settings are not a JSON object."
        case .unknownSettingFields(let fields): "Unknown built-in Skill setting fields: \(fields.joined(separator: ", "))."
        case .unsupportedSettingSchema(let version): "Unsupported built-in Skill setting schema: \(version)."
        case .unknownSkillIDs(let ids): "Unknown built-in Skill identifiers: \(ids.joined(separator: ", "))."
        }
    }
}
