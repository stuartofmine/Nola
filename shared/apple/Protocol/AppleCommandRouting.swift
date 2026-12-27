// SPDX-License-Identifier: AGPL-3.0-only
// Generic adapter for canonical Application envelopes. All operation names and
// field paths come from the Core contract, including nested write overrides.
import Foundation

extension AppleCommandContract {
    nonisolated static func value(at path: String, in arguments: [String: Any]) -> Any? {
        var node: Any = arguments
        for key in path.split(separator: ".") {
            guard let child = (node as? [String: Any])?[String(key)] else { return nil }
            node = child
        }
        return node
    }

    nonisolated static func isObservation(_ kind: String, arguments: [String: Any]) -> Bool {
        guard !kind.contains("."),
              writeGuards[kind]?.contains(where: { value(at: $0, in: arguments) != nil }) != true else { return false }
        if observations.contains(kind) { return true }
        if kind == "native_expert_host_operation" || kind == "host_expert_template_operation" {
            guard let object = (arguments["operation"] ?? arguments["command"]) as? [String: Any],
                  let name = (object["kind"] ?? object["type"] ?? object["operation"]) as? String,
                  !name.contains(".") else { return false }
            if name == "peer_task_action" {
                guard let action = value(at: "request.payload.input.action", in: object) as? String else { return false }
                return observations.contains([kind, name, action].joined(separator: "."))
            }
            return observations.contains([kind, name].joined(separator: "."))
        }
        var node = arguments
        var path = kind
        while true {
            if let sub = node["command"] ?? node["operation"] {
                let operation: String?
                let nextNode: [String: Any]?
                if let dict = sub as? [String: Any] {
                    operation = (dict["type"] ?? dict["kind"] ?? dict["action"] ?? dict["operation"]) as? String
                    nextNode = dict
                } else if let str = sub as? String {
                    operation = str
                    nextNode = nil
                } else {
                    break
                }
                guard let operation, !operation.isEmpty, !operation.contains(".") else { break }
                path += "." + operation
                if observations.contains(path) { return true }
                guard let nextNode else { break }
                node = nextNode
            } else if let action = node["action"] as? String, !action.isEmpty, !action.contains(".") {
                path += "." + action
                return observations.contains(path)
            } else {
                break
            }
        }
        return false
    }
}
