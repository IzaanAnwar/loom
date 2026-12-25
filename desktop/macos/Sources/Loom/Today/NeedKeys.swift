import AppKit
import SwiftUI

/// One answer to a row, as a click, a key and VoiceOver all send it.
struct NeedChoice: Equatable {
    struct Confirm: Equatable {
        let title: String
        let message: String
    }

    let label: String
    let op: LoomOp
    var args: JSON
    /// The row's own `touch_id`: it goes at once to the system check instead of waiting for Undo.
    var touchID = false
    /// It approves a gate or merges a PR.
    var approves = false
    /// An ordinary setting's Apply asks first in a sheet.
    var confirm: Confirm?
    /// It is the owner's typed words.
    var isWords = false

    /// The row's buttons in order, the recommended one first: exactly the buttons loom's Needs-you row shows (none
    /// for a row held back), else, with no Needs-you read, the ask's options.
    @MainActor static func of(_ need: Need, in board: TodaySnapshot?) -> [NeedChoice] {
        if let row = board.flatMap({ need.row(in: $0) }) { return of(row: row, gate: need.ask?.gate != nil) }
        guard let ask = need.ask else { return [] }
        return ask.options.map { answer($0, ask: ask) }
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
                choice.confirm = Confirm(title: "Apply \(apply["key"].text)?",
                                         message: "\(apply["key"].text) changes from \(NeedsYouCard.current(row)) to \(apply["value"].text).")
            }
            return choice
        }
    }

    /// The answer `text` to an ask: the row's own button for it when it has one, with its Touch ID; else a plain answer
    /// that takes Touch ID where loom says approving it does.
    @MainActor static func answer(_ text: String, of need: Need, in board: TodaySnapshot?) -> NeedChoice? {
        guard let ask = need.ask else { return nil }
        let bare = { (text: String) in text.hasSuffix(AskOptions.mark) ? String(text.dropLast(AskOptions.mark.count)) : text }
        if let row = board.flatMap({ need.row(in: $0) }) {
            // A row held back offers nothing to answer.
            let choices = of(row: row, gate: ask.gate != nil)
            if choices.isEmpty { return nil }
            if let own = choices.first(where: { $0.op == .decisionAnswer && bare($0.args["answer"].text) == bare(text) }) { return own }
        }
        return answer(text, ask: ask)
    }

    private static func answer(_ text: String, ask: Ask) -> NeedChoice {
        let approves = ask.gate != nil && !text.hasPrefix("Reject")
        return NeedChoice(label: text, op: .decisionAnswer, args: ["id": .string(ask.id), "answer": .string(text)],
                          touchID: approves && ask.needsProof, approves: approves)
    }

    /// Option `index` of the ask, as its row offers it.
    @MainActor static func option(_ index: Int, of need: Need, in board: TodaySnapshot?) -> NeedChoice? {
        guard let ask = need.ask, ask.options.indices.contains(index) else { return nil }
        return answer(ask.options[index], of: need, in: board)
    }

    /// What he typed, as the answer it is: on a plan, a request for changes (replacing an answer given for him);
    /// otherwise the answer itself.
    @MainActor static func words(_ text: String, for need: Need) -> NeedChoice {
        let id = JSON.string(need.id)
        guard let plan = need.ask?.plan else {
            return NeedChoice(label: text, op: .decisionAnswer, args: ["id": id, "answer": .string(text)], isWords: true)
        }
        let answer = JSON.string("Change it: \(text)")
        if plan.relayedBy != nil {
            return NeedChoice(label: text, op: .decisionSupersede, args: ["id": id, "answer": answer, "reason": .string(text)],
                              isWords: true)
        }
        return NeedChoice(label: text, op: .decisionAnswer, args: ["id": id, "answer": answer], isWords: true)
    }
}

/// What a key does on the Needs you list.
enum NeedKey: Equatable {
    case move(Int)
    case toggle
    case pick(Int)
    /// ⌘Return: the open row's words, else its picked option.
    case send
    case hold, explain, openPR, law

    /// The key's meaning: ↑ ↓ (and J K) move, Return opens or closes the row, ⌘Return sends, 1 to 3 pick an option,
    /// H E O L as named. Nil for anything else, or a modifier these keys don't take.
    static func of(key: KeyEquivalent, characters: String, modifiers: EventModifiers) -> NeedKey? {
        let mods = modifiers.intersection([.command, .control, .option])
        if key == .return {
            switch mods {
            case []: return .toggle
            case .command: return .send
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

/// The window a view is in, for the keys to ask whether a field in it holds the keyboard.
@MainActor
final class WindowBox {
    weak var window: NSWindow?
}

private struct WindowReader: NSViewRepresentable {
    let box: WindowBox

    final class Probe: NSView {
        var box: WindowBox?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            box?.window = window
        }
    }

    func makeNSView(context: Context) -> Probe {
        let view = Probe()
        view.box = box
        return view
    }

    func updateNSView(_ view: Probe, context: Context) {
        view.box = box
        box.window = view.window
    }
}

/// Today's keys: ↑ ↓ or J K move between rows, Return opens or closes one, 1 to 3 pick an option (or press a row's
/// button when it has no options), ⌘Return sends, H holds with a reason, E asks for plainer words, O opens the PR, L
/// makes a law. They act only on a row the owner chose, and answer through `Drafts`, as a click does.
struct NeedKeys: ViewModifier {
    let model: TodayModel
    let needs: [Need]
    @Binding var holding: Need?
    @FocusState private var focused: Bool
    @State private var box = WindowBox()

    func body(content: Content) -> some View {
        content
            .focusable()
            .focused($focused)
            .background(WindowReader(box: box))
            // Repeats never reach here (`.down` only): holding ⌘Return answers one row, not the ones that open after.
            .onKeyPress(phases: .down) { press in
                guard let key = NeedKey.of(key: press.key, characters: press.characters, modifiers: press.modifiers)
                else { return .ignored }
                // Typing is the field's: ⌘Return there sends the words through the field itself.
                guard !Self.typing(in: box.window) else { return .ignored }
                return handle(key) ? .handled : .ignored
            }
            // The list holds the keyboard unless a field does: on arrival and whenever a row opens.
            .onAppear { if !Self.typing(in: box.window) { focused = true } }
            .onChange(of: model.openNeed) { if !Self.typing(in: box.window) { focused = true } }
    }

    /// Whether a text field holds the keyboard in `window`, the list's own (the key window until it is known).
    @MainActor static func typing(in window: NSWindow?) -> Bool {
        guard let responder = (window ?? NSApp.keyWindow)?.firstResponder else { return false }
        return responder is NSText || responder is NSTextField
    }

    /// The open row; keys that act on it need him to have chosen it.
    private var current: Need? { needs.first { $0.id == model.openNeed } }
    private var chosen: Need? { current.flatMap { model.drafts[$0.id].chosen ? $0 : nil } }

    private func handle(_ key: NeedKey) -> Bool {
        switch key {
        case .move(let step): return move(step)
        case .toggle:
            guard let need = current ?? needs.first else { return false }
            let open = model.openNeed == need.id
            withMotion(open ? Motion.shut : Motion.fold) { model.openNeed = open ? nil : need.id }
            if !open { model.drafts.choose(need.id) }
            return true
        case .pick(let index): return pick(index)
        case .send:
            guard let need = current else { return false }
            return model.drafts.submit(need, in: model.snapshot, byKey: true)
        case .hold:
            guard let need = chosen, model.snapshot.flatMap({ need.row(in: $0) }) != nil else { return false }
            holding = need
            return true
        case .explain:
            guard let need = chosen, need.ask != nil else { return false }
            Task { await model.act(.decisionExplain, ["id": .string(need.id)], done: "Asked for a plainer explanation") }
            return true
        case .openPR:
            guard let url = current.flatMap(prURL) else { return false }
            NSWorkspace.shared.open(url)
            return true
        case .law:
            guard let need = chosen, let kind = model.snapshot.flatMap({ need.row(in: $0) })?["law_kind"].string else { return false }
            let args: JSON = ["kind": .string(kind), "from": .array([.string(need.id)])]
            Task { await model.act(.townLawMake, args, done: "A law now answers these") }
            return true
        }
    }

    private func move(_ step: Int) -> Bool {
        guard !needs.isEmpty else { return false }
        let at = needs.firstIndex { $0.id == model.openNeed } ?? (step > 0 ? -1 : needs.count)
        let next = needs[min(max(at + step, 0), needs.count - 1)].id
        withMotion(Motion.fold) { model.openNeed = next }
        model.drafts.choose(next)
        return true
    }

    /// On a card with options the key picks one, as a click on it would; on any other row it presses that button.
    private func pick(_ index: Int) -> Bool {
        guard let need = chosen else { return false }
        if let ask = need.ask, ask.gate == nil, ask.plan == nil, ask.options.count > 1 {
            guard ask.options.indices.contains(index) else { return false }
            model.drafts.pick(need.id, index, byKey: true)
            return true
        }
        let choices = NeedChoice.of(need, in: model.snapshot)
        guard choices.indices.contains(index) else { return false }
        return model.drafts.send(choices[index], for: need.id, byKey: true)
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
    let drafts: Drafts

    var body: some View {
        if let waiting = drafts.waiting {
            HStack(spacing: 10) {
                Image(systemName: "paperplane").foregroundStyle(Ink.secondary)
                Text("Sending “\(waiting.choice.label)” for \(waiting.id) in \(Drafts.seconds) s")
                    .font(TextStyle.callout)
                    .foregroundStyle(Ink.secondary)
                Spacer(minLength: 8)
                Button("Undo") { drafts.undo() }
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
struct NeedsBulkBar: View {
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
