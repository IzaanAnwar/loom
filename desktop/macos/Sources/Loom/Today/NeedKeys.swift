import AppKit
import SwiftUI

/// One answer sent from the keyboard waits 10 seconds before loom sees it, so ⌘Z takes it back. A second one sends
/// the first at once.
@MainActor
@Observable
final class SendLater {
    static let seconds = 10

    /// What is waiting: the row and the words of its answer.
    private(set) var waiting: (id: String, words: String)?
    private var act: (@MainActor () async -> Void)?
    private var timer: Task<Void, Never>?

    func send(id: String, words: String, _ act: @escaping @MainActor () async -> Void) {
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

/// One thing a key can do to a row: its label, and the operation with its arguments.
struct NeedChoice {
    let label: String
    let op: LoomOp
    let args: JSON

    /// The row's buttons in order, the recommended one first: exactly the buttons loom's Needs-you row shows (none
    /// for a row held back), else, with no Needs-you read, the ask's options.
    @MainActor static func of(_ need: Need, in board: TodaySnapshot) -> [NeedChoice] {
        if let row = need.row(in: board) {
            return row["actions"].array.compactMap { action in
                guard let op = NeedsYouCard.buttonOps.first(where: { $0.rawValue == action["op"].string }) else { return nil }
                return NeedChoice(label: action["label"].text, op: op, args: action["args"])
            }
        }
        guard case .ask(let ask) = need.kind else { return [] }
        return ask.options.map { option in
            NeedChoice(label: option, op: .decisionAnswer, args: ["id": .string(ask.id), "answer": .string(option)])
        }
    }
}

/// What a key does on the Needs you list.
enum NeedKey: Equatable {
    case move(Int)
    case toggle
    case pick(Int)
    /// ⌘Return: the recommended (first) answer.
    case recommended
    case hold, explain, openPR, law

    /// The key's meaning: ↑ ↓ (and J K) move, Return opens or closes the row, ⌘Return sends its recommended answer,
    /// 1 to 3 pick an option, H E O L as named. Nil for anything else, or a modifier these keys don't take.
    static func of(key: KeyEquivalent, characters: String, modifiers: EventModifiers) -> NeedKey? {
        let mods = modifiers.intersection([.command, .control, .option])
        if key == .return {
            switch mods {
            case []: return .toggle
            case .command: return .recommended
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

/// Today's keys: ↑ ↓ or J K move between rows, Return opens or closes one, 1 to 3 pick an option, ⌘Return sends the
/// recommended one, H holds with a reason, E asks for plainer words, O opens the PR, L makes a law. An answer waits
/// 10 seconds for ⌘Z.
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
            .onKeyPress(phases: .down) { press in
                // Typing in a reply field is the field's, never a key here.
                guard !(NSApp.keyWindow?.firstResponder is NSText) else { return .ignored }
                guard let key = NeedKey.of(key: press.key, characters: press.characters, modifiers: press.modifiers)
                else { return .ignored }
                return handle(key) ? .handled : .ignored
            }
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
            return true
        case .pick(let index): return pick(index)
        case .recommended:
            // ⌘Return never approves or merges: those take a deliberate press of their button.
            guard let need = current, let board = model.snapshot, need.section(in: board) != .approve else { return false }
            return pick(0)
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
        return true
    }

    private func pick(_ index: Int) -> Bool {
        guard let need = current, let board = model.snapshot else { return false }
        let choices = NeedChoice.of(need, in: board)
        guard choices.indices.contains(index) else { return false }
        let choice = choices[index]
        later.send(id: need.id, words: choice.label) {
            await model.act(choice.op, choice.args, done: "\(need.id): \(choice.label)")
        }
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
        Text("Keys: ↑ ↓ or J K move · Return open or close · 1–3 pick · ⌘Return the recommended answer · H hold · E plainer words · O open the PR · L make a law · ⌘Z undo")
            .font(TextStyle.caption)
            .foregroundStyle(Ink.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 12)
            .padding(.top, 8)
    }
}
