// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements MedicationService logic in the iOS service layer.
// - Interfaces:
//   - MedicationInfo
//   - MedicationService
// - APIs:
//   - none
//
//
//  MedicationService.swift
//  Nola
//
//  Simple medication lookup service. Uses a bundled local JSON as primary
//  source and exposes an async lookup API. Network fallback hooks are
//  provided but not enabled by default.
//

import Foundation

public struct MedicationInfo: Codable, Hashable {
    public let id: String
    public let name: String
    public let description: String
    public let commonDosage: String?
    public let warnings: String?
}

public final class MedicationService {
    private var localIndex: [String: MedicationInfo] = [:]
    private let logger: Logger?

    public init(logger: Logger? = nil) {
        self.logger = logger
        loadLocalIndex()
    }

    private func loadLocalIndex() {
        logger?.log(.info, "LoadLocalIndexService", NSLocalizedString("autogen.MedicationService.a563fd56", comment: "AUTOGEN"))
//        guard let url = Bundle.main.url(forResource: "medications", withExtension: "json") else {
//            logger?.log(.warn, "MedicationService", NSLocalizedString("autogen.MedicationService.9bb13bb1", comment: "AUTOGEN"))
//            return
//        }
//
//        do {
//            let data = try Data(contentsOf: url)
//            let arr = try JSONDecoder().decode([MedicationInfo].self, from: data)
//            for m in arr { localIndex[m.name.lowercased()] = m }
//            logger?.log(.info, "MedicationService", NSLocalizedString("autogen.MedicationService.80acdf56", comment: "AUTOGEN"), metadata: ["count": "\(arr.count)"])
//        } catch {
//            logger?.log(.error, "MedicationService", NSLocalizedString("autogen.MedicationService.096d64a7", comment: "AUTOGEN"), metadata: ["error": error.localizedDescription])
//        }
    }

}
