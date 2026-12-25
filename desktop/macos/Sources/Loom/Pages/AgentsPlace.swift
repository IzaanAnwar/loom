import SwiftUI

/// Every agent in one place: the sessions running now, each with its helpers, then the ones from the last 7 days.
/// Rest holds broadcasts for a session, Stop ends its process (or a helper) after Touch ID, Resume opens an ended
/// conversation in a terminal tab, and Restore reopens every one a reboot cut off.
struct AgentsPlace: View {
    let model: TodayModel
    @State private var sessions = PageData(.sessionsList)
    @State private var runs = PageData(.agentsList)
    @State private var paste: PasteLines?
    @State private var pointerInside = false
    /// The rows as they stood when the hold began.
    @State private var shown: AgentRoster?

    /// The pointer is over the list or a dialog is open: no row moves, so a Stop button never slides under a click.
    private var isHeld: Bool { pointerInside || model.shell.stopping != nil || model.shell.itemSheet != nil }

    var body: some View {
        PageFrame(title: "Agents", subtitle: "Running now and the last 7 days") {
            PageBody(data: sessions, title: "the agents") { list in
                let next = roster(list.array)
                content(isHeld ? shown.map { next.held(as: $0) } ?? next : next)
            }
        }
        .keepsFresh(sessions, model, every: 10)
        .keepsFresh(runs, model, every: 5, key: "runs")
        .onChange(of: isHeld) { _, held in
            shown = held ? sessions.value.map { roster($0.array) } : nil
        }
    }

    private func roster(_ list: [JSON]) -> AgentRoster {
        AgentRoster(sessions: list, runs: runs.value?.array ?? [], live: model.liveSessions)
    }

    @ViewBuilder
    private func content(_ roster: AgentRoster) -> some View {
        InsightsColumn {
            PageHeadline(title: roster.headline,
                         lead: "Rest holds broadcasts for an agent until you wake it. Stop ends it and asks for Touch ID. Resume reopens an ended conversation in a terminal tab.")
            if let paste { PastePanel(model: model, paste: paste) { self.paste = nil }.padding(.horizontal, 10) }
            if !roster.cutOff.isEmpty { restoreBanner(roster.cutOff) }
            SectionLabel("Running", count: roster.running.count)
            if roster.running.isEmpty { EmptyState.line("No agent is running.").padding(.horizontal, 10) }
            ForEach(roster.running, id: \.["session_id"]) { session in
                AgentLine(model: model, session: session, helpers: roster.helpers(of: session), data: sessions, isRunning: true)
            }
            SectionLabel("Recent", count: roster.recent.count)
            if roster.recent.isEmpty { EmptyState.line("No other session seen in the last 7 days.").padding(.horizontal, 10) }
            ForEach(roster.recent, id: \.["session_id"]) { session in
                AgentLine(model: model, session: session, helpers: roster.helpers(of: session), data: sessions, isRunning: false)
            }
        }
        .onHover { pointerInside = $0 }
    }

    private func restoreBanner(_ cutOff: [JSON]) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Label("Cut off: \(cutOff.map(AgentRoster.name).joined(separator: ", "))", systemImage: "arrow.clockwise.circle")
                .font(TextStyle.body).foregroundStyle(Ink.secondary).lineLimit(2)
            Spacer(minLength: 8)
            ActionButton(help: "Reopen each in a terminal tab, newest first") {
                let ids = JSON.array(cutOff.map { $0["session_id"] })
                paste = nil
                guard let done = await sessions.fetch(model, .sessionsRestore, ["ids": ids]) else { return }
                model.notice = restoreNotice(done)
                paste = PasteLines(failed: done["failed"].array)
                await sessions.load(model)
            } title: {
                Text("Restore \(cutOff.count)")
            }
            .buttonStyle(.primary)
        }
        .padding(.horizontal, 10)
        .padding(.top, 12)
    }
}

/// The sessions and helpers the Agents page lists: running ones first, each with its helpers. Running sessions and
/// helpers keep the order they started in, so a change of state or activity never moves a row; waiting on the owner
/// shows as a word on the row.
struct AgentRoster {
    let running: [JSON]
    let recent: [JSON]
    let cutOff: [JSON]
    private let runs: [JSON]
    private let resting: Int

    /// `sessions` from `sessions.list`, `runs` from `agents.list`; a session loom lists as live counts as running even
    /// when no process of it was found.
    init(sessions: [JSON], runs: [JSON], live: [AgentBoard.LiveSession]) {
        let listed = Set(live.filter { $0.endedAt == nil }.map(\.id))
        let isRunning = { (s: JSON) in s["running"].int != nil || listed.contains(s["session_id"].text) }
        running = Self.byStart(sessions.filter(isRunning), key: "session_id")
        recent = sessions.filter { !isRunning($0) }
        cutOff = sessions.filter { $0["restore"].bool }
        self.runs = Self.byStart(runs.filter { $0["kind"].string != "session" }, key: "id")
        let rests = Set(live.filter(\.isResting).map(\.id))
        resting = running.filter { rests.contains($0["session_id"].text) }.count
    }

    private init(running: [JSON], recent: [JSON], cutOff: [JSON], runs: [JSON], resting: Int) {
        self.running = running
        self.recent = recent
        self.cutOff = cutOff
        self.runs = runs
        self.resting = resting
    }

    /// This roster with `shown`'s rows where they stood: a row still listed takes its new state in place, one that
    /// ended stays until the hold lets go, and a new one joins at the end of its section.
    func held(as shown: AgentRoster) -> AgentRoster {
        let running = Self.keep(shown.running, next: self.running, key: "session_id")
        let above = Set(running.map { $0["session_id"].text })
        let recent = Self.keep(shown.recent.filter { !above.contains($0["session_id"].text) },
                               next: self.recent.filter { !above.contains($0["session_id"].text) }, key: "session_id")
        return AgentRoster(running: running, recent: recent, cutOff: cutOff,
                           runs: Self.keep(shown.runs, next: runs, key: "id"), resting: resting)
    }

    /// Oldest first by when each started, then by id: a stable order whatever their state.
    static func byStart(_ rows: [JSON], key: String) -> [JSON] {
        rows.sorted { a, b in
            let (x, y) = (a["started_at"].date ?? .distantFuture, b["started_at"].date ?? .distantFuture)
            return x != y ? x < y : a[key].text < b[key].text
        }
    }

    private static func keep(_ shown: [JSON], next: [JSON], key: String) -> [JSON] {
        let fresh = Dictionary(next.map { ($0[key].text, $0) }, uniquingKeysWith: { first, _ in first })
        let had = Set(shown.map { $0[key].text })
        return shown.map { fresh[$0[key].text] ?? $0 } + next.filter { !had.contains($0[key].text) }
    }

    /// A session's helpers, as `agents.list` lists them: live or queued ones, and those lost or cut off unresumed.
    func helpers(of session: JSON) -> [JSON] {
        runs.filter { $0["session_id"].string == session["session_id"].string }
    }

    var headline: String {
        if !cutOff.isEmpty { return "\(plural(cutOff.count, "session")) cut off, ready to restore" }
        if running.isEmpty { return "No agent is running" }
        let rest = resting > 0 ? ", \(resting) resting" : ""
        return "\(plural(running.count, "agent")) running\(rest)"
    }

    static func name(_ session: JSON) -> String {
        session["name"].string ?? String(session["session_id"].text.prefix(8))
    }
}

/// One session: its state, what it is on, its folder, its helpers, and its controls.
private struct AgentLine: View {
    let model: TodayModel
    let session: JSON
    let helpers: [JSON]
    let data: PageData
    let isRunning: Bool

    private var id: String { session["session_id"].text }
    private var name: String { AgentRoster.name(session) }
    private var live: AgentBoard.LiveSession? { model.liveSessions.first { $0.id == id } }
    private var isResting: Bool { live?.isResting == true }

    private var state: SessionState { live?.state ?? (isRunning ? .working : .gone) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 12) {
                // The row's label says the state in words; the dot is not read again.
                HealthDot(state).padding(.top, 5).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Button(name) { model.showAgent(id) }
                            .buttonStyle(.plain)
                            .font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(1)
                            .help("Open \(name)’s page")
                        StateWord(words)
                        if let account = session["account"].string { StateWord(PlainWords.account(account)) }
                        if session["restore"].bool { StateWord("Cut off", isBad: true) }
                    }
                    SessionDescription(session: session, data: data, model: model)
                    Text(session["cwd"].string ?? "Folder unknown").font(TextStyle.mono).foregroundStyle(Ink.tertiary).lineLimit(1)
                        .truncationMode(.middle)
                    if !isRunning { seen }
                }
                Spacer(minLength: 8)
                SessionControls(model: model, id: id, name: name, isRunning: isRunning, isResting: isResting, resume: resume,
                                doing: session["description"]["text"].string)
            }
            ForEach(helpers, id: \.["id"]) { run in AgentHelperLine(model: model, run: run) }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 10)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(name), \(words)")
    }

    /// When it was last seen, and why it will or won't be restored.
    private var seen: some View {
        HStack(spacing: 4) {
            Text("Last seen")
            if let at = session["last_seen_at"].date { Text("\(age(at)) ago") }
            if let why = session["why"].string { Text("· \(why)") }
        }
        .font(TextStyle.detail).foregroundStyle(Ink.tertiary).lineLimit(2)
    }

    /// An ended session always shows Resume: on when loom has its command, else off with why.
    private var resume: ResumeOffer {
        if session["command"].string != nil { return .ready }
        return .off(session["missing"].string ?? "loom has no command for it")
    }

    private var words: String {
        if isResting { return "Resting" }
        if let live { return live.state.phrase(minutes: live.minutes).capitalizedFirst }
        if isRunning { return "Running" }
        return "Ended"
    }
}

/// A helper a session started: what it is on and how it is doing, with Stop while it runs and Resume once it was cut off.
struct AgentHelperLine: View {
    let model: TodayModel
    let run: JSON

    private var id: String { run["id"].text }
    private var work: String? { run["work"]["id"].string ?? run["work_id"].string }
    private var title: String {
        let short = work.flatMap { id in model.agents.first { $0.id == id }?.short } ?? run["work"]["title"].string
        // "Kai/builder-1" names the helper; its part after the slash is enough under its session.
        let helper = run["name"].string.flatMap { $0.split(separator: "/").last.map(String.init) } ?? run["kind"].string?.sentence ?? "Helper"
        return [helper, short.map { "on \($0)" }].compactMap { $0 }.joined(separator: " ")
    }
    private var isLive: Bool { ["running", "validating", "awaiting_owner", "stalled", "queued"].contains(run["exec_state"].text) }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "arrow.turn.down.right").font(Glyph.fold).foregroundStyle(Ink.tertiary).accessibilityHidden(true)
            HealthDot(SessionState(run: run)).accessibilityHidden(true)
            Text(title).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
            if let word = StateWord(state: run["exec_state"].string) { word }
            Spacer(minLength: 8)
            if isLive {
                Button("Stop…", role: .destructive) { model.askToStop(helper: id, name: title, doing: run["work"]["title"].string) }
                    .buttonStyle(.danger)
                    .help("End this helper: asks you to confirm, then for Touch ID")
                    .accessibilityLabel("Stop \(title)")
            } else {
                ActionButton("Resume", help: "Ask its session to start it again from where it ended") {
                    await model.perform(.resume(helper: id, name: title))
                }
            }
        }
        .buttonStyle(.secondary)
        .controlSize(.small)
        .padding(.leading, 20)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(title), \(run["exec_state"].text.replacingOccurrences(of: "_", with: " "))")
    }
}

/// What a restore opened, and each tab that didn't open with why.
private func restoreNotice(_ done: JSON) -> String {
    let opened = done["opened"].array.count
    let failed = done["failed"].array.map { "\($0["name"].text) (\($0["why"].text))" }
    if failed.isEmpty { return "Opened \(opened)" }
    return "Opened \(opened); not opened: \(failed.joined(separator: ", "))"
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
    let model: TodayModel
    let paste: PasteLines
    let dismiss: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Paste this in your terminal", systemImage: "doc.on.clipboard").font(TextStyle.headline).foregroundStyle(Ink.label)
            Text(paste.why).font(TextStyle.detail).foregroundStyle(Ink.secondary)
            Text(paste.lines.joined(separator: "\n")).font(TextStyle.mono).foregroundStyle(Ink.label).textSelection(.enabled)
            HStack {
                Button(paste.lines.count == 1 ? "Copy Resume Command" : "Copy Resume Commands") {
                    Pasteboard.copy(paste.lines.joined(separator: "\n"))
                    model.notice = "Copied. Paste it in a terminal."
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

/// What a session is on, with Edit and Regenerate.
private struct SessionDescription: View {
    let session: JSON
    let data: PageData
    let model: TodayModel
    @State private var editing = false
    @State private var draft = ""

    private var id: JSON { session["session_id"] }

    var body: some View {
        let described = session["description"]
        if editing {
            HStack(spacing: 6) {
                TextField("What this session is on", text: $draft, axis: .vertical).lineLimit(1...2)
                    .accessibilityLabel("Description of \(AgentRoster.name(session))")
                ActionButton {
                    if await data.act(model, .sessionDescribe, ["id": id, "text": .string(draft)], done: "Saved") {
                        editing = false
                    }
                } title: {
                    Text("Save")
                }
                .disabled(draft.trimmed.isEmpty)
                Button("Cancel") { editing = false }
            }
        } else {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(described["text"].string ?? "No description yet")
                    .font(TextStyle.body).foregroundStyle(Ink.secondary).lineLimit(2)
                if described["stale"].bool { StateWord("Items changed", isBad: true) }
                ActionButton(help: "Rewrite it from the session’s recent messages, items and handoffs with a small model") {
                    await data.act(model, .sessionDescribe, ["id": id, "refresh": true], done: "Description updated")
                } title: {
                    Text("Regenerate")
                }
                .buttonStyle(.quietLink)
                Button("Edit") {
                    draft = described["text"].string ?? ""
                    editing = true
                }
                .buttonStyle(.quietLink)
            }
        }
    }
}

extension String {
    /// The text with its first letter a capital: "working" as a state word, "Working".
    var capitalizedFirst: String { prefix(1).uppercased() + dropFirst() }
}
