// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents and edits conversation-scoped knowledge, wiki, and recall projections.

import Observation
import SwiftUI

enum MacInspectorKnowledgePane: String, CaseIterable, Identifiable {
    case points
    case wiki
    case recall

    var id: String { rawValue }

    var title: String {
        switch self {
        case .points: return String(localized: "Knowledge Points", table: "Chat")
        case .wiki: return String(localized: "Conversation Wiki", table: "Chat")
        case .recall: return String(localized: "Conversation Recall", table: "Chat")
        }
    }

    var compactTitle: String {
        switch self {
        case .points: return String(localized: "Points", table: "Chat")
        case .wiki: return String(localized: "Wiki", table: "Chat")
        case .recall: return String(localized: "Recall", table: "Chat")
        }
    }

    var symbol: String {
        switch self {
        case .points: return "list.bullet.rectangle"
        case .wiki: return "book.pages"
        case .recall: return "text.magnifyingglass"
        }
    }
}

struct MacInspectorKnowledgeView: View {
    @Bindable var model: MacWorkspaceModel
    @ObservedObject var navigation: MacInspectorNavigationState
    @State private var showsDiscardConfirmation = false
    @State private var pointsDraft = ""
    @State private var wikiDraft = ""
    @State private var syncedConversationID: String?
    @State private var isEditorFocused = false
    @Environment(\.colorScheme) private var colorScheme

    private func syncDraftsFromModel(force: Bool = false) {
        let currentID = model.selectedConversationID
        if force || syncedConversationID != currentID {
            syncedConversationID = currentID
            pointsDraft = model.selectedKnowledgePointsText
            wikiDraft = model.selectedWikiText
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Text(String(localized: "Conversation Knowledge", table: "Chat"))
                    .font(.system(size: MacDesignTokens.Typography.inspectorBody, weight: .semibold))
                Spacer()
                Text(
                    String(
                        format: String(localized: "%lld original messages", table: "Chat"),
                        Int64(max(model.selectedStoredMessageCount, model.selectedMessages.count))
                    )
                    + " · "
                    + (model.selectedContextArchiveCount.map { count in
                        String(format: String(localized: "%lld summaries", table: "Chat"), Int64(count))
                    } ?? (model.selectedContextArchiveCountFailed ? "--" : "…"))
                )
                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium))
                .foregroundStyle(.secondary)
                .monospacedDigit()
                .task(id: "\(model.selectedConversationID ?? ""):archive:\(model.isSelectedConversationVisiblyRunning)") {
                    await model.refreshContextArchiveCount()
                }
            }

            MacSegmentedTabBar(
                options: MacInspectorKnowledgePane.allCases,
                selection: $navigation.knowledgePane,
                title: { $0.compactTitle }
            )

            Group {
                switch navigation.knowledgePane {
                case .points:
                    VStack(alignment: .leading, spacing: 8) {
                        MacInspectorDocumentEditor(
                            text: Binding(
                                get: { pointsDraft },
                                set: { newValue in
                                    guard pointsDraft != newValue else { return }
                                    pointsDraft = newValue
                                    model.selectedKnowledgePointsText = newValue
                                }
                            ),
                            placeholder: String(localized: "Add one knowledge point per line…", table: "Chat"),
                            minHeight: 150,
                            onFocusChange: { focused in
                                isEditorFocused = focused
                                if !focused {
                                    model.flushSelectedKnowledgeSave()
                                }
                            }
                        )
                        knowledgeSaveStatus
                    }
                    .id("knowledge-points")
                case .wiki:
                    VStack(alignment: .leading, spacing: 8) {
                        MacInspectorDocumentEditor(
                            text: Binding(
                                get: { wikiDraft },
                                set: { newValue in
                                    guard wikiDraft != newValue else { return }
                                    wikiDraft = newValue
                                    model.selectedWikiText = newValue
                                }
                            ),
                            placeholder: String(localized: "Write the conversation Wiki in Markdown…", table: "Chat"),
                            minHeight: 180,
                            onFocusChange: { focused in
                                isEditorFocused = focused
                                if !focused {
                                    model.flushSelectedKnowledgeSave()
                                }
                            }
                        )
                        knowledgeSaveStatus
                    }
                    .id("knowledge-wiki")
                case .recall:
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 7) {
                            Image(systemName: "text.magnifyingglass")
                                .font(.system(size: 12))
                                .foregroundStyle(.secondary)
                            TextField(
                                String(localized: "Search original conversation", table: "Chat"),
                                text: $model.conversationRecallQuery
                            )
                            .textFieldStyle(.plain)
                            if !model.conversationRecallQuery.isEmpty {
                                Button {
                                    model.conversationRecallQuery = ""
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .foregroundStyle(.tertiary)
                                        .frame(width: 24, height: 24)
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(MacPressFeedbackButtonStyle(contentInsets: .init()))
                                .accessibilityLabel(String(localized: "Clear"))
                                .help(String(localized: "Clear"))
                                .accessibilityIdentifier("inspector-recall-clear")
                            }
                        }
                        .padding(.horizontal, 12)
                        .frame(height: 34)
                        .background(
                            MacDesignColor.subtleFill,
                            in: Capsule(style: .continuous)
                        )
                        .overlay {
                            Capsule(style: .continuous)
                                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                        }

                        if !model.conversationRecallQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            if model.isConversationRecallSearching {
                                ProgressView()
                                    .controlSize(.small)
                                    .frame(maxWidth: .infinity, minHeight: 100)
                                    .accessibilityLabel(String(localized: "Search"))
                            } else if model.conversationRecallFailed {
                                VStack(spacing: 10) {
                                    Text(String(localized: "Conversation search failed. Please try again.", table: "Chat"))
                                        .foregroundStyle(.secondary)
                                        .multilineTextAlignment(.center)
                                    Button(String(localized: "Retry search", table: "Chat")) {
                                        model.retryConversationRecallSearch()
                                    }
                                }
                                .frame(maxWidth: .infinity, minHeight: 100)
                                .accessibilityIdentifier("conversation-recall-error")
                            } else if model.conversationRecallResults.isEmpty {
                                ContentUnavailableView(
                                    String(localized: "No matching conversation memory", table: "Chat"),
                                    systemImage: "text.magnifyingglass"
                                )
                                .frame(maxWidth: .infinity, minHeight: 100)
                            } else {
                                LazyVStack(spacing: 7) {
                                    ForEach(model.conversationRecallResults) { result in
                                        MacConversationRecallRow(result: result)
                                    }
                                }
                            }
                        }
                    }
                    .id("knowledge-recall")
                }
            }
        }
        .onAppear {
            syncDraftsFromModel(force: true)
        }
        .onChange(of: model.selectedConversationID) { previousID, _ in
            if let previousID {
                model.flushPendingKnowledgeSave(conversationID: previousID)
            }
            syncDraftsFromModel(force: true)
        }
        // A change from elsewhere also reaches an open editor that has no edit of its own.
        .onChange(of: model.selectedKnowledgePointsText) { oldValue, newValue in
            if pointsDraft != newValue, !isEditorFocused || pointsDraft == oldValue {
                pointsDraft = newValue
            }
        }
        .onChange(of: model.selectedWikiText) { oldValue, newValue in
            if wikiDraft != newValue, !isEditorFocused || wikiDraft == oldValue {
                wikiDraft = newValue
            }
        }
    }

    @ViewBuilder
    private var knowledgeSaveStatus: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 5) {
                if model.selectedKnowledgeSaveFailed {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(MacDesignColor.warning)
                    Text(model.selectedKnowledgeChangedElsewhere
                        ? String(localized: "This text was also changed elsewhere. Your version is still here. Save again to replace the other one.", table: "Chat")
                        : String(localized: "Knowledge save was not confirmed. Your draft is retained.", table: "Chat"))
                        .fixedSize(horizontal: false, vertical: true)
                } else if model.selectedKnowledgeIsSaving {
                    ProgressView()
                        .controlSize(.mini)
                    Text(String(localized: "Saving…", table: "Chat"))
                } else if let updatedAt = model.selectedKnowledgeUpdatedAt {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(MacDesignColor.success)
                    Text(
                        String(
                            format: String(localized: "Saved %@", table: "Chat"),
                            updatedAt.formatted(date: .abbreviated, time: .shortened)
                        )
                    )
                } else {
                    Text(verbatim: " ")
                        .accessibilityHidden(true)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 18, alignment: .leading)
            if model.selectedKnowledgeSaveFailed {
                HStack(spacing: 8) {
                    Button(String(localized: "Retry Save", table: "Chat")) {
                        model.retrySelectedKnowledgeSave()
                    }
                    .buttonStyle(MacActionButtonStyle())
                    Button(String(localized: "Discard Unsaved Edits", table: "Chat"), role: .destructive) {
                        showsDiscardConfirmation = true
                    }
                    .buttonStyle(MacActionButtonStyle())
                }
            }
        }
        .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .medium))
        .foregroundStyle(.secondary)
        .confirmationDialog(
            String(localized: "Discard unsaved changes?"),
            isPresented: $showsDiscardConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "Discard Unsaved Edits", table: "Chat"), role: .destructive) {
                model.discardSelectedKnowledgeEdits()
                syncDraftsFromModel(force: true)
            }
            Button(String(localized: "Keep Editing"), role: .cancel) {}
        }
    }
}
