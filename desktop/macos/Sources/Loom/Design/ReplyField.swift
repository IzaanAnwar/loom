import SwiftUI

/// A one-to-five-line answer inside a card: Return sends, and the send button stays grey until there is text.
struct ReplyField: View {
    let placeholder: String
    @Binding var text: String
    /// What the send button and the field are called for VoiceOver: "Send reply to Asahi".
    let sendHelp: String
    var takesFocus = false
    /// Off where the card's own Send button sends the words.
    var hasButton = true
    let send: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.row + 2, style: .continuous)
        HStack(spacing: 8) {
            TextField(placeholder, text: $text, prompt: Text(placeholder).foregroundStyle(Ink.tertiary), axis: .vertical)
                .textFieldStyle(.plain)
                .lineLimit(1...5)
                .focused($focused)
                .onSubmit(send)
            if hasButton { SendButton(help: "\(sendHelp) (↩)", isEnabled: !text.trimmed.isEmpty, action: send) }
        }
        .padding(.leading, 12)
        .padding(.trailing, 6)
        .padding(.vertical, 6)
        .background(shape.fill(Ink.window))
        .overlay(shape.strokeBorder(focused ? Ink.accent.opacity(0.6) : Ink.strongLine))
        .motion(Motion.hover, value: focused)
        .onAppear { if takesFocus { focused = true } }
    }
}
