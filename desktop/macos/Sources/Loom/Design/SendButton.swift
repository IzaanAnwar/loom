import SwiftUI

/// A round accent send button. Faded and inert until there is something to send; while sending it turns a spinner in
/// place of the arrow and takes no press.
struct SendButton: View {
    let help: String
    var isEnabled = true
    var size: CGFloat = 26
    var isSending = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack {
                if isSending {
                    Spinner(size: 12, color: .white).transition(.opacity)
                } else {
                    Image(systemName: "arrow.up")
                        .font(.system(size: (size * 0.46).rounded(), weight: .bold))
                        .foregroundStyle(.white)
                        .transition(.opacity)
                }
            }
            .frame(width: size, height: size)
            .background(Circle().fill(Ink.accent))
            .opacity(isEnabled || isSending ? 1 : 0.3)
            .contentShape(Circle())
        }
        .buttonStyle(.plain(scale: 0.94))
        .disabled(isSending)
        .help(isSending ? "Sending" : help)
        .off(isEnabled || isSending ? nil : "Write something first")
        .accessibilityLabel(isSending ? "Sending" : help.components(separatedBy: " (").first ?? help)
        .motion(Motion.hover, value: isEnabled)
        .motion(Motion.swap, value: isSending)
    }
}
