import SwiftUI

extension EnvironmentValues {
    /// True while the next message box shown should take the keyboard.
    @Entry var composerFocus: Binding<Bool> = .constant(false)
}

/// The message box at a conversation's foot, as in the chat apps: a raised card that grows with what is written.
/// Return sends, ⌥Return adds a line, and a message that fails stays in the box.
struct Composer<Extra: View>: View {
    let placeholder: String
    @Binding var draft: String
    let hint: String
    let send: () async -> Bool
    @ViewBuilder var extra: () -> Extra
    @State private var isSending = false
    @FocusState private var isFocused: Bool
    @Environment(\.composerFocus) private var wantsFocus
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
        VStack(spacing: 7) {
            // One line, 44 pt, that grows with what is typed; its tools and Send stay on the last line.
            HStack(alignment: .bottom, spacing: 8) {
                TextField(placeholder, text: $draft, prompt: Text(placeholder).foregroundStyle(Ink.tertiary), axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(TextStyle.body)
                    .lineSpacing(3)
                    .lineLimit(1...10)
                    .focused($isFocused)
                    .onSubmit(submit)
                    .padding(.vertical, 5)
                extra()
                SendButton(help: "Send (↩)", isEnabled: !draft.trimmed.isEmpty, size: 28, isSending: isSending, action: submit)
            }
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.vertical, 8)
            .background {
                // A click on the card's empty room puts the keyboard in the field; the buttons on it keep their own.
                shape.fill(Ink.card).elevation(isFocused ? .lifted : .edge)
                    .onTapGesture { isFocused = true }
            }
            .overlay(shape.strokeBorder(isFocused || contrast == .increased ? Ink.strongLine : Ink.line, lineWidth: 1).allowsHitTesting(false))
            .motion(Motion.hover, value: isFocused)
            Text(hint).font(TextStyle.footnote).foregroundStyle(Ink.tertiary).lineLimit(1)
        }
        .padding(.top, 6)
        .padding(.bottom, 14)
        .pageColumnWidth()
        .onChange(of: wantsFocus.wrappedValue, initial: true) { _, wants in
            guard wants else { return }
            isFocused = true
            wantsFocus.wrappedValue = false
        }
    }

    private func submit() {
        guard !draft.trimmed.isEmpty, !isSending else { return }
        isSending = true
        Task {
            if await send() { draft = "" }
            isSending = false
        }
    }
}
