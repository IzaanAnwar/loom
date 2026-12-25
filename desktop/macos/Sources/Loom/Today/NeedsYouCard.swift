import SwiftUI

/// An open Needs-you row that no ask card answers: a ready PR's Merge, or an ask on hold or waiting on its PR. It says
/// what it unblocks, what waiting costs, why it is held or not ready, and offers only the buttons loom's core gives
/// it; loom asks for Touch ID where the act needs it.
struct NeedsYouCard: View {
    let row: JSON
    let model: TodayModel

    private var state: String { row["state"].string ?? "ready" }

    /// What a row's button may run: merge a ready PR, take a row off hold, answer an ask. Nothing else is sent.
    private static let buttonOps: [LoomOp] = [.needsYouMerge, .needsYouHold, .decisionAnswer]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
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
                Text("Also answers \(folded)").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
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
            Task { await model.act(op, action["args"], done: "\(row["id"].text): \(label)") }
        }
        let content = HStack(spacing: 4) {
            if action["touch_id"].bool { Image(systemName: "touchid") }
            Text(label).lineLimit(1)
        }
        if primary {
            // The card is open only while the keys are on it: ⌘↩ sends its first answer, unless search has ⌘↩.
            Button(action: tap) { content }.buttonStyle(.primary)
                .keyboardShortcut(model.search ? nil : KeyboardShortcut(.return, modifiers: .command))
        } else {
            Button(action: tap) { content }.buttonStyle(.secondary)
        }
    }
}
