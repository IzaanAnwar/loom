import SwiftUI

/// Recent sessions: Resume opens a terminal tab on the same conversation; Restore reopens every one cut off.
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
                                Task { await data.act(model, "sessions.restore", ["ids": ids], done: "Opening \(restore.count)") }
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

private func name(_ session: JSON) -> String {
    session["name"].string ?? String(session["session_id"].text.prefix(8))
}

private struct SessionRow: View {
    let session: JSON
    let data: PageData
    let model: TodayModel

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
}
