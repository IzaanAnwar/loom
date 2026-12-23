import SwiftUI

/// Recent sessions with what each is on: Resume opens a terminal tab on the same conversation; Restore reopens
/// every one cut off; Regenerate rewrites a description from the session's recent work.
struct SessionsPage: View {
    let model: TodayModel
    @State private var data = PageData("sessions.list")
    @State private var paste: PasteLines?

    var body: some View {
        PageFrame(title: "Sessions", subtitle: "The last 7 days") {
            PageBody(data: data, title: "the sessions") { list in
                content(list.array)
            }
        }
        .keepsFresh(data, model, every: 15)
    }

    @ViewBuilder
    private func content(_ sessions: [JSON]) -> some View {
        let restore = sessions.filter { $0["restore"].bool }
        let running = sessions.filter { $0["running"].int != nil }
        InsightsColumn {
            PageHeadline(title: headline(running: running.count, cutOff: restore.count),
                         lead: "Resume opens a terminal tab on the same conversation, in its folder and account.")
            if let paste { PastePanel(paste: paste) { self.paste = nil }.padding(.horizontal, 10) }
            if !restore.isEmpty {
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Label("Cut off: \(restore.map(name).joined(separator: ", "))", systemImage: "arrow.clockwise.circle")
                        .font(TextStyle.body).foregroundStyle(Ink.secondary).lineLimit(2)
                    Spacer(minLength: 8)
                    ActionButton {
                        let ids = JSON.array(restore.map { $0["session_id"] })
                        paste = nil
                        guard let done = await data.fetch(model, "sessions.restore", ["ids": ids]) else { return }
                        model.notice = restoreNotice(done)
                        paste = PasteLines(failed: done["failed"].array)
                        await data.load(model)
                    } title: {
                        Text("Restore \(restore.count)")
                    }
                    .buttonStyle(.borderedProminent)
                }
                .padding(.horizontal, 10)
                .padding(.top, 12)
            }
            SectionLabel("Recent sessions", count: sessions.count)
            if sessions.isEmpty { EmptyState.line("No session seen in the last 7 days.").padding(.horizontal, 10) }
            ForEach(sessions, id: \.["session_id"]) { session in
                SessionRow(session: session, data: data, model: model, paste: $paste)
            }
        }
    }

    private func headline(running: Int, cutOff: Int) -> String {
        if cutOff > 0 { return "\(plural(cutOff, "session")) cut off, ready to restore" }
        if running > 0 { return "\(plural(running, "session")) running" }
        return "No session is running"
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
            Label("Paste this in your terminal", systemImage: "doc.on.clipboard").font(TextStyle.headline).foregroundStyle(Ink.label)
            Text(paste.why).font(TextStyle.detail).foregroundStyle(Ink.secondary)
            Text(paste.lines.joined(separator: "\n")).font(TextStyle.mono).foregroundStyle(Ink.label).textSelection(.enabled)
            HStack {
                Button("Copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(paste.lines.joined(separator: "\n"), forType: .string)
                }
                Button("Dismiss", action: dismiss)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.card).elevation(.raised))
        .overlay(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).strokeBorder(Ink.line))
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
    @State private var editing = false
    @State private var draft = ""

    private var isRunning: Bool { session["running"].int != nil }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            HealthDot(isRunning ? .working : .gone).padding(.top, 5)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Text(name(session)).font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(1)
                    StateWord(session["runtime"].text)
                    if let account = session["account"].string { StateWord(PlainWords.account(account)) }
                    if isRunning {
                        StateWord("Running")
                    } else if session["restore"].bool {
                        StateWord("Cut off", isBad: true)
                    }
                }
                description
                Text(session["cwd"].string ?? "Folder unknown").font(TextStyle.mono).foregroundStyle(Ink.tertiary).lineLimit(1)
                HStack(spacing: 4) {
                    Text("Last seen")
                    Ago(value: session["last_seen_at"])
                    if let why = session["why"].string { Text("· \(why)") }
                }
                .font(TextStyle.detail).foregroundStyle(Ink.tertiary)
            }
            Spacer(minLength: 8)
            ActionButton {
                paste = nil
                guard let done = await data.fetch(model, "session.resume", ["id": session["session_id"]]) else { return }
                paste = PasteLines(why: done["not_opened"].text, lines: done["paste"].string.map { [$0] } ?? [])
                if paste == nil { model.notice = "Opened \(name(session))" }
                await data.load(model)
            } title: {
                Text("Resume")
            }
            .disabled(isRunning || session["command"].string == nil)
            .help(isRunning ? "Running now: opening it again would fork its conversation"
                  : session["missing"].string ?? "Open a terminal tab on this conversation")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 10)
    }

    private var id: JSON { session["session_id"] }

    @ViewBuilder private var description: some View {
        let described = session["description"]
        if editing {
            HStack(spacing: 6) {
                TextField("What this session is on", text: $draft, axis: .vertical).lineLimit(1...2)
                ActionButton {
                    if await data.act(model, "session.describe", ["id": id, "text": .string(draft)], done: "Saved") {
                        editing = false
                    }
                } title: {
                    Text("Save")
                }
                .disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty)
                Button("Cancel") { editing = false }
            }
        } else {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(described["text"].string ?? "No description yet")
                    .font(TextStyle.body).foregroundStyle(Ink.secondary).lineLimit(2)
                if described["stale"].bool { StateWord("Items changed", isBad: true) }
                ActionButton {
                    await data.act(model, "session.describe", ["id": id, "refresh": true], done: "Description updated")
                } title: {
                    Text("Regenerate description")
                }
                .buttonStyle(.link)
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
