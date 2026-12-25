import SwiftUI

/// What the owner saw of an ask: its words and its options with what each does. A decision answer carries it, so loom
/// refuses the answer if the ask was reworded in between.
struct AskContent: Equatable {
    var what = ""
    var ask = ""
    var options: [String] = []
    var descriptions: [String] = []

    init(what: String = "", ask: String = "", options: [String] = [], descriptions: [String] = []) {
        (self.what, self.ask, self.options, self.descriptions) = (what, ask, options, descriptions)
    }

    init(_ ask: Ask) {
        self.init(what: ask.card["what"].text, ask: ask.card["ask"].text, options: ask.options, descriptions: ask.descriptions)
    }

    var seen: JSON { ["what": .string(what), "ask": .string(ask), "options": .array(options.map { .string($0) })] }
}

/// The owner's answer to one row, kept in one place: what he saw, the option picked, the words typed, the answer
/// waiting out its Undo, and whether he chose the row himself.
struct Draft: Equatable {
    let askID: String
    var content = AskContent()
    /// The asker's recommended option until he picks; none once the question changed.
    var pick: Int?
    /// The reply being typed; nil while no reply is open. Kept until it is sent.
    var words: String?
    var waiting: NeedChoice?
    /// He opened, moved to or picked on this row himself: only then do keys act on it.
    var chosen = false
    /// The question changed since he saw it: its pick and waiting answer were dropped.
    var changed = false

    var hasWords: Bool { !(words ?? "").trimmed.isEmpty }
}

/// Every row's draft and the one way an answer leaves Needs you. The card, the keys, VoiceOver and Undo only read and
/// change this.
///
/// - Words win: while a draft has words, its Send, Return in the field and ⌘Return all send them.
/// - An answer with Touch ID goes at once (the dialog is its confirmation); an ordinary setting's Apply asks in a sheet;
///   anything else waits `seconds` for Undo. Touch ID is the row's own `touch_id`, whatever the row is.
/// - A different answer while one waits replaces it and starts the wait again; the same answer again does nothing. An
///   answer on another row sends the waiting one at once.
/// - Keys act only on a row he chose. ⌘Return never approves.
@MainActor
@Observable
final class Drafts {
    static let seconds = 10

    private(set) var all: [String: Draft] = [:]
    /// An ordinary setting's Apply, waiting on its sheet.
    var confirming: Pending?
    /// Sends an answer to loom; true once loom took it.
    @ObservationIgnored var deliver: @MainActor (String, NeedChoice) async -> Bool = { _, _ in false }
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

    /// Takes in what each ask shows now. A new one starts on its recommended option; one whose question changed loses
    /// its pick and any waiting answer, keeps its words, and says so.
    func see(_ needs: [Need]) {
        for case let ask? in needs.map(\.ask) {
            see(ask.id, content: AskContent(ask), recommended: AskOptions.recommended(ask.options))
        }
    }

    func see(_ id: String, content: AskContent, recommended: Int?) {
        guard var draft = all[id] else {
            all[id] = Draft(askID: id, content: content, pick: recommended)
            return
        }
        guard draft.content != content else { return }
        if draft.waiting != nil { timer?.cancel() }
        (draft.content, draft.pick, draft.waiting, draft.changed) = (content, nil, nil, true)
        all[id] = draft
    }

    func choose(_ id: String) {
        update(id) { $0.chosen = true }
    }

    /// An option picked on the card: a click, or a key on a row he chose.
    func pick(_ id: String, _ index: Int?, byKey: Bool = false) {
        guard !byKey || self[id].chosen else { return }
        update(id) { draft in
            (draft.pick, draft.chosen, draft.changed) = (index, true, false)
        }
    }

    /// Opens (`""`), types into or closes (`nil`) the reply.
    func setWords(_ id: String, _ words: String?) {
        update(id) { draft in
            (draft.words, draft.chosen) = (words, true)
        }
    }

    /// The card's Send, Return in its reply field and ⌘Return: the words when there are any, else the picked option.
    /// By key it needs a row he chose and never approves.
    @discardableResult
    func submit(_ need: Need, in board: TodaySnapshot?, byKey: Bool) -> Bool {
        let draft = self[need.id]
        guard !byKey || draft.chosen else { return false }
        if let words = draft.words, draft.hasWords { return send(NeedChoice.words(words.trimmed, for: need), for: need.id) }
        guard let index = draft.pick, let choice = NeedChoice.option(index, of: need, in: board) else { return false }
        if byKey && (choice.approves || choice.touchID) { return false }
        return send(choice, for: need.id)
    }

    /// The one way an answer leaves: by click, key or VoiceOver alike. False when nothing was sent.
    @discardableResult
    func send(_ choice: NeedChoice, for id: String, byKey: Bool = false) -> Bool {
        guard !byKey || self[id].chosen else { return false }
        var choice = choice
        let content = self[id].content
        if choice.op == .decisionAnswer, !content.options.isEmpty || !content.ask.isEmpty {
            choice.args = choice.args.with("seen", content.seen)
        }
        if choice.confirm != nil {
            confirming = Pending(id: id, choice: choice)
            return true
        }
        if let current = self[id].waiting {
            if current == choice { return false }
            timer?.cancel()
        }
        if let other = waiting, other.id != id {
            update(other.id) { $0.waiting = nil }
            fire(other.id, other.choice)
        }
        update(id) { draft in
            (draft.waiting, draft.chosen, draft.changed) = (nil, true, false)
        }
        if choice.touchID {
            fire(id, choice)
            return true
        }
        update(id) { $0.waiting = choice }
        timer = Task { [weak self] in
            try? await Task.sleep(for: .seconds(Self.seconds))
            guard !Task.isCancelled else { return }
            self?.flush()
        }
        return true
    }

    /// The sheet's Apply: the setting it was shown for goes the way any answer does.
    func confirmed(_ pending: Pending) {
        if confirming == pending { confirming = nil }
        var choice = pending.choice
        choice.confirm = nil
        send(choice, for: pending.id)
    }

    /// Takes the waiting answer back; he stays on its row. False when none waits.
    @discardableResult
    func undo() -> Bool {
        guard let waiting else { return false }
        timer?.cancel()
        update(waiting.id) { $0.waiting = nil }
        return true
    }

    /// Sends the waiting answer now.
    func flush() {
        guard let waiting else { return }
        timer?.cancel()
        update(waiting.id) { $0.waiting = nil }
        fire(waiting.id, waiting.choice)
    }

    private func fire(_ id: String, _ choice: NeedChoice) {
        Task {
            guard await deliver(id, choice), choice.isWords else { return }
            // Sent words leave the reply; words typed since stay.
            if let words = self[id].words, words.trimmed == choice.label { update(id) { $0.words = nil } }
        }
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
