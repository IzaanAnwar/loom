import AppKit
import SwiftUI
import Testing
@testable import Loom

/// Needs you's keys in a real window nobody sees, driven by key events as the owner's keys arrive.
@MainActor @Suite(.serialized) struct NeedKeysProbeTests {
    @Observable final class Typed {
        var text = ""
        var sent: [String] = []
    }

    /// A reply field inside a list that takes Needs you's keys.
    struct Probe: View {
        let model: TodayModel
        let needs: [Need]
        let later: SendLater
        let typed: Typed
        @State private var holding: Need?

        var body: some View {
            VStack(alignment: .leading) {
                ReplyField(placeholder: "Answer", text: Binding(get: { typed.text }, set: { typed.text = $0 }),
                           sendHelp: "Send", takesFocus: true) { typed.sent.append(typed.text) }
                Spacer()
            }
            .modifier(NeedKeys(model: model, needs: needs, later: later, holding: $holding))
            .environment(later)
        }
    }

    private func board() throws -> TodaySnapshot {
        let json = """
        {"date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
         "in_progress": [], "done_today": [], "warnings": [], "me": {"id": "owner", "name": "Owner"},
         "cards": [{"id": "D-1", "what": "Pick the export name", "options": ["Short (Recommended)", "Long"]},
                   {"id": "D-2", "what": "Pick the import name", "options": ["Short (Recommended)", "Long"]}]}
        """
        return try JSONDecoder().decode(TodaySnapshot.self, from: Data(json.utf8))
    }

    private func window(_ view: some View) -> NSWindow {
        let window = NSWindow(contentRect: CGRect(x: -20000, y: -20000, width: 600, height: 400), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view.frame(width: 600, height: 400))
        window.alphaValue = 0
        window.orderBack(nil)
        window.makeKey()
        settle()
        return window
    }

    private func settle() {
        RunLoop.main.run(until: Date().addingTimeInterval(0.25))
    }

    /// The text view the reply field edits with, once it holds the keyboard.
    private func focusField(in window: NSWindow) -> Bool {
        func find(_ view: NSView) -> NSView? {
            if view is NSTextField || view is NSTextView { return view }
            return view.subviews.lazy.compactMap(find).first
        }
        guard let field = window.contentView.flatMap(find) else { return false }
        window.makeFirstResponder(field)
        settle()
        return NeedKeys.typing()
    }

    private func press(_ characters: String, code: UInt16 = 0, _ flags: NSEvent.ModifierFlags = [], in window: NSWindow) {
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            let event = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags,
                                         timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                         context: nil, characters: characters, charactersIgnoringModifiers: characters,
                                         isARepeat: false, keyCode: code)!
            window.sendEvent(event)
        }
        settle()
    }

    @Test func typingInAReplyFieldIsTheFieldsAndReturnSendsIt() throws {
        let model = TodayModel()
        let board = try board()
        model.snapshot = board
        let later = SendLater()
        let typed = Typed()
        let window = window(Probe(model: model, needs: Need.all(board), later: later, typed: typed))
        defer { window.close() }
        try #require(focusField(in: window), "the reply field holds the keyboard")
        for character in "ok just wait" { press(String(character), in: window) }
        #expect(typed.text == "ok just wait", "J, K and Space reach the field: \(typed.text)")
        #expect(model.openNeed == nil, "no list key moved while typing")
        press("\r", code: 36, in: window)
        #expect(typed.sent == ["ok just wait"], "Return sends the reply, it doesn't close the ask")
        #expect(model.openNeed == nil && later.waiting == nil)

        typed.text = "use the long name"
        model.openNeed = "D-1"
        model.chosenNeed = "D-1"
        try #require(focusField(in: window))
        press("\r", code: 36, .command, in: window)
        #expect(typed.sent.last == "use the long name", "⌘Return sends the typed words")
        #expect(later.waiting == nil, "not the picked option")
    }

    @Test func commandReturnAnswersOnlyARowTheOwnerChose() throws {
        let model = TodayModel()
        let board = try board()
        model.snapshot = board
        let needs = Need.all(board)
        // After an answer the next ask opens by itself: it is open, but not chosen.
        model.openNeed = "D-2"
        #expect(NeedChoice.picked(needs[1], in: board, picks: [:], chosen: model.chosenNeed) == nil,
                "a row that opened by itself sends nothing")
        #expect(NeedChoice.picked(needs[1], in: board, picks: [:], chosen: "D-1") == nil, "nor does the row he left")
        #expect(NeedChoice.picked(needs[1], in: board, picks: [:], chosen: "D-2")?.label == "Short (Recommended)")
    }
}
