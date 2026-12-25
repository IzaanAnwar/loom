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

    /// The row's buttons in order, the recommended one first: loom's buttons for a Needs-you row, else the ask's
    /// options.
    @MainActor static func of(_ need: Need, in board: TodaySnapshot) -> [NeedChoice] {
        if let row = need.row(in: board), !row["actions"].array.isEmpty {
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

/// Today's keys: J and K move between rows, 1 to 3 pick an option, Return sends the recommended one, H holds with a
/// reason, E asks for plainer words, O opens the PR, L makes a law. An answer waits 10 seconds for ⌘Z.
struct NeedKeys: ViewModifier {
    let model: TodayModel
    let needs: [Need]
    let later: SendLater
    @Binding var holding: Need?
    @FocusState private var focused: Bool

    func body(content: Content) -> some View {
        content
            .focusable()
            .focusEffectDisabled()
            .focused($focused)
            .onAppear { focused = true }
            .onKeyPress(phases: .down) { press in
                guard press.modifiers.isDisjoint(with: [.command, .control, .option]) else { return .ignored }
                return handle(press) ? .handled : .ignored
            }
    }

    private var current: Need? { needs.first { $0.id == model.openNeed } ?? needs.first }

    private func handle(_ press: KeyPress) -> Bool {
        if press.key == .return { return pick(0) }
        switch press.characters.lowercased() {
        case "j": return move(1)
        case "k": return move(-1)
        case "1", "2", "3": return pick((Int(press.characters) ?? 1) - 1)
        case "h":
            guard let need = current, model.snapshot.flatMap({ need.row(in: $0) }) != nil else { return false }
            holding = need
            return true
        case "e":
            guard let need = current, case .ask = need.kind else { return false }
            Task { await model.act(.decisionExplain, ["id": .string(need.id)], done: "Asked for a plainer explanation") }
            return true
        case "o":
            guard let url = current.flatMap(prURL) else { return false }
            NSWorkspace.shared.open(url)
            return true
        case "l":
            guard let need = current, let board = model.snapshot,
                  let kind = need.row(in: board)?["law_kind"].string else { return false }
            let args: JSON = ["kind": .string(kind), "from": .array([.string(need.id)])]
            Task { await model.act(.townLawMake, args, done: "A law now answers these") }
            return true
        default: return false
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

/// The bulk buttons: each covers exactly the rows it lists, at the heads shown, with one Touch ID.
struct BulkBar: View {
    let model: TodayModel
    let bulk: [JSON]

    var body: some View {
        if !bulk.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(bulk.enumerated()), id: \.offset) { _, group in
                    let items = group["items"].array
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Button {
                            let args: JSON = ["kind": group["kind"], "items": .array(items)]
                            Task { await model.act(.needsYouBatch, args, done: group["label"].text) }
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "touchid")
                                Text(group["label"].text).lineLimit(1)
                            }
                        }
                        .buttonStyle(.primary)
                        .help("One Touch ID covers exactly these, at the versions shown")
                        Text(items.map { $0["what"].text }.joined(separator: " · "))
                            .font(TextStyle.callout)
                            .foregroundStyle(Ink.secondary)
                            .lineLimit(2)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 10)
        }
    }
}
