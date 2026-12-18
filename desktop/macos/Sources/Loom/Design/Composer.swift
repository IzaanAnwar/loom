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
            VStack(alignment: .leading, spacing: 6) {
                TextField(placeholder, text: $draft, axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(.system(size: 13.5))
                    .lineSpacing(3)
                    .lineLimit(1...10)
                    .focused($isFocused)
                    .onSubmit(submit)
                    .padding(.top, 2)
                HStack(spacing: 8) {
                    extra()
                    Spacer(minLength: 8)
                    SendButton(help: "Send (↩)", isEnabled: !draft.trimmed.isEmpty, size: 28, isSending: isSending, action: submit)
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, 10)
            .padding(.top, 11)
            .padding(.bottom, 9)
            .background {
                // A click on the card's empty room puts the keyboard in the field; the buttons on it keep their own.
                shape.fill(Ink.card).shadow(color: .black.opacity(isFocused ? 0.09 : 0.05), radius: isFocused ? 12 : 6, y: 2)
                    .onTapGesture { isFocused = true }
            }
            .overlay(shape.strokeBorder(isFocused || contrast == .increased ? Ink.strongLine : Ink.line, lineWidth: 1).allowsHitTesting(false))
            .motion(Motion.hover, value: isFocused)
            Text(hint).font(.system(size: 11)).foregroundStyle(Ink.tertiary).lineLimit(1)
        }
        .padding(.horizontal, 24)
        .padding(.top, 6)
        .padding(.bottom, 14)
        .frame(maxWidth: 768)
        .frame(maxWidth: .infinity)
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
