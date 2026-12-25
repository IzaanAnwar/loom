import SwiftUI

/// All the owner read of an ask: the question, its options and what each does, the situation and why it matters. A
/// decision answer carries it, so loom refuses the answer if any of it was reworded in between.
struct AskContent: Equatable {
    var what = ""
    var ask = ""
    var options: [String] = []
    var does: [String] = []
    var situation: String?
    var why: String?

    var seen: JSON {
        ["what": .string(what), "ask": .string(ask), "options": .array(options.map { .string($0) }),
         "does": .array(does.map { .string($0) }), "situation": situation.map(JSON.string) ?? .null,
         "why": why.map(JSON.string) ?? .null]
    }
}

extension AskContent {
    init(_ ask: Ask) {
        let card = ask.card
        self.init(what: card["what"].text, ask: card["ask"].text, options: ask.options,
                  does: card["descriptions"].array.compactMap(\.string), situation: card["situation"].string,
                  why: card["why_given"].bool ? card["why"].string : nil)
    }
}

/// The owner's answer to one row, kept in one place: what he saw, the option he picked, the words he typed and the
/// answer waiting out its Undo.
struct Draft: Equatable {
    let askID: String
    var content = AskContent()
    /// The option he picked; nothing is picked for him.
    var pick: Int?
    /// The reply being typed; nil while no reply is open. Kept until it is sent.
    var words: String?
    var waiting: NeedChoice?
    /// The question changed while he had a pick, a reply or an answer waiting: the pick and the answer were dropped.
    var changed = false

    var hasWords: Bool { !(words ?? "").trimmed.isEmpty }
}

/// Every row's draft and the one way an answer leaves loom's window: the cards, VoiceOver, the menu bar and
/// notifications all send through `send`, so each gets the same Undo, Touch ID and `seen`.
///
/// - A Touch ID answer goes at once (the dialog is its confirmation); an ordinary setting's Apply asks in a sheet;
///   anything else waits `delay` for Undo.
/// - A different answer while one waits replaces it and starts the wait again; the same answer again does nothing. An
///   answer on another row sends the waiting one at once.
@MainActor
@Observable
final class Drafts {
    /// How long an answer waits for Undo.
    @ObservationIgnored var delay = Duration.seconds(10)

    private(set) var all: [String: Draft] = [:]
    /// An ordinary setting's Apply, waiting on its sheet.
    var confirming: Pending?
    /// Sends an answer to loom; true once loom took it.
    @ObservationIgnored var deliver: @MainActor (String, NeedChoice) async -> Bool = { _, _ in false }
    /// Says something once, where the window shows notices.
    @ObservationIgnored var tell: @MainActor (String) -> Void = { _ in }
    @ObservationIgnored private var timer: Task<Void, Never>?

    struct Pending: Equatable {
        let id: String
        let choice: NeedChoice
    }

    subscript(id: String) -> Draft { all[id] ?? Draft(askID: id) }

    /// The answer waiting for Undo, and its row.
    var waiting: Pending? {
        all.values.first { $0.waiting != nil }.flatMap { draft in draft.waiting.map { Pending(id: draft.askID, choice: $0) } }
    }

    /// Answers he pressed Send on that haven't gone, or words he typed and didn't send.
    var unsettled: Bool { waiting != nil || all.values.contains(where: \.hasWords) }

    /// Takes in the rows open now. A row answered elsewhere or gone loses its draft and waiting answer, and his unsent
    /// words there are mentioned once; an ask whose words changed loses its pick and waiting answer and keeps his reply.
    func see(_ needs: [Need]) {
        let open = Set(needs.map(\.id))
        for (id, draft) in all where !open.contains(id) {
            if draft.waiting != nil { timer?.cancel() }
            if draft.hasWords { tell("Your reply to \(id) wasn’t sent: it was answered elsewhere or is gone") }
            all[id] = nil
        }
        for case let ask? in needs.map(\.ask) {
            let content = AskContent(ask)
            guard var draft = all[ask.id] else {
                all[ask.id] = Draft(askID: ask.id, content: content)
                continue
            }
            guard draft.content != content else { continue }
            if draft.waiting != nil { timer?.cancel() }
            draft.changed = draft.pick != nil || draft.waiting != nil || draft.words != nil
            (draft.content, draft.pick, draft.waiting) = (content, nil, nil)
            all[ask.id] = draft
        }
    }

    func pick(_ id: String, _ index: Int?) {
        update(id) { draft in (draft.pick, draft.changed) = (index, false) }
    }

    /// Opens (`""`), types into or closes (`nil`) the reply.
    func setWords(_ id: String, _ words: String?) {
        update(id) { $0.words = words }
    }

    /// What the Send button sends: his words when there are any, else the option he picked as the row offers it.
    func sending(_ need: Need, in board: TodaySnapshot?) -> NeedChoice? {
        let draft = self[need.id]
        if let words = draft.words, draft.hasWords { return NeedChoice.words(words.trimmed, for: need) }
        return draft.pick.flatMap { NeedChoice.option($0, of: need, in: board) }
    }

    /// Return in the reply field: his words, or nothing.
    @discardableResult
    func sendWords(_ need: Need) -> Bool {
        guard let words = self[need.id].words, !words.trimmed.isEmpty else { return false }
        return send(NeedChoice.words(words.trimmed, for: need), for: need.id)
    }

    /// The one way an answer leaves. False when nothing was sent.
    @discardableResult
    func send(_ choice: NeedChoice, for id: String) -> Bool {
        var choice = choice
        if choice.op == .decisionAnswer, self[id].content != AskContent() {
            choice.args = choice.args.with("seen", self[id].content.seen)
        }
        if choice.confirm != nil {
            confirming = Pending(id: id, choice: choice)
            return true
        }
        if self[id].waiting == choice { return false }
        if let other = waiting, other.id != id { flush() }
        if choice.touchID {
            prove(choice, for: id)
            return true
        }
        update(id) { draft in (draft.waiting, draft.changed) = (choice, false) }
        wait()
        return true
    }

    /// The sheet's Apply: the setting it was shown for goes the way any answer does.
    func confirmed(_ pending: Pending) {
        if confirming == pending { confirming = nil }
        var choice = pending.choice
        choice.confirm = nil
        send(choice, for: pending.id)
    }

    /// Takes the waiting answer back. False when none waits.
    @discardableResult
    func undo() -> Bool {
        guard let waiting else { return false }
        timer?.cancel()
        all[waiting.id]?.waiting = nil
        return true
    }

    /// Sends the waiting answer now.
    func flush() {
        guard let waiting else { return }
        timer?.cancel()
        all[waiting.id]?.waiting = nil
        Task { await deliverNow(waiting.id, waiting.choice) }
    }

    /// Before quitting: the waiting answer goes now, since he pressed Send. Returns what still isn't sent, one line each.
    func settle() async -> [String] {
        var left: [String] = []
        if let waiting {
            timer?.cancel()
            all[waiting.id]?.waiting = nil
            if await !deliverNow(waiting.id, waiting.choice) { left.append("“\(waiting.choice.label)” for \(waiting.id) wasn’t sent") }
        }
        for draft in all.values.sorted(by: { $0.askID < $1.askID }) where draft.hasWords {
            left.append("Your reply to \(draft.askID) isn’t sent")
        }
        return left
    }

    /// Touch ID is the answer's own confirmation. An answer waiting on the same row stays until it passes, and waits
    /// again if he declines.
    private func prove(_ choice: NeedChoice, for id: String) {
        let held = waiting?.id == id
        if held { timer?.cancel() }
        Task {
            let sent = await deliverNow(id, choice)
            guard held, all[id]?.waiting != nil else { return }
            if sent { all[id]?.waiting = nil } else { wait() }
        }
    }

    private func wait() {
        timer?.cancel()
        timer = Task { [weak self] in
            guard let delay = self?.delay else { return }
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.flush()
        }
    }

    /// Sent words leave the reply first, so a refresh before loom answers doesn't count them unsent; they come back if
    /// loom refuses them.
    @discardableResult
    private func deliverNow(_ id: String, _ choice: NeedChoice) async -> Bool {
        if choice.isWords { all[id]?.words = nil }
        let sent = await deliver(id, choice)
        if !sent, choice.isWords, all[id] != nil, all[id]?.words == nil { all[id]?.words = choice.label }
        return sent
    }

    private func update(_ id: String, _ change: (inout Draft) -> Void) {
        var draft = self[id]
        change(&draft)
        all[id] = draft
    }
}

extension JSON {
    /// This object with `key` set to `value`.
    func with(_ key: String, _ value: JSON) -> JSON {
        var fields = object
        fields[key] = value
        return .object(fields)
    }
}
