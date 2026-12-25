import AppKit
import SwiftUI

/// Copies text, then shows a check for a moment. Icon-only, with a tooltip.
struct CopyButton: View {
    let text: () -> String
    let help: String
    var symbol = "doc.on.doc"
    /// A secret: copied as `SecretCopy` does, kept out of clipboard history and cleared after a minute.
    var conceals = false
    @State private var copied = false

    init(help: String, symbol: String = "doc.on.doc", conceals: Bool = false, text: @escaping () -> String) {
        self.help = help
        self.symbol = symbol
        self.conceals = conceals
        self.text = text
    }

    var body: some View {
        IconButton(copied ? "checkmark" : symbol, help: copied ? "Copied" : help) {
            if conceals {
                let written = SecretCopy.write(text(), to: .general)
                Task {
                    try? await Task.sleep(for: SecretCopy.lifetime)
                    SecretCopy.clear(.general, ifStill: written)
                }
            } else {
                Pasteboard.copy(text())
            }
            copied = true
            Task {
                try? await Task.sleep(for: .seconds(1.4))
                copied = false
            }
        }
        .contentTransition(.symbolEffect(.replace))
    }
}

/// Plain text on the general pasteboard, the one way the app copies anything but a secret (`SecretCopy`).
enum Pasteboard {
    static func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

/// A button whose work takes a moment: it shows progress on itself and takes no second press until the work ends.
/// Every other button keeps working. Its tooltip is `help`: one set around it would be hidden by its own.
struct ActionButton<Title: View>: View {
    var role: ButtonRole?
    var help: String?
    let action: () async -> Void
    @ViewBuilder let title: () -> Title
    @State private var running = false

    init(role: ButtonRole? = nil, help: String? = nil, action: @escaping () async -> Void,
         @ViewBuilder title: @escaping () -> Title) {
        self.role = role
        self.help = help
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
        .help(running ? "Working on it" : help ?? "")
    }
}

extension ActionButton where Title == Text {
    init(_ title: String, role: ButtonRole? = nil, help: String? = nil, action: @escaping () async -> Void) {
        self.init(role: role, help: help, action: action) { Text(title) }
    }
}

/// An opened secret on the pasteboard, as password managers put one there: marked concealed and transient, so
/// clipboard history apps and Universal Clipboard leave it out, and cleared after a minute if it is still the last
/// thing copied.
enum SecretCopy {
    static let concealed = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
    static let transient = NSPasteboard.PasteboardType("org.nspasteboard.TransientType")
    static let lifetime: Duration = .seconds(60)

    /// Puts `secret` on `pasteboard` with both marks, and returns the pasteboard's change count after it, which
    /// `clear` compares.
    @discardableResult
    static func write(_ secret: String, to pasteboard: NSPasteboard) -> Int {
        pasteboard.clearContents()
        pasteboard.declareTypes([.string, concealed, transient], owner: nil)
        pasteboard.setString(secret, forType: .string)
        pasteboard.setData(Data(), forType: concealed)
        pasteboard.setData(Data(), forType: transient)
        return pasteboard.changeCount
    }

    /// Empties `pasteboard` if nothing was copied since `write` returned `changeCount`.
    static func clear(_ pasteboard: NSPasteboard, ifStill changeCount: Int) {
        if pasteboard.changeCount == changeCount { pasteboard.clearContents() }
    }
}
