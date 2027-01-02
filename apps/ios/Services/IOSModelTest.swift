// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
#if canImport(NolaCore)
import NolaCore
#endif

nonisolated extension IOSApplicationRuntime {
    /// One question to a model, outside any chat, with the settings it has in a chat.
    /// Gives the whole answer so far each time it grows.
    func askModel(_ route: [String: Any], question: String) -> AsyncThrowingStream<String, Error> {
        var fields = route
        fields["question"] = question
        fields["locale"] = ComposerCommand.locale
        let request = Result { try JSONSerialization.data(withJSONObject: fields) }
        return AsyncThrowingStream { continuation in
            let task = Task.detached(priority: .userInitiated) {
                do {
                    #if canImport(NolaCore)
                    let handle = try self.startModelStream(request.get())
                    defer {
                        nola_core_llm_stream_cancel(handle)
                        nola_core_llm_stream_free(handle)
                    }
                    var answer = ""
                    while let raw = nola_core_llm_stream_poll(handle, 100) {
                        let event = try? JSONSerialization.jsonObject(with: Data(bytes: raw, count: strlen(raw))) as? [String: Any]
                        nola_core_free_c_string(raw)
                        try Task.checkCancellation()
                        switch event?["kind"] as? String {
                        case "text_delta":
                            answer += event?["text"] as? String ?? ""
                            continuation.yield(answer)
                        // Core asks again after a broken connection, so the answer starts over.
                        case "stream_reset": answer = ""
                        case "completed":
                            if let whole = event?["content"] as? String, !whole.isEmpty, whole != answer { continuation.yield(whole) }
                            continuation.finish()
                            return
                        case "error": throw IOSApplicationRuntimeError.rejected(event?["message"] as? String ?? "")
                        case "eof": throw URLError(.networkConnectionLost)
                        default: continue
                        }
                    }
                    throw URLError(.networkConnectionLost)
                    #else
                    throw IOSApplicationRuntimeError.applicationUnavailable
                    #endif
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}
