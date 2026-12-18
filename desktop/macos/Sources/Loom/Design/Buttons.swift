import AppKit
import SwiftUI

/// Copies text, then shows a check for a moment. Icon-only, with a tooltip.
struct CopyButton: View {
    let text: () -> String
    let help: String
    var symbol = "doc.on.doc"
    @State private var copied = false

    init(help: String, symbol: String = "doc.on.doc", text: @escaping () -> String) {
        self.help = help
        self.symbol = symbol
        self.text = text
    }

    var body: some View {
        IconButton(copied ? "checkmark" : symbol, help: copied ? "Copied" : help) {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text(), forType: .string)
            copied = true
            Task {
                try? await Task.sleep(for: .seconds(1.4))
                copied = false
            }
        }
        .contentTransition(.symbolEffect(.replace))
    }
}

/// A button whose work takes a moment: it shows progress on itself and takes no second press until the work ends.
/// Every other button keeps working.
struct ActionButton<Title: View>: View {
    var role: ButtonRole?
    let action: () async -> Void
    @ViewBuilder let title: () -> Title
    @State private var running = false

    init(role: ButtonRole? = nil, action: @escaping () async -> Void, @ViewBuilder title: @escaping () -> Title) {
        self.role = role
        self.action = action
        self.title = title
    }

    var body: some View {
        Button(role: role) {
            running = true
            Task {
                await action()
                running = false
            }
        } label: {
            title()
                .opacity(running ? 0 : 1)
                .overlay { if running { ProgressView().controlSize(.small) } }
        }
        .disabled(running)
        .help(running ? "Working on it" : "")
    }
}

extension ActionButton where Title == Text {
    init(_ title: String, role: ButtonRole? = nil, action: @escaping () async -> Void) {
        self.init(role: role, action: action) { Text(title) }
    }
}
