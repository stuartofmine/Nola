// SPDX-License-Identifier: AGPL-3.0-only
// What a model is and what one message carries, as the views and services name it.
import Foundation
#if canImport(MLXLMCommon) && !os(macOS)
import MLXLMCommon
#endif

// MARK: - Language Model Configuration

/// Represents a language model configuration with its associated properties and type.
#if canImport(MLXLMCommon) && !os(macOS)
public struct LMModel {
    /// Name of the model
    let name: String

    /// Configuration settings for model initialization
    let configuration: ModelConfiguration

    /// Type of the model (language or vision-language)
    let type: ModelType

    /// Defines the type of language model
    enum ModelType {
        /// Large language model (text-only)
        case llm
        /// Vision-language model (supports images and text)
        case vlm
    }
    
    /// Display name for the model
    var displayName: String {
        if isVisionModel {
            "\(name) (Vision)"
        } else {
            name
        }
    }

    /// Whether the model is a large language model
    var isLanguageModel: Bool {
        type == .llm
    }

    /// Whether the model is a vision-language model
    var isVisionModel: Bool {
        type == .vlm
    }
}

extension LMModel: Identifiable, Hashable {
    public var id: String {
        name
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(name)
    }
}
#endif

public typealias AgentCoreJSONValue = AppleCoreJSONValue

nonisolated extension Dictionary where Key == String, Value == AgentCoreJSONValue {
    func string(_ key: String) -> String? { self[key]?.stringScalar }
    func array(_ key: String) -> [AgentCoreJSONValue]? { self[key]?.journalArray }
    func object(_ key: String) -> [String: AgentCoreJSONValue]? { self[key]?.objectFields }

    func bool(_ key: String) -> Bool? {
        guard case .bool(let value)? = self[key] else { return nil }
        return value
    }

    func iosInt64(_ key: String) -> Int64? { integer(key) }

    private func integer<T: FixedWidthInteger>(_ key: String) -> T? {
        switch self[key] {
        case .number(let value): return T(exactly: value)
        case .signedInteger(let value): return T(exactly: value)
        case .unsignedInteger(let value): return T(exactly: value)
        default: return nil
        }
    }
}

nonisolated public enum ModelWireProtocol: String, Codable, Hashable, Sendable {
    case chatCompletions = "chat_completions"
    case responses
    case anthropic
    case gemini
}

nonisolated public enum ChatOutputTokenField: String, Codable, CaseIterable, Sendable {
    case auto
    case maxTokens = "max_tokens"
    case maxCompletionTokens = "max_completion_tokens"
}

/// Missing model execution metadata never grants optional capabilities.
nonisolated public struct ModelExecutionCapabilities: Codable, Hashable, Sendable {
    public var toolCalls: Bool = false
    public var imageInput: Bool = false
    public var nativePdfInput: Bool?
    public var imageGeneration: Bool = false
    public var videoGeneration: Bool = false
    public var reasoning: Bool = false
    public var samplingParameters: Bool = false
    public var samplingRequiresNoReasoning: Bool = false
    public var chatOutputTokenField: ChatOutputTokenField? = nil

    private enum CodingKeys: String, CodingKey {
        case toolCalls, imageInput, nativePdfInput, imageGeneration, videoGeneration, reasoning, samplingParameters, samplingRequiresNoReasoning, chatOutputTokenField
        case image_generation, video_generation, native_pdf_input
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        toolCalls = try fields.decodeIfPresent(Bool.self, forKey: .toolCalls) ?? false
        imageInput = try fields.decodeIfPresent(Bool.self, forKey: .imageInput) ?? false
        nativePdfInput = try fields.decodeIfPresent(Bool.self, forKey: .nativePdfInput)
            ?? fields.decodeIfPresent(Bool.self, forKey: .native_pdf_input)
        let imgGenCamel = try fields.decodeIfPresent(Bool.self, forKey: .imageGeneration)
        let imgGenSnake = try fields.decodeIfPresent(Bool.self, forKey: .image_generation)
        imageGeneration = imgGenCamel ?? imgGenSnake ?? false
        let vidGenCamel = try fields.decodeIfPresent(Bool.self, forKey: .videoGeneration)
        let vidGenSnake = try fields.decodeIfPresent(Bool.self, forKey: .video_generation)
        videoGeneration = vidGenCamel ?? vidGenSnake ?? false
        reasoning = try fields.decodeIfPresent(Bool.self, forKey: .reasoning) ?? false
        samplingParameters = try fields.decodeIfPresent(Bool.self, forKey: .samplingParameters) ?? false
        samplingRequiresNoReasoning = fields.contains(.samplingRequiresNoReasoning)
            ? try fields.decode(Bool.self, forKey: .samplingRequiresNoReasoning) : false
        chatOutputTokenField = fields.contains(.chatOutputTokenField)
            ? try fields.decode(ChatOutputTokenField.self, forKey: .chatOutputTokenField) : nil
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(toolCalls, forKey: .toolCalls)
        try container.encode(imageInput, forKey: .imageInput)
        try container.encodeIfPresent(nativePdfInput, forKey: .nativePdfInput)
        try container.encode(imageGeneration, forKey: .imageGeneration)
        try container.encode(videoGeneration, forKey: .videoGeneration)
        try container.encode(reasoning, forKey: .reasoning)
        try container.encode(samplingParameters, forKey: .samplingParameters)
        try container.encode(samplingRequiresNoReasoning, forKey: .samplingRequiresNoReasoning)
        try container.encodeIfPresent(chatOutputTokenField, forKey: .chatOutputTokenField)
    }

    public init(
        toolCalls: Bool = false,
        imageInput: Bool = false,
        nativePdfInput: Bool? = nil,
        imageGeneration: Bool = false,
        videoGeneration: Bool = false,
        reasoning: Bool = false,
        samplingParameters: Bool = false,
        samplingRequiresNoReasoning: Bool = false,
        chatOutputTokenField: ChatOutputTokenField? = nil
    ) {
        self.toolCalls = toolCalls
        self.imageInput = imageInput
        self.nativePdfInput = nativePdfInput
        self.imageGeneration = imageGeneration
        self.videoGeneration = videoGeneration
        self.reasoning = reasoning
        self.samplingParameters = samplingParameters
        self.samplingRequiresNoReasoning = samplingRequiresNoReasoning
        self.chatOutputTokenField = chatOutputTokenField
    }
}

/// One message for the paired computer, with what belongs to this turn only.
nonisolated public struct ModelInput: Hashable {
    public struct Attachment: Codable, Hashable {
        public let name: String
        public let mimeType: String
        public let base64Data: String

        public let text: String?

        var corePayload: [String: String] {
            var fields = ["name": name, "mimeType": mimeType]
            if let text { fields["text"] = text }
            if !base64Data.isEmpty { fields["dataBase64"] = base64Data }
            return fields
        }

        public init(name: String, mimeType: String, base64Data: String, text: String? = nil) {
            self.text = text
            self.name = name
            self.mimeType = mimeType
            self.base64Data = base64Data
        }
    }

    public let userPrefs: [String: String]
    /// Core selects the original or the extracted text for the active route.
    public let attachments: [Attachment]
    public let expertMentions: AppleExpertMentions?
    public let selectedExperts: [AppleMainExpertSelectionEntry]?
    public let expertSelectionSourceEpoch: String?

    public init(
        userPrefs: [String: String],
        attachments: [Attachment] = [],
        selectedExperts: [AppleMainExpertSelectionEntry]? = nil,
        expertMentions: AppleExpertMentions? = nil,
        expertSelectionSourceEpoch: String? = nil
    ) {
        self.userPrefs = userPrefs
        self.attachments = attachments
        self.expertMentions = expertMentions
        self.selectedExperts = selectedExperts
        self.expertSelectionSourceEpoch = expertSelectionSourceEpoch
    }
}
