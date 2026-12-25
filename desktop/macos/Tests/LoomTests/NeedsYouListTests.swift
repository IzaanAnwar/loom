import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Today lists each thing once: an ask a Needs-you row stands for is left out, and only when that read came in.
@MainActor @Suite struct NeedsYouListTests {
    private func board() throws -> TodaySnapshot {
        let json = """
        {"date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
         "in_progress": [], "done_today": [], "warnings": [], "me": {"id": "owner", "name": "Owner"},
         "cards": [{"id": "D-1", "what": "Ready to merge app#41"}, {"id": "D-2", "what": "Pick the export name"}]}
        """
        return try JSONDecoder().decode(TodaySnapshot.self, from: Data(json.utf8))
    }

    @Test func anAskARowStandsForIsListedOnce() throws {
        var board = try board()
        board.needsYou = ["rows": [["id": "app#41", "kind": "merge", "what": "Merge app#41"]], "hidden": ["D-1"]]
        #expect(Need.all(board).map(\.id) == ["D-2", "app#41"], "Decide comes before Approve")
        #expect(board.needsYouCount == 2)
    }

    @Test func withoutANeedsYouReadNoAskIsLeftOut() throws {
        let board = try board()
        #expect(Set(Need.all(board).map(\.id)) == ["D-1", "D-2"])
        #expect(board.needsYouCount == 2)
    }

    @Test func theCountIsLoomsOwn() throws {
        var board = try board()
        board.needsYou = ["rows": [], "count": 5, "hidden": []]
        #expect(board.needsYouCount == 5, "the number loom now says, not the cards counted again")
    }

    @Test func needsComeInDecideDoAndApprove() throws {
        var board = try board()
        board.needsYou = [
            "rows": [
                ["id": "app#41", "kind": "merge", "section": "approve", "what": "Merge app#41"],
                ["id": "D-1", "kind": "task", "section": "do", "what": "Sign the contract"],
                ["id": "D-2", "kind": "decision", "section": "decide", "what": "Pick the export name"],
            ],
            "count": 3,
            "hidden": [],
        ]
        let needs = Need.all(board)
        #expect(needs.map(\.id) == ["D-2", "D-1", "app#41"])
        #expect(needs.map { $0.section(in: board) } == [.decide, .chores, .approve])
        #expect(Need.Section.chores.heading(4) == "4 to do")
    }

    @Test func keysPickTheRowsButtonsInOrder() throws {
        var board = try board()
        let actions: JSON = [
            ["label": "Done", "op": "decision.answer", "args": ["id": "D-1", "answer": "Done"]],
            ["label": "Remind me", "op": "needs_you.remind", "args": ["id": "D-1", "hours": 24]],
            ["label": "Wipe", "op": "work.delete", "args": ["id": "D-1"]],
        ]
        board.needsYou = ["rows": [["id": "D-1", "section": "do", "actions": actions]], "hidden": []]
        let chore = try #require(Need.all(board).first { $0.id == "D-1" })
        #expect(NeedChoice.of(chore, in: board).map(\.label) == ["Done", "Remind me"], "only the row's allowed buttons")
        let question = try #require(Need.all(board).first { $0.id == "D-2" })
        #expect(NeedChoice.of(question, in: board).isEmpty, "an ask with no options has nothing to pick")
    }

    @Test func prodAndSecurityComeFirstWhateverTheirSection() throws {
        var board = try board()
        board.needsYou = [
            "rows": [
                ["id": "D-2", "kind": "decision", "section": "decide", "stakes": "normal", "what": "Pick the export name"],
                ["id": "app#41", "kind": "merge", "section": "approve", "stakes": "prod", "what": "Merge app#41"],
            ],
            "count": 2,
            "hidden": ["D-1"],
        ]
        #expect(Need.all(board).map(\.id) == ["app#41", "D-2"], "a prod merge before an ordinary question")
    }

    @Test func aRowShownWithoutButtonsTakesNoKeys() throws {
        var board = try board()
        board.cards = [["id": "D-2", "what": "Pick the export name", "options": ["Short", "Long"]]]
        board.needsYou = ["rows": [["id": "D-2", "section": "decide", "state": "not_ready", "actions": []]], "hidden": []]
        let held = try #require(Need.all(board).first { $0.id == "D-2" })
        #expect(NeedChoice.of(held, in: board).isEmpty, "no key answers a row Needs you holds back")
    }

    @Test func returnOpensARowAndCommandReturnSendsItsAnswer() {
        let none: EventModifiers = []
        #expect(NeedKey.of(key: .return, characters: "\r", modifiers: none) == .toggle, "Return opens or closes")
        #expect(NeedKey.of(key: .return, characters: "\r", modifiers: .command) == .recommended)
        #expect(NeedKey.of(key: .return, characters: "\r", modifiers: .option) == nil)
        #expect(NeedKey.of(key: .downArrow, characters: "", modifiers: none) == .move(1))
        #expect(NeedKey.of(key: .upArrow, characters: "", modifiers: none) == .move(-1))
        #expect(NeedKey.of(key: "j", characters: "j", modifiers: none) == .move(1), "J and K stay beside the arrows")
        #expect(NeedKey.of(key: "k", characters: "k", modifiers: none) == .move(-1))
        #expect(NeedKey.of(key: "2", characters: "2", modifiers: none) == .pick(1))
        #expect(NeedKey.of(key: "j", characters: "j", modifiers: .command) == nil, "⌘J is the menu's, not a move")
    }

    @Test func anAnswerWaitsForUndo() async {
        let later = SendLater()
        var sent: [String] = []
        later.send(id: "D-1", words: "Approve") { sent.append("D-1") }
        #expect(later.waiting?.id == "D-1")
        #expect(later.undo())
        #expect(later.waiting == nil && !later.undo())
        later.send(id: "D-2", words: "Done") { sent.append("D-2") }
        later.flush()
        for _ in 0..<50 where sent.isEmpty { await Task.yield() }
        #expect(sent == ["D-2"], "undone never goes; flushed goes at once")
    }
}
