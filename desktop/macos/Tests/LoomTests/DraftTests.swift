import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// The one owner of an answer: each rule of `Drafts`, and the cases a review found broken.
@MainActor @Suite struct DraftTests {
    /// A question (D-2, "Long" recommended), a merge gate with no Touch ID (G-1) and a prod gate with it (P-1).
    private func board(ask: String = "Which name?") throws -> TodaySnapshot {
        let json = """
        {"date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
         "in_progress": [], "done_today": [], "warnings": [], "me": {"id": "owner", "name": "Owner"},
         "cards": [{"id": "D-2", "what": "Pick the export name", "ask": "\(ask)",
                    "options": ["Short", "Long (Recommended)", "Keep"]},
                   {"id": "G-1", "what": "Merge app#41", "ask": "May I merge?", "gate_for": "merge",
                    "options": ["Approve", "Not yet"]},
                   {"id": "P-1", "what": "Release api v2", "ask": "May I release?", "gate_for": "prod",
                    "options": ["Approve", "Not yet"]}]}
        """
        var board = try JSONDecoder().decode(TodaySnapshot.self, from: Data(json.utf8))
        func answers(_ id: String, _ labels: [String], touchID: Bool = false) -> JSON {
            .array(labels.map { ["label": .string($0), "op": "decision.answer", "touch_id": .bool(touchID),
                                 "args": ["id": .string(id), "answer": .string($0)]] })
        }
        board.needsYou = [
            "rows": [
                ["id": "D-2", "kind": "decision", "section": "decide", "state": "ready",
                 "actions": answers("D-2", ["Short", "Long", "Keep"])],
                ["id": "G-1", "kind": "gate", "section": "approve", "state": "ready", "actions": answers("G-1", ["Approve"])],
                ["id": "P-1", "kind": "gate", "section": "approve", "state": "ready",
                 "actions": answers("P-1", ["Approve"], touchID: true)],
            ],
            "hidden": [],
        ]
        return board
    }

    /// Drafts for `board`, recording what loom is sent.
    private final class Sent {
        var answers: [(id: String, choice: NeedChoice)] = []
    }

    private func drafts(_ board: TodaySnapshot) -> (Drafts, Sent) {
        let drafts = Drafts()
        let sent = Sent()
        drafts.deliver = { id, choice in
            sent.answers.append((id, choice))
            return true
        }
        drafts.see(Need.all(board))
        return (drafts, sent)
    }

    private func need(_ id: String, _ board: TodaySnapshot) throws -> Need {
        try #require(Need.all(board).first { $0.id == id })
    }

    private func settle() async {
        for _ in 0..<20 { await Task.yield() }
    }

    @Test func wordsWinWhereverTheKeyboardIs() async throws {
        let board = try board()
        let (drafts, sent) = drafts(board)
        let question = try need("D-2", board)
        drafts.choose("D-2")
        drafts.setWords("D-2", "use both names")
        // "Show more" was clicked mid-reply: the keyboard left the field, ⌘Return comes from the list.
        #expect(drafts.submit(question, in: board, byKey: true))
        #expect(drafts.waiting?.choice.label == "use both names" && drafts.waiting?.choice.isWords == true)
        #expect(drafts["D-2"].words == "use both names", "words stay until they are sent")
        drafts.flush()
        await settle()
        #expect(sent.answers.map(\.choice.label) == ["use both names"])
        #expect(drafts["D-2"].words == nil, "sent words leave the reply")
    }

    @Test func typedWordsReplaceAPickThatWaits() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let question = try need("D-2", board)
        drafts.choose("D-2")
        #expect(drafts.submit(question, in: board, byKey: true))
        #expect(drafts.waiting?.choice.label == "Long", "the recommended option, picked, waits")
        drafts.setWords("D-2", "neither, call it export")
        #expect(drafts.submit(question, in: board, byKey: true))
        #expect(drafts.waiting?.choice.label == "neither, call it export", "the words replace the waiting pick")
    }

    @Test func aDifferentAnswerReplacesTheWaitingOneAndTheSameDoesNothing() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let question = try need("D-2", board)
        let keep = try #require(NeedChoice.option(2, of: question, in: board))
        let long = try #require(NeedChoice.option(1, of: question, in: board))
        #expect(drafts.send(long, for: "D-2"))
        #expect(!drafts.send(long, for: "D-2"), "the same answer again does nothing")
        #expect(drafts.send(keep, for: "D-2"))
        #expect(drafts.waiting?.choice.label == "Keep")
    }

    @Test func anAnswerOnAnotherRowSendsTheWaitingOneNow() async throws {
        let board = try board()
        let (drafts, sent) = drafts(board)
        let long = try #require(NeedChoice.option(1, of: try need("D-2", board), in: board))
        let approve = try #require(NeedChoice.answer("Approve", of: try need("G-1", board), in: board))
        drafts.send(long, for: "D-2")
        drafts.send(approve, for: "G-1")
        await settle()
        #expect(sent.answers.map(\.id) == ["D-2"])
        #expect(drafts.waiting?.id == "G-1")
    }

    @Test func aRewordedAskDropsItsPickAndWaitingAnswerButKeepsTheWords() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let question = try need("D-2", board)
        drafts.choose("D-2")
        drafts.pick("D-2", 2)
        #expect(drafts.submit(question, in: board, byKey: true))
        #expect(drafts.waiting?.choice.args["seen"]["ask"].string == "Which name?", "the answer carries what he read")
        drafts.setWords("D-2", "half typed")
        drafts.see(Need.all(try self.board(ask: "Which name, short or long?")))
        let draft = drafts["D-2"]
        #expect(draft.pick == nil && draft.waiting == nil && draft.changed, "the card says the question changed")
        #expect(draft.words == "half typed")
        #expect(!drafts.submit(question, in: board, byKey: true) || drafts.waiting?.choice.isWords == true,
                "nothing old is sent: only his words")
    }

    @Test func touchIDIsTheRowsOwnNotWhetherItIsAGate() async throws {
        let board = try board()
        let (drafts, sent) = drafts(board)
        // A click on a merge gate's Approve, which takes no Touch ID, waits for Undo like any answer.
        let merge = try #require(NeedChoice.answer("Approve", of: try need("G-1", board), in: board))
        drafts.send(merge, for: "G-1")
        await settle()
        #expect(sent.answers.isEmpty && drafts.waiting?.id == "G-1")
        drafts.undo()
        // A prod gate's Approve takes Touch ID, which is its own confirmation: it goes at once.
        let prod = try #require(NeedChoice.answer("Approve", of: try need("P-1", board), in: board))
        drafts.send(prod, for: "P-1")
        await settle()
        #expect(sent.answers.map(\.id) == ["P-1"] && drafts.waiting == nil)
    }

    @Test func keysWaitUntilHeChoosesTheRowAndStayAfterUndo() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let question = try need("D-2", board)
        // The row opened by itself after an answer: no key acts on it.
        #expect(!drafts.submit(question, in: board, byKey: true))
        drafts.pick("D-2", 0, byKey: true)
        #expect(drafts["D-2"].pick == 1, "keys 1-3 wait too")
        let short = try #require(NeedChoice.option(0, of: question, in: board))
        #expect(!drafts.send(short, for: "D-2", byKey: true))
        drafts.choose("D-2")
        #expect(drafts.submit(question, in: board, byKey: true))
        #expect(drafts.undo())
        #expect(drafts.submit(question, in: board, byKey: true), "after Undo he is still on the row")
    }

    @Test func commandReturnNeverApproves() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        for id in ["G-1", "P-1"] {
            drafts.choose(id)
            drafts.pick(id, 0)
            #expect(!drafts.submit(try need(id, board), in: board, byKey: true), "\(id): approving takes its button")
        }
        #expect(drafts.waiting == nil)
    }

    @Test func applyOnTheSheetSurvivesTheSheetClosingFirst() throws {
        let (drafts, _) = drafts(try board())
        let apply = NeedChoice(label: "Apply capacity.laptop_builders = 2", op: .needsYouApply, args: ["id": "D-9"],
                               confirm: .init(title: "Apply capacity.laptop_builders?", message: "0 to 2"))
        drafts.send(apply, for: "D-9")
        let pending = try #require(drafts.confirming)
        drafts.confirming = nil
        drafts.confirmed(pending)
        #expect(drafts.waiting?.choice.op == .needsYouApply, "the setting waits for Undo like any answer")
    }
}

/// A reply typed in the real list, driven by key events in a window nobody sees.
@MainActor @Suite(.serialized) struct NeedListReplyTests {
    @Test func typingAReplyInTheListIsTheFieldsAndReturnSendsIt() throws {
        let json = """
        {"date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
         "in_progress": [], "done_today": [], "warnings": [], "me": {"id": "owner", "name": "Owner"},
         "cards": [{"id": "D-1", "what": "Pick the export name", "ask": "Which name?", "options": ["Short", "Long"]}]}
        """
        let board = try JSONDecoder().decode(TodaySnapshot.self, from: Data(json.utf8))
        let model = TodayModel()
        model.snapshot = board
        let needs = Need.all(board)
        model.openNeed = "D-1"
        model.drafts.setWords("D-1", "")
        let view = NeedList(model: model, needs: needs)
            .modifier(NeedKeys(model: model, needs: needs, holding: .constant(nil)))
            .frame(width: 700, height: 500, alignment: .topLeading)
        let window = NSWindow(contentRect: CGRect(x: -20000, y: -20000, width: 700, height: 500), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
        window.alphaValue = 0
        window.orderBack(nil)
        window.makeKey()
        defer { window.close() }
        settle()
        func find(_ view: NSView) -> NSView? {
            if view is NSTextView || view is NSTextField { return view }
            return view.subviews.lazy.compactMap(find).first
        }
        let field = try #require(window.contentView.flatMap(find), "the reply field is in the list")
        window.makeFirstResponder(field)
        settle()
        #expect(NeedKeys.typing(in: window))
        for character in "ok just wait" { press(String(character), in: window) }
        #expect(model.drafts["D-1"].words == "ok just wait", "J, K and Space reach the field")
        #expect(model.openNeed == "D-1", "no list key acted while typing")
        press("\r", code: 36, in: window)
        #expect(model.drafts.waiting?.choice.label == "ok just wait", "Return sends the reply")
        #expect(model.openNeed == "D-1", "and doesn't close the ask")
    }

    private func settle() {
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
    }

    private func press(_ characters: String, code: UInt16 = 0, in window: NSWindow) {
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            let event = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [],
                                         timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                         context: nil, characters: characters, charactersIgnoringModifiers: characters,
                                         isARepeat: false, keyCode: code)!
            window.sendEvent(event)
        }
        settle()
    }
}
