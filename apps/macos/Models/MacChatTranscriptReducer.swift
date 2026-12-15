// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Pure transcript text reduction helpers shared by the macOS chat feature.

import Foundation

enum MacChatTranscriptReducer {
    private static var replaceableFailureMessages: [String] {
        [
            String(
                localized: "Nola could not produce a final answer. Please try again.",
                table: "Chat"
            ),
            String(localized: "Nola could not produce a final answer. Please try again."),
            "Nola could not produce a final answer. Please try again.",
            "Nola 未能生成最终回答，请重试。",
            "Nola 無法產生最終答案。請再試一次。",
            "Nola は最終回答を生成できませんでした。もう一度お試しください。",
            "Nola가 최종 답변을 생성하지 못했습니다. 다시 시도해 주세요.",
            "Nola konnte keine abschließende Antwort erstellen. Bitte versuche es erneut.",
            "Nola no pudo generar una respuesta final. Inténtalo de nuevo.",
            "Nola n’a pas pu produire de réponse finale. Réessayez.",
            "Nola не удалось сформировать окончательный ответ. Попробуйте ещё раз.",
        ]
    }

    private static var replaceableStartupPrefixes: [String] {
        let localizedPrefix = String(localized: "Nola could not start the local agent: %@")
            .components(separatedBy: "%@").first ?? ""
        return [
            localizedPrefix,
            "Nola could not start the local agent: ",
            "Nola 无法启动本地智能体：",
            "Nola 無法啟動本機 Agent：",
            "Nola はローカルエージェントを起動できませんでした：",
            "Nola가 로컬 에이전트를 시작하지 못했습니다: ",
            "Nola konnte den lokalen Agenten nicht starten: ",
            "Nola no pudo iniciar el agente local: ",
            "Nola n’a pas pu démarrer l’agent local : ",
            "Nola не удалось запустить локального агента: ",
        ]
    }

    static func isReplaceableFailurePlaceholder(_ value: String) -> Bool {
        let normalized = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return replaceableFailureMessages.contains(where: {
            !$0.isEmpty && (normalized == $0 || normalized.hasPrefix($0))
        })
            || replaceableStartupPrefixes.contains(where: {
                !$0.isEmpty && normalized.hasPrefix($0)
            })
    }

    static func effectiveAssistantText(
        committed: String,
        buffered: String,
        projected: String = ""
    ) -> String {
        let pending = committed + buffered
        guard !projected.isEmpty else { return pending }
        guard !pending.isEmpty else { return projected }
        if projected.hasPrefix(pending) { return projected }
        if pending.hasPrefix(projected) { return pending }
        return projected
    }

    static func replacingFailurePlaceholderIfNeeded(
        current: String,
        incoming: String
    ) -> String {
        guard !incoming.isEmpty else { return current }
        if isReplaceableFailurePlaceholder(current) {
            return incoming
        }
        return current + incoming
    }

    @discardableResult
    static func upsertAssistant(
        text: String,
        messageID: UUID,
        messages: inout [MacChatMessage]
    ) -> Bool {
        guard !text.isEmpty else { return false }
        if let index = messages.firstIndex(where: { $0.id == messageID }) {
            guard messages[index].text != text else { return false }
            messages[index].text = text
            return true
        }
        messages.append(
            MacChatMessage(id: messageID, role: .assistant, text: text, createdAt: .now)
        )
        return true
    }

}
