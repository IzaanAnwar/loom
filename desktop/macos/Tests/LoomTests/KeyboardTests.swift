import AppKit
import SwiftUI
import Testing
@testable import Loom

/// A picked value the view under test watches, as it watches the app's own models.
@MainActor @Observable final class Pick<Value> {
    var value: Value
    init(_ value: Value) { self.value = value }
}

/// The keys a user presses on each list, palette and panel, sent as real key events to the views in a window.
@MainActor @Suite(.serialized)
struct KeyboardTests {
    static func board(cards: [JSON]) throws -> TodaySnapshot {
        let json: JSON = [
            "date": "2026-12-24", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "owner", "name": "Sam"],
            "cards": .array(cards),
        ]
        return try JSONDecoder().decode(TodaySnapshot.self, from: JSONEncoder().encode(json))
    }

    static func ask(_ id: String, _ what: String, options: [String] = ["Ship it", "Wait"]) -> JSON {
        JSON.args([
            "id": .string(id), "kind": "decision", "what": .string(what), "headline": .string(what), "ask": .string(what),
            "options": .array(options.map(JSON.string)), "session_name": "Kai", "opened_at": "2026-12-20T10:00:00Z",
            "needs_proof": ["approve": false, "drop": false],
        ])
    }

    @Test func stepHoldsAtTheEndsAndStartsAtTheFirst() {
        let ids = ["a", "b", "c"]
        #expect(KeyList<String>.step(ids, from: nil, by: 1) == "a")
        #expect(KeyList<String>.step(ids, from: nil, by: -1) == "c")
        #expect(KeyList<String>.step(ids, from: "a", by: 1) == "b")
        #expect(KeyList<String>.step(ids, from: "c", by: 1) == "c")
        #expect(KeyList<String>.step(ids, from: "a", by: -1) == "a")
        #expect(KeyList<String>.step([], from: nil, by: 1) == nil)
    }

    /// In the window: ↓ in the sidebar opens the next place and the keys stay in the sidebar, so the next ↓ opens
    /// the place after it. → moves the keyboard into the page, and ↓ then belongs to the page.
    @Test func sidebarKeepsTheKeysUntilTheyMoveIntoThePage() async throws {
        let model = try PageShotsTests.model()
        model.shell.grouping = .status
        model.shell.layout = .list
        model.shell.sidebarShown = true
        let keys = KeyHost(WorkspaceView(model: model).escapeStaysInWindow(), width: 1100, height: 700)
        keys.window.makeFirstResponder(keys.host)
        model.page = .work
        keys.settle()
        // A click on Today gives the sidebar the keyboard; the window's bar sits above the rows, so look down for it.
        for y in stride(from: 30, through: 260, by: 6) where model.page != .today {
            keys.click(x: 60, y: CGFloat(y))
            await keys.settleQueue()
        }
        #expect(model.page == .today)
        #expect(model.shell.keysInSidebar)
        keys.press(.down)
        await keys.settleQueue()
        #expect(model.page == .work)
        #expect(model.shell.keysInSidebar, "Work opened, and the keys stayed in the sidebar")
        keys.press(.down)
        await keys.settleQueue()
        #expect(model.page == .room, "the second ↓ went to the sidebar, not to Work")
        keys.press(.up)
        await keys.settleQueue()
        #expect(model.page == .work)
        keys.press(.right)
        await keys.settleQueue()
        #expect(!model.shell.keysInSidebar, "→ moved the keyboard into Work")
        keys.press(.down)
        await keys.settleQueue()
        #expect(model.page == .work, "↓ now moves in Work's list")
        keys.close()
    }

    /// Typing in a field inside a key list: Space, the arrows and Return all stay with the field.
    @Test func aFieldInsideAKeyListKeepsWhatIsTyped() {
        let text = Pick("")
        let opened = Pick(0)
        let picked = Pick<String?>(nil)
        let keys = KeyHost(TypingList(text: text, opened: opened, picked: picked), width: 500, height: 300)
        keys.window.makeFirstResponder(keys.host)
        keys.focusTextField()
        #expect(keys.textHasKeys)
        keys.type("ok just wait")
        keys.press(.down)
        keys.press(.up)
        keys.press(.return)
        keys.settle()
        #expect(text.value == "ok just wait")
        #expect(opened.value == 0 && picked.value == nil, "the list took none of the keys")
        keys.close()
    }

    /// A list that takes the keyboard when it appears leaves it with a field someone is typing in.
    @Test func aListAppearingNeverTakesTheKeysFromAField() async {
        let text = Pick("")
        let shown = Pick(false)
        let keys = KeyHost(AppearingList(text: text, shown: shown), width: 500, height: 300)
        keys.window.makeFirstResponder(keys.host)
        keys.focusTextField()
        keys.type("ok")
        shown.value = true
        keys.settle()
        await keys.settleQueue()
        #expect(keys.textHasKeys, "the field kept the keyboard")
        keys.type(" wait")
        keys.settle()
        #expect(text.value == "ok wait")
        keys.close()
    }

    /// An ask's options: a click gives them the keyboard, ↓ and ↑ move the pick and hold at the ends.
    @Test func askOptionsArrowsPick() {
        let pick = Pick<Int?>(nil)
        let binding = Binding(get: { pick.value }, set: { pick.value = $0 })
        let keys = KeyHost(AskOptions(options: ["One", "Two", "Three"], descriptions: [], picked: binding), width: 500)
        keys.window.makeFirstResponder(keys.host)
        keys.click(x: 40, y: 15)
        #expect(pick.value == 0)
        keys.press(.down)
        #expect(pick.value == 1)
        keys.press(.down)
        #expect(pick.value == 2)
        keys.press(.down)
        #expect(pick.value == 2)
        keys.press(.up)
        #expect(pick.value == 1)
        keys.close()
    }

    /// ⌘K's palette: ↓ moves, Return runs the line, Esc closes it and the window never sees the Esc.
    @Test func paletteArrowsReturnAndEscape() {
        let model = TodayModel()
        model.search = true
        let keys = KeyHost(SearchPalette(model: model).escapeStaysInWindow())
        keys.settle(0.4)
        keys.focusTextField()
        keys.press(.down)
        keys.press(.return)
        keys.settle()
        // Return opened the line the keys were on, which closes search.
        #expect(!model.search)
        model.search = true
        keys.settle(0.4)
        keys.press(.escape)
        keys.settle()
        #expect(!model.search)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// The menu bar panel: ↓ lands on the first ask and Return opens that ask, not just Today.
    @Test func menuBarPanelArrowsAndReturn() throws {
        let model = TodayModel()
        model.snapshot = try Self.board(cards: [Self.ask("D-1", "Rename the module?"), Self.ask("D-2", "Ship the release?")])
        let keys = KeyHost(MenuBarPanel(model: model, free: 50_000_000_000, floor: 8), width: MenuBarPanel.width, height: 400)
        keys.window.makeFirstResponder(keys.host)
        keys.settle()
        keys.press(.down)
        keys.press(.down)
        keys.press(.return)
        keys.settle()
        #expect(model.wantedAsk == "D-2" || model.openNeed == "D-2")
        keys.close()
    }

    /// A segmented control: → and ← move the thumb.
    @Test func segmentsArrows() async {
        let pick = Pick("a")
        let binding = Binding(get: { pick.value }, set: { pick.value = $0 })
        let keys = KeyHost(Segments(selection: binding, options: [("a", "A"), ("b", "B"), ("c", "C")]), width: 300, height: 60)
        keys.window.makeFirstResponder(keys.host)
        keys.click(x: 14, y: 14)
        keys.press(.right)
        await keys.settleQueue()
        #expect(pick.value == "b")
        keys.press(.left)
        await keys.settleQueue()
        #expect(pick.value == "a")
        keys.close()
    }
}

/// A reply field above three rows, all in one key list, as an ask's card holds one.
private struct TypingList: View {
    let text: Pick<String>
    let opened: Pick<Int>
    let picked: Pick<String?>

    var body: some View {
        VStack(alignment: .leading) {
            TextField("Reply", text: Binding(get: { text.value }, set: { text.value = $0 })).frame(width: 300)
            ForEach(["a", "b", "c"], id: \.self) { Text($0) }
        }
        .keyList(["a", "b", "c"], current: picked.value, label: "Rows", clickFocuses: false) { picked.value = $0 } open: { _ in
            opened.value += 1
        }
    }
}

/// A field, and a list that appears under it and asks for the keyboard.
private struct AppearingList: View {
    let text: Pick<String>
    let shown: Pick<Bool>

    var body: some View {
        VStack(alignment: .leading) {
            TextField("Note", text: Binding(get: { text.value }, set: { text.value = $0 })).frame(width: 300)
            if shown.value {
                VStack { Text("one"); Text("two") }
                    .keyList(["one", "two"], current: nil, label: "Rows", takesFocus: true) { _ in }
            }
        }
    }
}
