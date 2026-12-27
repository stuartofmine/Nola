// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UIKit

struct IOSRoomComposerField: UIViewRepresentable {
    @Binding var text: String
    @Binding var focused: Bool
    @Binding var hasMarkedText: Bool
    let label: String
    let mentionsVisible: Bool
    let command: (String) -> Bool
    let send: () -> Void
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeUIView(context: Context) -> IOSRoomComposerTextView {
        let input = IOSRoomComposerTextView()
        input.backgroundColor = .clear
        input.textColor = .label
        input.font = .preferredFont(forTextStyle: .body)
        input.adjustsFontForContentSizeCategory = true
        input.delegate = context.coordinator
        input.accessibilityIdentifier = "room.composer"
        return input
    }
    func updateUIView(_ input: IOSRoomComposerTextView, context: Context) {
        context.coordinator.parent = self
        input.accessibilityLabel = label
        input.mentionsVisible = mentionsVisible
        input.mentionCommand = command
        input.sendMessage = send
        if input.textColor != .label { input.textColor = .label }
        if input.text != text, input.markedTextRange == nil { input.text = text }
        let desiredFocus = focused
        if desiredFocus != input.isFirstResponder, input.window != nil {
            DispatchQueue.main.async { [weak input] in
                guard let input, input.window != nil else { return }
                if desiredFocus {
                    if !input.isFirstResponder { input.becomeFirstResponder() }
                } else {
                    if input.isFirstResponder { input.resignFirstResponder() }
                }
            }
        }
    }
    func sizeThatFits(_ proposal: ProposedViewSize, uiView: IOSRoomComposerTextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        let lineHeight = uiView.font?.lineHeight ?? 20
        let measured = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let composerHeight = min(max(lineHeight + 20, measured), 96)
        return CGSize(width: width, height: max(40, composerHeight))
    }
    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: IOSRoomComposerField
        init(_ parent: IOSRoomComposerField) { self.parent = parent }
        func textViewDidChange(_ textView: UITextView) {
            let marked = textView.markedTextRange != nil
            if parent.hasMarkedText != marked {
                parent.hasMarkedText = marked
            }
            guard !marked else { return }
            let updated = textView.text ?? ""
            guard parent.text != updated else { return }
            parent.text = updated
        }
        func textViewDidBeginEditing(_ textView: UITextView) {
            guard !parent.focused else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, !self.parent.focused else { return }
                self.parent.focused = true
            }
        }
        func textViewDidEndEditing(_ textView: UITextView) {
            if parent.hasMarkedText {
                DispatchQueue.main.async { [weak self] in
                    self?.parent.hasMarkedText = false
                }
            }
            guard parent.focused else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, self.parent.focused else { return }
                self.parent.focused = false
            }
        }
    }
}

final class IOSRoomComposerTextView: UITextView {
    var mentionsVisible = false
    var mentionCommand: (String) -> Bool = { _ in false }
    var sendMessage: () -> Void = {}
    override var keyCommands: [UIKeyCommand]? {
        guard markedTextRange == nil else { return super.keyCommands }
        var commands = [UIKeyCommand(input: "\r", modifierFlags: .command, action: #selector(sendFromKeyboard))]
        if mentionsVisible {
            for input in [UIKeyCommand.inputUpArrow, UIKeyCommand.inputDownArrow, "\r", "\t", UIKeyCommand.inputEscape] {
                let command = UIKeyCommand(input: input, modifierFlags: [], action: #selector(chooseMention(_:)))
                command.wantsPriorityOverSystemBehavior = true
                commands.append(command)
            }
        }
        return commands + (super.keyCommands ?? [])
    }
    @objc func chooseMention(_ key: UIKeyCommand) {
        guard markedTextRange == nil, mentionsVisible else { return }
        let action = key.input == UIKeyCommand.inputUpArrow ? "up"
            : key.input == UIKeyCommand.inputDownArrow ? "down"
            : key.input == UIKeyCommand.inputEscape ? "dismiss" : "accept"
        _ = mentionCommand(action)
    }
    @objc func sendFromKeyboard() { if markedTextRange == nil { sendMessage() } }
}
