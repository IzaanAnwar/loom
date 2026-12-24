import SwiftUI

/// Needs you as loom's core computes it: one line per thing the owner can act on, most blocking first, each with
/// its buttons. A row that can only go after another sits under it. Buttons call the operation the row names
/// (answer a decision, merge a ready PR); loom's core asks for Touch ID where the act needs it.
struct NeedsYouRows: View {
    let model: TodayModel
    @State private var data = PageData("needs_you.get")

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let list = data.value {
                let rows = list["rows"].array
                let held = list["on_hold"].int ?? 0
                PageHeading(title: "Needs you", count: list["count"].int, detail: held > 0 ? "\(held) on hold" : nil)
                if rows.isEmpty { EmptyLine("Nothing needs you.") }
                ForEach(rows, id: \.["id"]) { row in
                    NeedsYouRow(row: row, data: data, model: model, depth: 0)
                }
            } else if let error = data.error {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            } else {
                ProgressView()
            }
            if data.value != nil, let message = data.error ?? data.notice {
                Label(message, systemImage: data.error == nil ? "checkmark.circle" : "exclamationmark.circle")
                    .font(.caption)
                    .foregroundStyle(data.error == nil ? Color.secondary : Color.orange)
            }
        }
        .keepsFresh(data, model, every: 5)
    }
}

/// One row on one line: what to do, how long, what it unblocks, then its state and buttons. Hovering shows what
/// happens if it waits and what waits on it.
private struct NeedsYouRow: View {
    let row: JSON
    let data: PageData
    let model: TodayModel
    let depth: Int
    @State private var typed = ""

    private var id: String { row["id"].text }
    private var state: String { row["state"].string ?? "ready" }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if let after = row["after"].string {
                    Image(systemName: "arrow.turn.down.right").foregroundStyle(.secondary).help("After \(after)")
                }
                stakes
                Text(line).lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 8)
                status
                buttons
            }
            .help(detail)
            .disabled(data.acting)
            ForEach(row["under"].array, id: \.["id"]) { child in
                NeedsYouRow(row: child, data: data, model: model, depth: depth + 1)
            }
        }
        .padding(.leading, CGFloat(depth) * 18)
        .padding(.vertical, depth == 0 ? 6 : 0)
        .padding(.horizontal, depth == 0 ? 10 : 0)
        .background(depth == 0 ? Color.secondary.opacity(0.07) : .clear, in: RoundedRectangle(cornerRadius: 8))
    }

    /// "Merge app#41: change 41 · 1 min · unblocks: the export ships".
    private var line: String {
        var parts = [row["what"].text]
        if let minutes = row["minutes"].int { parts.append("\(minutes) min") }
        if let unblocks = row["unblocks"].string, !unblocks.isEmpty { parts.append("unblocks: \(unblocks)") }
        return parts.joined(separator: " · ")
    }

    private var detail: String {
        var lines = ["If it waits: \(row["if_waits"].text)"]
        let items = row["waiting"]["items"].array.compactMap(\.string)
        if !items.isEmpty { lines.append("Waiting on it: \(items.joined(separator: ", "))") }
        if let hold = row["hold"].string { lines.append("On hold: \(hold)") }
        lines += row["missing"].array.compactMap(\.string).map { "Missing: \($0)" }
        lines += row["folded"].array.compactMap(\.string).map { "Also answers: \($0)" }
        return lines.joined(separator: "\n")
    }

    @ViewBuilder private var stakes: some View {
        switch row["stakes"].string {
        case "prod": StateChip("Prod", tint: .red)
        case "security": StateChip("Security", tint: .red)
        default: EmptyView()
        }
    }

    @ViewBuilder private var status: some View {
        if let progress = row["progress"].string {
            StateChip(progress, tint: progress == "merged" ? .green : progress.hasSuffix("…") ? .blue : .orange)
        }
        switch state {
        case "on_hold": StateChip("On hold", tint: .orange).help(row["hold"].text)
        case "confirm": StateChip("Answered in chat: \(row["chat_answer"].text)", tint: .blue)
        case "not_ready": StateChip("Not ready", tint: .orange).help(row["missing"].array.compactMap(\.string).joined(separator: "\n"))
        default: if let work = row["work_id"].string { ItemLink(id: work) }
        }
    }

    @ViewBuilder private var buttons: some View {
        let actions = row["actions"].array
        if state == "not_ready" || (state == "on_hold" && actions.isEmpty) {
            EmptyView()
        } else if actions.isEmpty {
            TextField("Answer", text: $typed)
                .frame(width: 160)
                .onSubmit { answer(typed) }
        } else {
            ForEach(Array(actions.enumerated()), id: \.offset) { index, action in
                let label = action["label"].text
                let run = { Task { await data.act(model, action["op"].text, action["args"], done: "\(id): \(label)") } }
                if index == 0 {
                    Button(action: { _ = run() }) { buttonLabel(action) }.buttonStyle(.borderedProminent)
                } else {
                    Button(action: { _ = run() }) { buttonLabel(action) }
                }
            }
        }
    }

    private func buttonLabel(_ action: JSON) -> some View {
        HStack(spacing: 4) {
            if action["touch_id"].bool { Image(systemName: "touchid") }
            Text(action["label"].text).lineLimit(1)
        }
    }

    private func answer(_ text: String) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        Task {
            if await data.act(model, "decision.answer", ["id": .string(id), "answer": .string(text)], done: "\(id) answered: \(text)") {
                typed = ""
            }
        }
    }
}
