import SwiftUI

/// Recent sessions with what each is on: Resume opens a terminal tab on the same conversation; Restore reopens
/// every one cut off; Regenerate rewrites a description from the session's recent work.
struct SessionsPage: View {
    let model: TodayModel
    @State private var data = PageData("sessions.list")

    var body: some View {
        PageBody(data: data, title: "Sessions") { list in
            let restore = list.array.filter { $0["restore"].bool }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if !restore.isEmpty {
                        HStack {
                            Label("\(restore.count) session\(restore.count == 1 ? "" : "s") cut off: \(restore.map(name).joined(separator: ", "))",
                                  systemImage: "arrow.clockwise.circle")
                            Spacer()
                            Button("Restore \(restore.count)") {
                                let ids = JSON.array(restore.map { $0["session_id"] })
                                Task {
                                    guard let done = await data.fetch(model, "sessions.restore", ["ids": ids]) else { return }
                                    data.notice = restoreNotice(done)
                                    await data.load(model)
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(data.acting)
                        }
                        .pagePanel()
                    }
                    PageHeading(title: "Recent sessions", count: list.count, detail: "the last 7 days")
                    if list.array.isEmpty { EmptyLine("No session seen in the last 7 days.") }
                    ForEach(Array(list.array.enumerated()), id: \.offset) { _, session in
                        SessionRow(session: session, data: data, model: model)
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 15)
    }
}

/// What a restore opened, and each tab that didn't open with why.
private func restoreNotice(_ done: JSON) -> String {
    let opened = done["opened"].array.count
    let failed = done["failed"].array.map { "\($0["name"].text) (\($0["why"].text))" }
    if failed.isEmpty { return "Opened \(opened)" }
    return "Opened \(opened); not opened: \(failed.joined(separator: ", "))"
}

private func name(_ session: JSON) -> String {
    session["name"].string ?? String(session["session_id"].text.prefix(8))
}

private struct SessionRow: View {
    let session: JSON
    let data: PageData
    let model: TodayModel
    @State private var editing = false
    @State private var draft = ""

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(name(session)).font(.headline)
                    StateChip(session["runtime"].text)
                    if let account = session["account"].string { StateChip(account, tint: .purple) }
                    if session["running"].int != nil {
                        StateChip("running", tint: .green)
                    } else if session["restore"].bool {
                        StateChip("cut off", tint: .orange)
                    }
                }
                description
                Text(session["cwd"].string ?? "folder unknown").font(.caption.monospaced()).foregroundStyle(.secondary)
                Text("Last seen \(session["last_seen_at"].text) · \(session["why"].text)").font(.caption).foregroundStyle(.tertiary)
                if let command = session["command"].string {
                    Text(command).font(.caption2.monospaced()).foregroundStyle(.tertiary).textSelection(.enabled).lineLimit(1)
                }
            }
            Spacer()
            Button("Resume") {
                Task { await data.act(model, "session.resume", ["id": session["session_id"]], done: "Opened \(name(session))") }
            }
            .disabled(session["running"].int != nil || session["command"].string == nil || data.acting)
            .help(session["running"].int != nil ? "Running now: opening it again would fork its conversation"
                  : session["missing"].string ?? "Open a terminal tab on this conversation")
        }
        .pagePanel()
    }

    private var id: JSON { session["session_id"] }

    @ViewBuilder private var description: some View {
        let described = session["description"]
        if editing {
            HStack(spacing: 6) {
                TextField("What this session is on", text: $draft, axis: .vertical).lineLimit(1...2)
                Button("Save") {
                    Task {
                        if await data.act(model, "session.describe", ["id": id, "text": .string(draft)], done: "Saved") {
                            editing = false
                        }
                    }
                }
                .disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty || data.acting)
                Button("Cancel") { editing = false }
            }
        } else {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(described["text"].string ?? "No description yet").font(.callout).lineLimit(2)
                if described["stale"].bool { StateChip("items changed", tint: .orange) }
                Button("Regenerate") {
                    Task { await data.act(model, "session.describe", ["id": id, "refresh": true], done: "Description updated") }
                }
                .buttonStyle(.link).disabled(data.acting)
                .help("Rewrite it from the session's recent messages, items and handoffs with a small model")
                Button("Edit") {
                    draft = described["text"].string ?? ""
                    editing = true
                }
                .buttonStyle(.link)
            }
        }
    }
}
