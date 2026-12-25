import AppKit
import SwiftUI
@testable import Loom

/// A window that records what reached it: AppKit's answer to an unused Esc (leaving full screen) starts here.
final class RecordingWindow: NSWindow {
    private(set) var cancels = 0
    private(set) var escapes = 0
    private(set) var miniaturized = 0

    override func cancelOperation(_ sender: Any?) {
        cancels += 1
    }

    override func keyDown(with event: NSEvent) {
        if event.keyCode == KeyHost.Key.escape.code { escapes += 1 }
        super.keyDown(with: event)
    }

    override func performMiniaturize(_ sender: Any?) {
        miniaturized += 1
    }

    override func miniaturize(_ sender: Any?) {
        miniaturized += 1
    }

    override var canBecomeKey: Bool { true }

    /// Whether any of AppKit's own window answers to Esc ran.
    var tookEscape: Bool { cancels > 0 || escapes > 0 || miniaturized > 0 }
}

/// A SwiftUI view in a window that is never put on screen, driven by real key events through the window, as a user's
/// keys would arrive.
@MainActor
final class KeyHost {
    enum Key {
        case escape, up, down, left, right, `return`, space, tab, character(String)

        var code: UInt16 {
            switch self {
            case .escape: 53
            case .up: 126
            case .down: 125
            case .left: 123
            case .right: 124
            case .return: 36
            case .space: 49
            case .tab: 48
            case .character: 0
            }
        }

        var characters: String {
            switch self {
            case .escape: "\u{1B}"
            case .up: String(UnicodeScalar(NSUpArrowFunctionKey)!)
            case .down: String(UnicodeScalar(NSDownArrowFunctionKey)!)
            case .left: String(UnicodeScalar(NSLeftArrowFunctionKey)!)
            case .right: String(UnicodeScalar(NSRightArrowFunctionKey)!)
            case .return: "\r"
            case .space: " "
            case .tab: "\t"
            case .character(let text): text
            }
        }

        var isArrow: Bool {
            switch self {
            case .up, .down, .left, .right: true
            default: false
            }
        }
    }

    let window: RecordingWindow
    let host: NSView

    init(_ view: some View, width: CGFloat = 900, height: CGFloat = 640) {
        let host = NSHostingView(rootView: view.frame(width: width, height: height))
        window = RecordingWindow(contentRect: CGRect(x: -20000, y: -20000, width: width, height: height), styleMask: [.titled, .resizable],
                                 backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        self.host = host
        settle()
    }

    /// Lets SwiftUI lay out, run its tasks and apply focus.
    func settle(_ seconds: Double = 0.25) {
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(seconds))
        host.layoutSubtreeIfNeeded()
    }

    /// Sends a key down and up through the window, as AppKit delivers a key press.
    func press(_ key: Key, _ modifiers: NSEvent.ModifierFlags = []) {
        var flags = modifiers
        if key.isArrow { flags.formUnion([.numericPad, .function]) }
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            let event = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                                         windowNumber: window.windowNumber, context: nil, characters: key.characters,
                                         charactersIgnoringModifiers: key.characters, isARepeat: false, keyCode: key.code)!
            // Key equivalents (shortcuts, the default and cancel buttons) go first, as NSApplication sends them.
            if type == .keyDown, !modifiers.isEmpty || key.code == Key.return.code || key.code == Key.escape.code,
               window.performKeyEquivalent(with: event) {
                continue
            }
            window.sendEvent(event)
        }
        settle(0.1)
    }

    func close() {
        window.contentView = nil
        window.close()
    }
}
