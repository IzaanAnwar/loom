import AppKit
import SwiftUI

/// The one way a row's answer leaves Needs you, by click, key or VoiceOver alike: an ordinary Apply waits on its sheet,
/// a Touch ID act goes at once (the dialog is its confirmation), anything else waits 10 seconds so ⌘Z takes it back.
/// While a row's answer waits, another for the same row does nothing; one for another row sends the first at once.
@MainActor
@Observable
final class SendLater {
    static let seconds = 10

    /// What is waiting: the row and the words of its answer.
    private(set) var waiting: (id: String, words: String)?
    /// An Apply of an ordinary setting, waiting on its sheet.
    var confirming: (id: String, choice: NeedChoice)?
    private var act: (@MainActor () async -> Void)?
    private var timer: Task<Void, Never>?

    /// Sends `choice` for row `id` as its button would.
    func choose(_ choice: NeedChoice, for id: String, model: TodayModel) {
        if choice.confirm != nil {
            confirming = (id, choice)
            return
        }
        let done = "\(id): \(choice.label)"
        if choice.touchID {
            Task { await model.act(choice.op, choice.args, done: done) }
            return
        }
        send(id: id, words: choice.label) { await model.act(choice.op, choice.args, done: done) }
    }

    /// The sheet's Apply: the setting goes the same way as any other answer, with Undo.
    func confirmed(model: TodayModel) {
        guard let pending = confirming else { return }
        confirming = nil
        let (id, choice) = (pending.id, pending.choice)
        send(id: id, words: choice.label) { await model.act(choice.op, choice.args, done: "\(id): \(choice.label)") }
    }

    func send(id: String, words: String, _ act: @escaping @MainActor () async -> Void) {
        // A second press while the row's answer waits is not a second answer.
        if waiting?.id == id { return }
        flush()
        waiting = (id, words)
        self.act = act
        timer = Task {
            try? await Task.sleep(for: .seconds(Self.seconds))
            guard !Task.isCancelled else { return }
            await fire()
        }
    }

    /// Takes the waiting answer back; false when none waits.
    @discardableResult
    func undo() -> Bool {
        guard waiting != nil else { return false }
        timer?.cancel()
        waiting = nil
        act = nil
        return true
    }

    /// Sends the waiting answer now.
    func flush() {
        timer?.cancel()
        guard act != nil else { return }
        Task { await fire() }
    }

    private func fire() async {
        let act = act
        self.act = nil
        waiting = nil
        await act?()
    }
}

/// One button of a row, as a click, a key and VoiceOver all send it.
struct NeedChoice {
    let label: String
    let op: LoomOp
    let args: JSON
    var touchID = false
    /// It approves a gate or merges a PR.
    var approves = false
    /// An ordinary setting's Apply asks first in a sheet: its title and what changes.
    var confirm: (title: String, message: String)?

    /// The row's buttons in order, the recommended one first: exactly the buttons loom's Needs-you row shows (none
    /// for a row held back), else, with no Needs-you read, the ask's options.
    @MainActor static func of(_ need: Need, in board: TodaySnapshot) -> [NeedChoice] {
        if let row = need.row(in: board) { return of(row: row, gate: need.ask?.gate != nil) }
        guard let ask = need.ask else { return [] }
        return ask.options.map { option in
            NeedChoice(label: option, op: .decisionAnswer, args: ["id": .string(ask.id), "answer": .string(option)],
                       approves: ask.gate != nil)
        }
    }

    /// A Needs-you row's buttons, each with whether it approves, takes Touch ID or asks first in a sheet.
    @MainActor static func of(row: JSON, gate: Bool = false) -> [NeedChoice] {
        let gated = gate || ["gate", "merge"].contains(row["kind"].string)
        return row["actions"].array.compactMap { action in
            guard let op = NeedsYouCard.buttonOps.first(where: { $0.rawValue == action["op"].string }) else { return nil }
            let touchID = action["touch_id"].bool
            var choice = NeedChoice(label: action["label"].text, op: op, args: action["args"], touchID: touchID,
                                    approves: op == .needsYouMerge || (gated && op == .decisionAnswer))
            if op == .needsYouApply && !touchID {
                let apply = row["apply"]
                choice.confirm = ("Apply \(apply["key"].text)?",
                                  "\(apply["key"].text) changes from \(NeedsYouCard.current(row)) to \(apply["value"].text).")
            }
            return choice
        }
    }

    /// What ⌘Return sends for the open row: exactly the option its card shows picked (`picks`, else the one the asker
    /// recommended), once the owner himself opened, moved to or picked on it (`chosen`). Nothing picked, a row that
    /// opened by itself, a gate, a merge or a Touch ID act sends nothing.
    @MainActor static func picked(_ need: Need, in board: TodaySnapshot, picks: [String: Int],
                                  chosen: String?) -> NeedChoice? {
        guard chosen == need.id, let ask = need.ask, ask.gate == nil, ask.plan == nil, ask.options.count > 1,
              need.section(in: board) != .approve,
              let index = picks[ask.id] ?? AskOptions.recommended(ask.options), ask.options.indices.contains(index)
        else { return nil }
        let bare = { (text: String) in text.hasSuffix(AskOptions.mark) ? String(text.dropLast(AskOptions.mark.count)) : text }
        let option = ask.options[index]
        let choice = of(need, in: board).first { $0.op == .decisionAnswer && bare($0.args["answer"].text) == bare(option) }
        guard let choice, !choice.approves, !choice.touchID else { return nil }
        return choice
    }
}

/// What a key does on the Needs you list.
enum NeedKey: Equatable {
    case move(Int)
    case toggle
    case pick(Int)
    /// ⌘Return: the option the open card shows picked.
    case sendPicked
    case hold, explain, openPR, law

    /// The key's meaning: ↑ ↓ (and J K) move, Return opens or closes the row, ⌘Return sends its recommended answer,
    /// 1 to 3 pick an option, H E O L as named. Nil for anything else, or a modifier these keys don't take.
    static func of(key: KeyEquivalent, characters: String, modifiers: EventModifiers) -> NeedKey? {
        let mods = modifiers.intersection([.command, .control, .option])
        if key == .return {
            switch mods {
            case []: return .toggle
            case .command: return .sendPicked
            default: return nil
            }
        }
        guard mods.isEmpty else { return nil }
        if key == .downArrow { return .move(1) }
        if key == .upArrow { return .move(-1) }
        switch characters.lowercased() {
        case "j": return .move(1)
        case "k": return .move(-1)
        case "1", "2", "3": return .pick((Int(characters) ?? 1) - 1)
        case "h": return .hold
        case "e": return .explain
        case "o": return .openPR
        case "l": return .law
        default: return nil
        }
    }
}

/// Today's keys: ↑ ↓ or J K move between rows, Return opens or closes one, 1 to 3 pick an option (or press a row's
/// button when it has no options), ⌘Return sends the picked option, H holds with a reason, E asks for plainer words,
/// O opens the PR, L makes a law. Everything goes through `SendLater.choose`, as a click does.
struct NeedKeys: ViewModifier {
    let model: TodayModel
    let needs: [Need]
    let later: SendLater
    @Binding var holding: Need?
    @FocusState private var focused: Bool

    func body(content: Content) -> some View {
        content
            .focusable()
            .focused($focused)
            // Repeats never reach here (`.down` only): holding ⌘Return answers one row, not the ones that open after.
            .onKeyPress(phases: .down) { press in
                // Typing in a reply field is the field's, never a key here.
                guard !Self.typing() else { return .ignored }
                guard let key = NeedKey.of(key: press.key, characters: press.characters, modifiers: press.modifiers)
                else { return .ignored }
                return handle(key) ? .handled : .ignored
            }
            // The list holds the keyboard unless a field does: on arrival and whenever a row opens.
            .onAppear { if !Self.typing() { focused = true } }
            .onChange(of: model.openNeed) { if !Self.typing() { focused = true } }
    }

    /// Whether the owner is typing in a text field: the key window's, else any window's, first responder is text.
    @MainActor static func typing() -> Bool {
        let isText = { (window: NSWindow) in window.firstResponder is NSText || window.firstResponder is NSTextField }
        if let window = NSApp.keyWindow { return isText(window) }
        return NSApp.windows.contains(where: isText)
    }

    /// The row the keys act on: only the one the owner opened, never a default.
    private var current: Need? { needs.first { $0.id == model.openNeed } }

    private func handle(_ key: NeedKey) -> Bool {
        switch key {
        case .move(let step): return move(step)
        case .toggle:
            guard let need = current ?? needs.first else { return false }
            let open = model.openNeed == need.id
            withMotion(open ? Motion.shut : Motion.fold) { model.openNeed = open ? nil : need.id }
            model.chosenNeed = open ? nil : need.id
            return true
        case .pick(let index): return pick(index)
        case .sendPicked:
            // Never a gate or a merge: those take a deliberate press of their button.
            guard let need = current, let board = model.snapshot,
                  let choice = NeedChoice.picked(need, in: board, picks: model.picks, chosen: model.chosenNeed)
            else { return false }
            later.choose(choice, for: need.id, model: model)
            // The next ask opens by itself: it takes ⌘Return only once he moves to it or picks on it.
            model.chosenNeed = nil
            return true
        case .hold:
            guard let need = current, model.snapshot.flatMap({ need.row(in: $0) }) != nil else { return false }
            holding = need
            return true
        case .explain:
            guard let need = current, case .ask = need.kind else { return false }
            Task { await model.act(.decisionExplain, ["id": .string(need.id)], done: "Asked for a plainer explanation") }
            return true
        case .openPR:
            guard let url = current.flatMap(prURL) else { return false }
            NSWorkspace.shared.open(url)
            return true
        case .law:
            guard let need = current, let board = model.snapshot,
                  let kind = need.row(in: board)?["law_kind"].string else { return false }
            let args: JSON = ["kind": .string(kind), "from": .array([.string(need.id)])]
            Task { await model.act(.townLawMake, args, done: "A law now answers these") }
            return true
        }
    }

    private func move(_ step: Int) -> Bool {
        guard !needs.isEmpty else { return false }
        let at = needs.firstIndex { $0.id == model.openNeed } ?? (step > 0 ? -1 : needs.count)
        let next = min(max(at + step, 0), needs.count - 1)
        withMotion(Motion.fold) { model.openNeed = needs[next].id }
        model.chosenNeed = needs[next].id
        return true
    }

    /// On a card with options the key picks one, as a click on it would; on any other row it presses that button.
    private func pick(_ index: Int) -> Bool {
        guard let need = current, let board = model.snapshot else { return false }
        if let ask = need.ask, ask.gate == nil, ask.plan == nil, ask.options.count > 1 {
            guard ask.options.indices.contains(index) else { return false }
            model.picks[ask.id] = index
            model.chosenNeed = ask.id
            return true
        }
        let choices = NeedChoice.of(need, in: board)
        guard choices.indices.contains(index) else { return false }
        later.choose(choices[index], for: need.id, model: model)
        return true
    }

    private func prURL(_ need: Need) -> URL? {
        switch need.kind {
        case .ask(let ask): ask.prURL ?? model.snapshot?.needsYouRow(ask.id)?["pr_url"].string.flatMap(URL.init(string:))
        case .row(let row): row["pr_url"].string.flatMap(URL.init(string:))
        case .review(let review): review.url
        case .question: nil
        }
    }
}

/// The answer waiting to be sent, with Undo (⌘Z) until it goes.
struct SendLaterBar: View {
    let later: SendLater

    var body: some View {
        if let waiting = later.waiting {
            HStack(spacing: 10) {
                Image(systemName: "paperplane").foregroundStyle(Ink.secondary)
                Text("Sending “\(waiting.words)” for \(waiting.id) in \(SendLater.seconds) s")
                    .font(TextStyle.callout)
                    .foregroundStyle(Ink.secondary)
                Spacer(minLength: 8)
                Button("Undo") { later.undo() }
                    .buttonStyle(.secondary)
                    .keyboardShortcut("z", modifiers: .command)
                    .help("Takes the answer back before loom sees it")
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .accessibilityElement(children: .combine)
        }
    }
}

/// The bulk buttons: each lists exactly the rows it covers, one line each (id, PR or tag, version, full title), and
/// takes one Touch ID whose words name every row.
struct BulkBar: View {
    let model: TodayModel
    let bulk: [JSON]
    @State private var folded: Set<String> = []

    var body: some View {
        if !bulk.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(Array(bulk.enumerated()), id: \.offset) { _, group in
                    let label = group["label"].text
                    let items = group["items"].array
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 10) {
                            Button {
                                let args: JSON = ["kind": group["kind"], "items": .array(items)]
                                Task { await model.act(.needsYouBatch, args, done: label) }
                            } label: {
                                HStack(spacing: 4) {
                                    Image(systemName: "touchid")
                                    Text(label).lineLimit(1)
                                }
                            }
                            .buttonStyle(.primary)
                            .help("One Touch ID covers exactly the rows listed, at the versions shown")
                            .accessibilityLabel("\(label), with Touch ID")
                            .accessibilityHint("Covers \(items.map { $0["id"].text }.joined(separator: ", "))")
                            Button(folded.contains(label) ? "Show the \(items.count)" : "Hide the list") {
                                withMotion(Motion.fold) {
                                    if folded.contains(label) { folded.remove(label) } else { folded.insert(label) }
                                }
                            }
                            .buttonStyle(.secondary)
                        }
                        if !folded.contains(label) {
                            ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                                BulkLine(item: item)
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 10)
        }
    }
}

/// One row a bulk button covers: its id, the PR or tag it is about, the version it is pinned to, its whole title.
private struct BulkLine: View {
    let item: JSON

    var body: some View {
        let head = item["head"].string.map { String($0.prefix(7)) }
        let facts = [item["id"].text, item["subject"].string, head].compactMap { $0 }.filter { !$0.isEmpty }
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(facts.joined(separator: " · "))
                .font(TextStyle.code)
                .foregroundStyle(Ink.secondary)
                .fixedSize()
            Text(item["what"].text)
                .font(TextStyle.callout)
                .foregroundStyle(Ink.label)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// The page's keys, said once so they can be found.
struct NeedKeysHint: View {
    var body: some View {
        Text("Keys: ↑ ↓ or J K move · Return open or close · 1–3 pick · ⌘Return send the picked answer · H hold · E plainer words · O open the PR · L make a law · ⌘Z undo")
            .font(TextStyle.caption)
            .foregroundStyle(Ink.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 12)
            .padding(.top, 8)
    }
}
