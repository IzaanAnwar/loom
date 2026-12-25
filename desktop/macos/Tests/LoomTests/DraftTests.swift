import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// The one owner of an answer: each rule of `Drafts`, the cases a review found broken, and what the old tests held.
@MainActor @Suite struct DraftTests {
    /// A question (D-2), a merge gate with no Touch ID (G-1), a prod gate with it (P-1) and an ask on hold (H-1).
    private func board(ask: String = "Which name?", situation: String = "Two names ship", cards: [String]? = nil) throws -> TodaySnapshot {
        let all = """
        {"id": "D-2", "what": "Pick the export name", "ask": "\(ask)", "options": ["Short", "Long (Recommended)", "Keep"],
         "descriptions": ["Ships the short name", "", ""], "situation": "\(situation)", "why": "the export waits",
         "why_given": true},
        {"id": "G-1", "what": "Merge app#41", "ask": "May I merge?", "gate_for": "merge", "options": ["Approve", "Not yet"]},
        {"id": "P-1", "what": "Release api v2", "ask": "May I release?", "gate_for": "prod", "options": ["Approve", "Not yet"]},
        {"id": "H-1", "what": "Pick a colour", "ask": "Red or blue?", "options": ["Red (Recommended)", "Blue"]}
        """
        let json = """
        {"date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
         "in_progress": [], "done_today": [], "warnings": [], "me": {"id": "owner", "name": "Owner"}, "cards": [\(all)]}
        """
        var board = try JSONDecoder().decode(TodaySnapshot.self, from: Data(json.utf8))
        func answers(_ id: String, _ labels: [String], touchID: Bool = false) -> JSON {
            .array(labels.map { ["label": .string($0), "op": "decision.answer", "touch_id": .bool(touchID),
                                 "args": ["id": .string(id), "answer": .string($0)]] })
        }
        let hold: JSON = .array([["label": "Off hold", "op": "needs_you.hold", "args": ["id": "H-1", "off": true]]])
        board.needsYou = [
            "rows": [
                ["id": "D-2", "kind": "decision", "section": "decide", "state": "ready",
                 "actions": answers("D-2", ["Short", "Long", "Keep"])],
                ["id": "G-1", "kind": "gate", "section": "approve", "state": "ready", "actions": answers("G-1", ["Approve"])],
                ["id": "P-1", "kind": "gate", "section": "approve", "state": "ready",
                 "actions": answers("P-1", ["Approve"], touchID: true)],
                ["id": "H-1", "kind": "decision", "section": "decide", "state": "on_hold", "hold": "after the sale",
                 "actions": hold],
            ],
            "hidden": [],
        ]
        if let cards { board.cards = board.cards.filter { cards.contains($0["id"].text) } }
        return board
    }

    /// What loom is sent; `accepts` false refuses everything, as a declined Touch ID or a failed write does.
    private final class Sent {
        var answers: [(id: String, choice: NeedChoice)] = []
        var accepts = true
        var told: [String] = []
    }

    private func drafts(_ board: TodaySnapshot) -> (Drafts, Sent) {
        let drafts = Drafts()
        let sent = Sent()
        drafts.deliver = { id, choice in
            sent.answers.append((id, choice))
            return sent.accepts
        }
        drafts.tell = { sent.told.append($0) }
        drafts.see(Need.all(board))
        return (drafts, sent)
    }

    private func need(_ id: String, _ board: TodaySnapshot) throws -> Need {
        try #require(Need.all(board).first { $0.id == id })
    }

    private func settle() async {
        for _ in 0..<20 { await Task.yield() }
    }

    // Each rule, in the order they were set.

    @Test func nothingIsPickedForHimAndNothingPickedSendsNothing() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let question = try need("D-2", board)
        #expect(drafts["D-2"].pick == nil, "the recommended option is only marked")
        #expect(drafts.sending(question, in: board) == nil, "Send is off")
        drafts.pick("D-2", 0)
        #expect(drafts.sending(question, in: board)?.label == "Short")
    }

    @Test func sendSaysWhatGoesAndWordsWinOverAPick() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let question = try need("D-2", board)
        drafts.pick("D-2", 2)
        drafts.setWords("D-2", "  ")
        #expect(drafts.sending(question, in: board)?.label == "Keep", "blank words are no reply")
        drafts.setWords("D-2", "use both names")
        let choice = try #require(drafts.sending(question, in: board))
        // A click on Send with words typed sends the words, not the pick (the review's fourth finding).
        #expect(choice.isWords && choice.label == "use both names")
        drafts.send(choice, for: "D-2")
        #expect(drafts.waiting?.choice.label == "use both names")
        #expect(drafts["D-2"].words == "use both names", "words stay until they are sent")
    }

    @Test func anEmptyReplySendsNothingEvenWithAPick() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let question = try need("D-2", board)
        drafts.pick("D-2", 1)
        drafts.setWords("D-2", "")
        #expect(!drafts.sendWords(question), "Return in an empty reply")
        drafts.setWords("D-2", " \n ")
        #expect(!drafts.sendWords(question))
        #expect(drafts.waiting == nil)
    }

    @Test func onlyAQuestionTakesKeysAndCommandReturnIsNoListKey() throws {
        let board = try board()
        let asks = Dictionary(uniqueKeysWithValues: Need.all(board).compactMap(\.ask).map { ($0.id, $0) })
        #expect(NeedList.asksQuestion(try #require(asks["D-2"]), in: board))
        for id in ["G-1", "P-1", "H-1"] {
            #expect(!NeedList.asksQuestion(try #require(asks[id]), in: board), "\(id): keys 1-3 do nothing")
        }
        #expect(NeedKey.of(key: .return, characters: "\r", modifiers: .command) == nil, "⌘Return is the Send button's")
        #expect(NeedKey.of(key: .return, characters: "\r", modifiers: []) == .toggle)
    }

    @Test func aRowThatDoesntOfferAnAnswerSendsNothing() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        let held = try need("H-1", board)
        // A held ask offers only Off hold: no option of it goes, whatever was picked (the fifth finding).
        drafts.pick("H-1", 0)
        #expect(drafts.sending(held, in: board) == nil)
        #expect(NeedChoice.answer("Red", of: held, in: board) == nil)
        #expect(NeedChoice.answer("Reject", of: try need("G-1", board), in: board) == nil, "not among the gate's buttons")
        #expect(drafts.sending(try need("G-1", board), in: board) == nil, "a gate has no Send until he types")
    }

    @Test func anAnswerFromTheMenuBarGoesTheOneWay() throws {
        let model = TodayModel()
        model.snapshot = try board()
        #expect(model.answerFromOutside("G-1", "Approve"))
        let waiting = try #require(model.drafts.waiting, "it waits for Undo like a click in the list")
        #expect(waiting.id == "G-1" && waiting.choice.args["seen"]["ask"].string == "May I merge?")
        #expect(!model.answerFromOutside("H-1", "Red"), "a held ask: the caller only opens it")
        model.drafts.undo()
    }

    @Test func seenCarriesAllHeRead() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        drafts.pick("D-2", 0)
        drafts.send(try #require(drafts.sending(try need("D-2", board), in: board)), for: "D-2")
        let seen = try #require(drafts.waiting).choice.args["seen"]
        #expect(seen["ask"].string == "Which name?")
        #expect(seen["options"].array.map(\.text) == ["Short", "Long (Recommended)", "Keep"])
        #expect(seen["does"].array.map(\.text) == ["Ships the short name", "", ""])
        #expect(seen["situation"].string == "Two names ship" && seen["why"].string == "the export waits")
    }

    @Test func quittingSendsTheWaitingAnswerAndNamesWhatIsLeft() async throws {
        let board = try board()
        let (drafts, sent) = drafts(board)
        #expect(!drafts.unsettled)
        drafts.send(try #require(NeedChoice.answer("Approve", of: try need("G-1", board), in: board)), for: "G-1")
        drafts.setWords("D-2", "half typed")
        #expect(drafts.unsettled)
        sent.accepts = false
        let left = await drafts.settle()
        #expect(sent.answers.map(\.id) == ["G-1"], "he pressed Send, so it goes now")
        #expect(left == ["“Approve” for G-1 wasn’t sent", "Your reply to D-2 isn’t sent"])
    }

    @Test func anAskAnsweredElsewhereLosesItsDraftAndSaysSoOnceForWords() async throws {
        let board = try board()
        let (drafts, sent) = drafts(board)
        drafts.send(try #require(NeedChoice.answer("Approve", of: try need("G-1", board), in: board)), for: "G-1")
        drafts.setWords("D-2", "half typed")
        let gone = try self.board(cards: ["P-1", "H-1"])
        drafts.see(Need.all(gone))
        drafts.see(Need.all(gone))
        #expect(drafts.waiting == nil && drafts.all["D-2"] == nil)
        #expect(sent.told == ["Your reply to D-2 wasn’t sent: it was answered elsewhere or is gone"])
        drafts.flush()
        await settle()
        #expect(sent.answers.isEmpty, "the dropped answer never goes")
    }

    @Test func touchIDReplacesAWaitingAnswerOnlyOnceItPasses() async throws {
        let board = try board()
        let (drafts, sent) = drafts(board)
        let notYet = NeedChoice(label: "Not yet", op: .decisionAnswer, args: ["id": "P-1", "answer": "Not yet"])
        let approve = try #require(NeedChoice.answer("Approve", of: try need("P-1", board), in: board))
        drafts.send(notYet, for: "P-1")
        sent.accepts = false
        drafts.send(approve, for: "P-1")
        await settle()
        #expect(drafts.waiting?.choice.label == "Not yet", "declining Touch ID keeps the waiting answer")
        sent.accepts = true
        drafts.send(approve, for: "P-1")
        await settle()
        #expect(drafts.waiting == nil && sent.answers.map(\.choice.label) == ["Approve", "Approve"])
    }

    // What the model kept from before.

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
        drafts.send(try #require(NeedChoice.option(1, of: try need("D-2", board), in: board)), for: "D-2")
        drafts.send(try #require(NeedChoice.answer("Approve", of: try need("G-1", board), in: board)), for: "G-1")
        await settle()
        #expect(sent.answers.map(\.id) == ["D-2"])
        #expect(drafts.waiting?.id == "G-1")
    }

    @Test func aRewordedAskDropsItsPickAndWaitingAnswerButKeepsTheWords() throws {
        let board = try board()
        let (drafts, _) = drafts(board)
        drafts.pick("D-2", 2)
        drafts.send(try #require(drafts.sending(try need("D-2", board), in: board)), for: "D-2")
        drafts.setWords("D-2", "half typed")
        drafts.see(Need.all(try self.board(situation: "Only one name ships")))
        let draft = drafts["D-2"]
        #expect(draft.pick == nil && draft.waiting == nil && draft.changed, "the card says the question changed")
        #expect(draft.words == "half typed")
    }

    @Test func aMergeGateClickWaitsForUndoAndAnUndoneAnswerNeverGoes() async throws {
        let board = try board()
        let (drafts, sent) = drafts(board)
        drafts.delay = .milliseconds(30)
        drafts.send(try #require(NeedChoice.answer("Approve", of: try need("G-1", board), in: board)), for: "G-1")
        #expect(drafts.waiting?.id == "G-1", "no Touch ID on the row: it waits like any answer")
        #expect(drafts.undo())
        try await Task.sleep(for: .milliseconds(120))
        #expect(sent.answers.isEmpty)
        drafts.send(try #require(NeedChoice.option(0, of: try need("D-2", board), in: board)), for: "D-2")
        try await Task.sleep(for: .milliseconds(120))
        #expect(sent.answers.map(\.id) == ["D-2"], "one not undone goes after the wait")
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

/// The real list, driven by key events in a window nobody sees.
@MainActor @Suite(.serialized) struct NeedListReplyTests {
    private struct Host: View {
        let model: TodayModel

        var body: some View {
            let needs = model.snapshot.map(Need.all) ?? []
            NeedList(model: model, needs: needs)
                .modifier(NeedKeys(model: model, needs: needs, holding: .constant(nil)))
                .frame(width: 700, height: 500, alignment: .topLeading)
        }
    }

    @Test func theListOpensNothingItselfAndItsSendAndFieldKeysDoWhatAClickDoes() async throws {
        func board(_ cards: String) throws -> TodaySnapshot {
            let json = """
            {"date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
             "in_progress": [], "done_today": [], "warnings": [], "me": {"id": "owner", "name": "Owner"}, "cards": [\(cards)]}
            """
            return try JSONDecoder().decode(TodaySnapshot.self, from: Data(json.utf8))
        }
        let model = TodayModel()
        var delivered: [String] = []
        model.drafts.deliver = { _, choice in
            delivered.append(choice.label)
            return true
        }
        let first = #"{"id": "D-1", "what": "Pick the export name", "ask": "Which name?", "options": ["Short", "Long"], "opened_at": "2026-12-20T10:00:00Z"}"#
        let second = #"{"id": "D-3", "what": "Pick a colour", "ask": "Red or blue?", "options": ["Red", "Blue"], "opened_at": "2026-12-21T10:00:00Z"}"#
        model.snapshot = try board(first + "," + second)
        let window = NSWindow(contentRect: CGRect(x: -20000, y: -20000, width: 700, height: 500), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Host(model: model))
        window.alphaValue = 0
        window.orderBack(nil)
        window.makeKey()
        defer { window.close() }
        // Plain values, so a failure reads without the whole model.
        let open = { model.openNeed }
        let draft = { model.drafts["D-1"] }
        let waiting = { model.drafts.waiting }
        await settle()
        #expect(open() == nil, "nothing opens by itself")
        await press("1", in: window)
        #expect(draft().pick == nil, "a row he isn't on takes no keys")
        await press("j", in: window)
        #expect(open() == "D-1", "he moves to it")
        await press("2", in: window)
        #expect(draft().pick == 1)

        // An opened row builds its answer on the next drawn frame, which a window nobody sees never draws: show the list
        // again with the row open, as the window would.
        window.contentView = NSHostingView(rootView: Host(model: model))
        await settle()
        #expect(open() == "D-1")
        model.drafts.setWords("D-1", "")
        await settle()
        func find(_ view: NSView) -> NSView? {
            if view is NSTextView || view is NSTextField { return view }
            return view.subviews.lazy.compactMap(find).first
        }
        let found = window.contentView.flatMap(find)
        let field = try #require(found, "the reply field is in the list")
        window.makeFirstResponder(field)
        await settle()
        await press("\r", code: 36, in: window)
        #expect(waiting() == nil, "Return in an empty reply sends nothing, not the pick")
        for character in "ok just wait" { await press(String(character), in: window) }
        #expect(draft().words == "ok just wait", "J, K and Space reach the field")
        #expect(open() == "D-1", "no list key acted while typing")
        await press("\r", code: 36, modifiers: .command, in: window)
        #expect(waiting()?.choice.label == "ok just wait", "⌘Return in the field is Send: the words win")
        // This window holds only the list: its own Undo bar takes ⌘Z, as on an agent's page.
        await press("z", modifiers: .command, in: window)
        #expect(waiting() == nil, "the list's own Undo took it back")
        await press("\r", code: 36, in: window)
        #expect(waiting()?.choice.label == "ok just wait", "Return in the field sends the words")
        model.drafts.flush()
        await settle()
        #expect(delivered == ["ok just wait"])

        model.snapshot = try board(second)
        await settle(1.2)
        #expect(open() == nil, "the answered ask leaves and the next one doesn't open in its place")
        await press("j", in: window)
        #expect(open() == "D-3", "↓ goes to the row that took its place")
    }

    /// Lets tasks on the main actor run (an async button's action, the list's steps), then the window draw.
    private func settle(_ seconds: Double = 0.3) async {
        try? await Task.sleep(for: .seconds(seconds))
        draw()
    }

    private func draw() {
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
    }

    /// One key, as AppKit sends it: a shortcut is offered to the window's controls first, then the key goes to the
    /// first responder.
    private func press(_ characters: String, code: UInt16 = 0, modifiers: NSEvent.ModifierFlags = [], in window: NSWindow) async {
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            let event = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: modifiers,
                                         timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                         context: nil, characters: characters, charactersIgnoringModifiers: characters,
                                         isARepeat: false, keyCode: code)!
            if type == .keyDown, !modifiers.isEmpty, window.performKeyEquivalent(with: event) { continue }
            window.sendEvent(event)
        }
        await settle(0.1)
    }
}
