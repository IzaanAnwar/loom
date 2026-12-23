import AppKit
import SwiftUI

/// Recent sessions with what each is on: Resume opens a terminal tab on the same conversation; Restore reopens
/// every one cut off; Regenerate rewrites a description from the session's recent work.
struct SessionsPage: View {
    let model: TodayModel
    @State private var data = PageData("sessions.list")
    @State private var paste: PasteLines?
    @State private var restoring = false

    var body: some View {
        PageBody(data: data, title: "Sessions") { list in
            let restore = list.array.filter { $0["restore"].bool }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let paste { PastePanel(paste: paste) { self.paste = nil } }
                    if !restore.isEmpty {
                        HStack {
                            Label("\(restore.count) session\(restore.count == 1 ? "" : "s") cut off: \(restore.map(name).joined(separator: ", "))",
                                  systemImage: "arrow.clockwise.circle")
                            Spacer()
                            Button("Restore \(restore.count)") {
                                let ids = JSON.array(restore.map { $0["session_id"] })
                                paste = nil
                                restoring = true
                                Task {
                                    defer { restoring = false }
                                    guard let done = await data.fetch(model, "sessions.restore", ["ids": ids]) else { return }
                                    data.notice = restoreNotice(done)
                                    paste = PasteLines(failed: done["failed"].array)
                                    await data.load(model)
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(data.acting || restoring)
                        }
                        .pagePanel()
                    }
                    PageHeading(title: "Recent sessions", count: list.count, detail: "the last 7 days")
                    if list.array.isEmpty { EmptyLine("No session seen in the last 7 days.") }
                    ForEach(Array(list.array.enumerated()), id: \.offset) { _, session in
                        SessionRow(session: session, data: data, model: model, paste: $paste)
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 15)
    }
}

/// Commands loom couldn't open a tab for, for the person to paste, and why.
private struct PasteLines {
    let why: String
    let lines: [String]

    init?(why: String, lines: [String]) {
        guard !lines.isEmpty else { return nil }
        self.why = why
        self.lines = lines
    }

    init?(failed: [JSON]) {
        let pastable = failed.filter { $0["paste"].string != nil }
        self.init(why: pastable.map { $0["why"].text }.first ?? "", lines: pastable.compactMap { $0["paste"].string })
    }
}

/// "Paste this in your terminal", with the commands and a Copy button.
private struct PastePanel: View {
    let paste: PasteLines
    let dismiss: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Paste this in your terminal", systemImage: "doc.on.clipboard").font(.headline)
            Text(paste.why).font(.caption).foregroundStyle(.secondary)
            Text(paste.lines.joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled)
            HStack {
                Button("Copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(paste.lines.joined(separator: "\n"), forType: .string)
                }
                Button("Dismiss", action: dismiss)
            }
        }
        .pagePanel()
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
    @Binding var paste: PasteLines?
    @State private var resuming = false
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
                paste = nil
                resuming = true
                Task {
                    defer { resuming = false }
                    guard let done = await data.fetch(model, "session.resume", ["id": session["session_id"]]) else { return }
                    paste = PasteLines(why: done["not_opened"].text, lines: done["paste"].string.map { [$0] } ?? [])
                    if paste == nil { data.notice = "Opened \(name(session))" }
                    await data.load(model)
                }
            }
            .disabled(session["running"].int != nil || session["command"].string == nil || data.acting || resuming)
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
