import AppKit
import SwiftUI
import Testing
@testable import Loom

/// A picked value the view under test watches, as it watches the app's own models.
@MainActor @Observable private final class Pick<Value> {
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

    /// ↓ and ↑ walk the sidebar's places once it has the keyboard, and the page follows.
    @Test func sidebarArrowsWalkThePlaces() async {
        let model = TodayModel()
        let keys = KeyHost(SidebarView(model: model), width: 240)
        keys.window.makeFirstResponder(keys.host)
        // A click on Today gives the sidebar the keyboard.
        keys.click(x: 60, y: 67)
        #expect(model.page == .today)
        keys.press(.down)
        await keys.settleQueue()
        #expect(model.page == .work)
        keys.press(.down)
        await keys.settleQueue()
        #expect(model.page == .room)
        keys.press(.up)
        await keys.settleQueue()
        #expect(model.page == .work)
        keys.close()
    }

    /// Needs you: ↓ and J open the next ask, ↑ and K the one before, Return closes and opens the one the keys are on.
    @Test func needsYouArrowsAndReturn() throws {
        let model = TodayModel()
        let board = try Self.board(cards: [Self.ask("D-1", "Rename the module?"), Self.ask("D-2", "Ship the release?")])
        model.snapshot = board
        let keys = KeyHost(NeedList(model: model, needs: Need.all(board)), width: 700)
        keys.window.makeFirstResponder(keys.host)
        keys.settle()
        #expect(model.openNeed == "D-1")
        keys.press(.down)
        keys.settle()
        #expect(model.openNeed == "D-2")
        keys.press(.return)
        keys.settle()
        #expect(model.openNeed == nil)
        keys.press(.return)
        keys.settle()
        #expect(model.openNeed == "D-2")
        keys.press(.up)
        keys.settle()
        #expect(model.openNeed == "D-1")
        keys.press(.character("j"))
        keys.settle()
        #expect(model.openNeed == "D-2")
        keys.press(.character("k"))
        keys.settle()
        #expect(model.openNeed == "D-1")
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
