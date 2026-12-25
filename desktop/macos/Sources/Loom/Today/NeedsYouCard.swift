import SwiftUI

/// An open Needs-you row that no ask card answers: a ready PR's Merge, or an ask on hold or waiting on its PR. It says
/// what it unblocks, what waiting costs, why it is held or not ready, and offers only the buttons loom's core gives
/// it; loom asks for Touch ID where the act needs it.
struct NeedsYouCard: View {
    let row: JSON
    let model: TodayModel
    /// What the ask says to do, for a chore.
    var detail: String?
    /// The ask's card, for its fields to copy.
    var card: JSON?

    @Environment(SendLater.self) private var later: SendLater?
    /// The Apply button of an ordinary setting waits on this sheet, which names the key, its value now and the new one.
    @State private var applying: JSON?

    private var state: String { row["state"].string ?? "ready" }

    /// What a row's button may run: merge a ready PR, take a row off hold, answer an ask, put a chore off, run its
    /// script or apply its setting. Nothing else is sent.
    static let buttonOps: [LoomOp] = [.needsYouMerge, .needsYouHold, .decisionAnswer, .needsYouRemind, .needsYouRun, .needsYouApply]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let detail, !detail.isEmpty {
                Text(detail).font(TextStyle.body).foregroundStyle(Ink.label).textSelection(.enabled)
            }
            if let card { AskFacts(card: card) }
            if !row["script"].isNull { ScriptBox(script: row["script"]) }
            if !row["apply"].isNull {
                Text("Sets \(row["apply"]["key"].text) = \(row["apply"]["value"].text) (now \(Self.current(row)))")
                    .font(TextStyle.code)
                    .foregroundStyle(Ink.label)
                    .textSelection(.enabled)
            }
            if let unblocks = row["unblocks"].string, !unblocks.isEmpty {
                Text("Unblocks \(unblocks)").font(TextStyle.body).foregroundStyle(Ink.label)
            }
            if let waits = row["if_waits"].string, !waits.isEmpty {
                Text("If it waits: \(waits)").font(TextStyle.callout).foregroundStyle(Ink.secondary)
            }
            ForEach(reasons, id: \.self) { reason in
                Label(reason, systemImage: state == "on_hold" ? "pause.circle" : "clock")
                    .font(TextStyle.callout)
                    .foregroundStyle(Ink.ask)
            }
            ForEach(row["folded"].array.compactMap(\.string), id: \.self) { folded in
                Text("Also answers \(folded)").font(TextStyle.callout).foregroundStyle(Ink.secondary)
            }
            SameSubject(row: row)
            HStack(spacing: 10) {
                if let progress = row["progress"].string {
                    Text(progress).font(TextStyle.callout).foregroundStyle(progress == "merged" ? Ink.ok : Ink.secondary)
                }
                if let url = row["pr_url"].string.flatMap(URL.init(string:)) {
                    Link(destination: url) { Label("Open the Pull Request", systemImage: "arrow.up.right") }
                        .buttonStyle(.secondary)
                }
                Spacer(minLength: 8)
                ForEach(Array(row["actions"].array.enumerated()), id: \.offset) { index, action in
                    button(action, primary: index == 0)
                }
            }
            .font(TextStyle.body)
        }
        .confirmationDialog(applyTitle, isPresented: Binding(get: { applying != nil }, set: { if !$0 { applying = nil } })) {
            Button("Apply") {
                if let action = applying { send(.needsYouApply, action["args"], label: action["label"].text, touchID: false) }
                applying = nil
            }
            Button("Cancel", role: .cancel) { applying = nil }
        } message: {
            Text(applyMessage)
        }
    }

    /// Why it can't go yet: its hold, or what its PR still lacks.
    private var reasons: [String] {
        switch state {
        case "on_hold": [row["hold"].string.map { "On hold: \($0)" } ?? "On hold"]
        case "not_ready": row["missing"].array.compactMap(\.string).map { "Not ready: \($0)" }
        default: []
        }
    }

    @ViewBuilder
    private func button(_ action: JSON, primary: Bool) -> some View {
        let label = action["label"].text
        let tap = {
            guard let op = Self.buttonOps.first(where: { $0.rawValue == action["op"].string }) else { return }
            if op == .needsYouApply && !action["touch_id"].bool {
                applying = action
                return
            }
            send(op, action["args"], label: label, touchID: action["touch_id"].bool)
        }
        let content = HStack(spacing: 4) {
            if action["touch_id"].bool { Image(systemName: "touchid") }
            Text(label).lineLimit(1)
        }
        Group {
            if primary {
                Button(action: tap) { content }.buttonStyle(.primary)
            } else {
                Button(action: tap) { content }.buttonStyle(.secondary)
            }
        }
        .accessibilityLabel(action["touch_id"].bool ? "\(label), with Touch ID" : label)
    }

    private var applyTitle: String { "Apply \(row["apply"]["key"].text)?" }

    private var applyMessage: String {
        let apply = row["apply"]
        return "\(apply["key"].text) changes from \(Self.current(row)) to \(apply["value"].text)."
    }

    /// The setting's value now, or "unset".
    static func current(_ row: JSON) -> String {
        guard let now = row["apply"]["current"].string, !now.isEmpty else { return "unset" }
        return now
    }

    /// Sends a button's act: one that takes no Touch ID waits 10 seconds for Undo first; a Touch ID dialog is its own
    /// confirmation, so that one goes at once.
    private func send(_ op: LoomOp, _ args: JSON, label: String, touchID: Bool) {
        let (model, id) = (model, row["id"].text)
        if let later, !touchID {
            later.send(id: id, words: label) { await model.act(op, args, done: "\(id): \(label)") }
        } else {
            Task { await model.act(op, args, done: "\(id): \(label)") }
        }
    }
}

/// The script a Run ask runs, exactly as loom read it at the hash its button is pinned to: its path, where it runs,
/// and its whole text, monospaced and scrollable.
struct ScriptBox: View {
    let script: JSON

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(script["path"].text) · runs in \(script["cwd"].text) · \(String(script["sha256"].text.prefix(12)))")
                .font(TextStyle.caption)
                .foregroundStyle(Ink.secondary)
                .textSelection(.enabled)
            if script["changed"].bool {
                Label("The script changed since it was asked: ask again to run it", systemImage: "exclamationmark.triangle")
                    .font(TextStyle.callout)
                    .foregroundStyle(Ink.ask)
            } else if script["started"].string != nil {
                Label("Run from Needs you", systemImage: "play.circle").font(TextStyle.callout).foregroundStyle(Ink.secondary)
            }
            if let text = script["text"].string {
                ScrollView([.vertical, .horizontal]) {
                    Text(text)
                        .font(TextStyle.code)
                        .foregroundStyle(Ink.label)
                        .textSelection(.enabled)
                        .fixedSize()
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 220)
                .background(RoundedRectangle(cornerRadius: Radius.control, style: .continuous).fill(Ink.fill))
                .accessibilityLabel("The script's text")
            }
        }
    }
}

/// Asks about the same tag, PR or item, folded under this row; each keeps its own answer in the list.
struct SameSubject: View {
    let row: JSON

    var body: some View {
        ForEach(row["same"].array.map { "\($0["id"].text): \($0["what"].text)" }, id: \.self) { same in
            Text("Same subject: \(same)").font(TextStyle.callout).foregroundStyle(Ink.secondary)
        }
    }
}
