// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Observation
import SwiftUI

/// Shared, view-scoped editing of a scalar Core preference. A view can show a
/// cached value while loading, but only a Core receipt enables a write.
@MainActor @Observable
final class ApplePreferenceControl<Value: Codable & Equatable & Sendable> {
    private let setting: AppleDirectoryPreference<Value>
    private let normalize: @Sendable (Value) -> Value
    private var snapshot: AppleDirectoryPreference<Value>.Snapshot?
    private var generation: UInt64 = 0
    private(set) var value: Value
    private(set) var saving = false
    private(set) var readFailed = false
    var canEdit: Bool { snapshot != nil && !saving }

    init(_ setting: AppleDirectoryPreference<Value>, initial: Value? = nil,
         normalize: @escaping @Sendable (Value) -> Value = { $0 }) {
        self.setting = setting
        self.normalize = normalize
        value = normalize(initial ?? setting.fallback)
    }

    func refresh(from store: any AppleApplicationCommandExecutor) async {
        guard !saving else { return }
        generation &+= 1
        let ticket = generation
        let setting = self.setting
        let result = await Task.detached(priority: .userInitiated) { Result { try setting.read(from: store) } }.value
        guard ticket == generation else { return }
        switch result {
        case .success(let current):
            snapshot = current
            value = normalize(current.value)
            readFailed = false
        case .failure:
            snapshot = nil
            readFailed = true
        }
    }

    func save(_ newValue: Value, in store: any AppleApplicationCommandExecutor,
              completion: @escaping @MainActor (Bool) -> Void) {
        let next = normalize(newValue)
        guard next != value, let original = snapshot, !saving else { return }
        generation &+= 1
        let setting = self.setting
        saving = true
        value = next
        Task {
            let result = await Task.detached(priority: .userInitiated) {
                Result { try setting.save(next, replacing: original, in: store) }
            }.value
            switch result {
            case .success(let receipt):
                snapshot = receipt
                value = normalize(receipt.value)
                saving = false
                completion(true)
            case .failure:
                value = normalize(original.value)
                snapshot = nil
                saving = false
                await refresh(from: store)
                completion(false)
            }
        }
    }

    func binding(in store: any AppleApplicationCommandExecutor, completion: @escaping @MainActor (Bool) -> Void) -> Binding<Value> {
        Binding(get: { self.value }, set: { self.save($0, in: store, completion: completion) })
    }
}
