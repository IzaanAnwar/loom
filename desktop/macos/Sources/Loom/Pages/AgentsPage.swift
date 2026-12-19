// Adapted from loom's web board pages (routes/agents, routes/runs, routes/sessions, routes/coord, routes/team);
// layout after OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The agents at work: each session's runs as a tree, with their state and heartbeat; a run opens in place.
struct AgentTree: View {
    let model: TodayModel
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static let reading = PageRead("agents.list")

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }
    @State private var open: String?

    var body: some View {
        PageBody(data: data, title: "Agents") { rows in
            let runs = rows.array
            let working = runs.filter { ["running", "validating"].contains($0["exec_state"].string ?? "") }
            let sessions = Dictionary(grouping: runs) { $0["session_id"].string ?? "" }
            let order = sessions.keys.sorted { name(sessions[$0] ?? []) < name(sessions[$1] ?? []) }
            InsightsColumn {
                PageHeadline(title: working.isEmpty ? "No helper is at work" : "\(plural(working.count, "helper")) at work",
                             lead: runs.isEmpty ? "Helpers show here while sessions start them."
                                 : "Started by \(plural(sessions.count, "session")). Room counts the sessions themselves. Open a helper to see what it is on and what it used.")
                ForEach(order, id: \.self) { session in
                    let inSession = sessions[session] ?? []
                    let ids = Set(inSession.compactMap { $0["id"].string })
                    let roots = inSession.filter { run in run["parent_run_id"].string.map { !ids.contains($0) } ?? true }
                    HStack {
                        SectionLabel(name(inSession), top: session == order.first ? 0 : 24)
                        if !session.isEmpty {
                            IconButton("bubble.left", help: "Message \(name(inSession))") { model.showSession(session) }
                                .padding(.top, session == order.first ? 0 : 24)
                                .padding(.trailing, 4)
                        }
                    }
                    ForEach(flatten(roots, all: inSession), id: \.run["id"]) { entry in
                        RunRow(model: model, run: entry.run, depth: entry.depth, isOpen: open == entry.run["id"].string) {
                            withMotion(open == entry.run["id"].string ? Motion.shut : Motion.fold) { open = open == entry.run["id"].string ? nil : entry.run["id"].string }
                        }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 5)
    }

    private func name(_ runs: [JSON]) -> String { runs.lazy.compactMap { $0["session_name"].string }.first.map { PlainWords.session($0) } ?? "No session" }

    private func flatten(_ runs: [JSON], all: [JSON], depth: Int = 0) -> [(run: JSON, depth: Int)] {
        runs.flatMap { run in
            [(run, depth)] + flatten(all.filter { $0["parent_run_id"].string == run["id"].string }, all: all, depth: depth + 1)
        }
    }
}

/// One run: what it works on, its kind and state, and whether it reported lately; open, the run's facts.
private struct RunRow: View {
    let model: TodayModel
    let run: JSON
    let depth: Int
    let isOpen: Bool
    let toggle: () -> Void

    var body: some View {
        let work = run["work"]["id"].string ?? run["work_id"].string
        FoldRow(isOpen: isOpen) {
            Button(action: toggle) {
                HStack(spacing: 10) {
                    Image(systemName: "chevron.right").font(Glyph.fold).foregroundStyle(Ink.tertiary)
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                    Heartbeat(at: run["last_seen_at"])
                    VStack(alignment: .leading, spacing: 2) {
                        Text(work.flatMap { id in model.agents.first { $0.id == id }?.short } ?? run["work"]["title"].string ?? work ?? run["kind"].text.sentence)
                            .font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                        Text(detail(work)).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    if let state = StateWord(state: run["exec_state"].string) { state }
                }
                .padding(.leading, 10 + CGFloat(depth) * 18)
                .padding(.trailing, 10)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.row())
            .accessibilityValue(isOpen ? "open" : "folded")
        } content: {
            RunFacts(model: model, id: run["id"].text).padding(.leading, 46 + CGFloat(depth) * 18)
        }
    }
}

extension RunRow {
    /// What tells one helper from another on the same item: its kind, branch, the minute it started and how long it
    /// has been quiet.
    fileprivate func detail(_ work: String?) -> String {
        let quiet = run["last_seen_at"].date.map { Date().timeIntervalSince($0) }.flatMap { $0 > 120 ? "quiet \(span(minutes: Int($0 / 60)))" : nil }
        return [run["kind"].string?.sentence, run["branch"].string, run["started_at"].date.map { "started \(Calendar.current.isDateInToday($0) ? $0.formatted(date: .omitted, time: .shortened) : $0.formatted(.dateTime.day().month(.abbreviated).hour().minute()))" },
                quiet, work].compactMap { $0 }.joined(separator: " · ")
    }
}

/// A run's heartbeat: a turning ring while it reported in the last two minutes, then an empty one.
private struct Heartbeat: View {
    let at: JSON

    var body: some View {
        let age = at.date.map { Date().timeIntervalSince($0) } ?? .infinity
        Group {
            if age < 120 { Spinner(size: 11, color: Ink.secondary) } else { HealthDot(.gone) }
        }
        .frame(width: 12)
        .help(at.date.map { "Last heard \($0.formatted(.relative(presentation: .named)))" } ?? "Never heard")
    }
}

/// What a run is: when it started, its model, branch and folder, what it used, how it ended, and its summary.
private struct RunFacts: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData("run.get", args: ["id": .string(id)]))
    }

    var body: some View {
        Group {
            if let view = data.value {
                let run = view["run"]
                VStack(alignment: .leading, spacing: 8) {
                    Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 5) {
                        fact("Started") { Ago(value: run["started_at"]) }
                        fact("Model") { Text(run["model"].text) }
                        if let branch = run["branch"].string { fact("Branch") { Text(branch).font(TextStyle.mono) } }
                        fact("Folder") { Text(run["cwd"].text).lineLimit(1).truncationMode(.middle) }
                        fact("Used") {
                            Text("\(short(run["tokens_out"].double)) written, \(short(run["cache_read"].double)) read from cache, \(short(run["tokens_in"].double)) new")
                        }
                        if let ended = run["end_reason"].string { fact("Ended") { Text(ended.sentence) } }
                    }
                    if let summary = run["summary"].string {
                        Text(summary).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .font(TextStyle.callout)
                .padding(.vertical, 8)
                .padding(.trailing, 10)
            } else if let error = data.loadError {
                Text(error).font(TextStyle.callout).foregroundStyle(Ink.secondary).padding(.vertical, 8)
            } else {
                LoadingMark().frame(height: 40)
            }
        }
        .keepsFresh(data, model, every: 5, key: id)
    }

    private func fact<Value: View>(_ name: String, @ViewBuilder _ value: () -> Value) -> some View {
        GridRow {
            Text(name).foregroundStyle(Ink.tertiary)
            value().foregroundStyle(Ink.label)
        }
    }
}

/// What agents share on this Mac: builders against their limit, the queue, the QA slot, held topics, overlaps and
/// long-lived processes.
struct AgentsCoord: View {
    let model: TodayModel
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static let reading = PageRead("coord.get")

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "Coordination") { coord in
            let builders = coord["builders"].double ?? 0, limit = coord["builders_limit"].double ?? 0
            let queue = coord["queue"].array
            InsightsColumn {
                PageHeadline(title: "\(Int(builders)) of \(Int(limit)) builders at work",
                             lead: (queue.isEmpty ? "Nothing waits in the queue." : "\(plural(queue.count, "builder")) waiting in the queue.")
                                 + (coord["typical_builder_secs"].double.map { " A build usually takes \(hours($0 / 3600))." } ?? ""))
                Meter(load: builders, limit: limit).padding(.horizontal, 10).padding(.bottom, 8)
                if !queue.isEmpty {
                    SectionLabel("Queue")
                    ForEach(Array(queue.enumerated()), id: \.offset) { _, row in
                        ReportRow(title: row["session"].string ?? "A session", detail: row["work_id"].string.map(model.named)) {
                            Text("#\(row["position"].text)")
                            Ago(value: row["since"])
                        }
                    }
                }
                if !coord["qa"].isNull {
                    SectionLabel("QA slot")
                    ReportRow(title: "Held by \(coord["qa"]["session_name"].string ?? "a session")", detail: coord["qa"]["pr_label"].string)
                }
                let holds = coord["topics"].array + coord["reservations"].array
                if !holds.isEmpty {
                    SectionLabel("Held")
                    ForEach(Array(holds.enumerated()), id: \.offset) { _, hold in
                        ReportRow(title: PlainWords.clipped((hold["value"].string ?? hold["topic"].string ?? hold["domain"].string ?? hold["name"].text).plainLine),
                                  detail: [(hold["holder"].string ?? hold["session_name"].string).map { PlainWords.session($0) }, hold["work_id"].string].compactMap { $0 }.joined(separator: " · ")) {
                            Ago(value: hold["held_at"].isNull ? hold["since"] : hold["held_at"])
                        }
                    }
                }
                let overlaps = coord["overlaps"].array
                if !overlaps.isEmpty {
                    SectionLabel("Working on the same files")
                    ForEach(Array(overlaps.enumerated()), id: \.offset) { _, overlap in
                        ReportRow(title: overlap["what"].string ?? overlap["repo"].text,
                                  detail: overlap["items"].array.compactMap(\.string).map(model.named).joined(separator: ", "))
                    }
                }
                let processes = coord["processes"].array
                if !processes.isEmpty {
                    SectionLabel("Long-lived processes")
                    ForEach(Array(processes.enumerated()), id: \.offset) { _, process in
                        ReportRow(title: process["name"].text,
                                  detail: process["holder"].string.map { "Started by \(PlainWords.session($0))" + (process["stop_hint"].isNull ? "" : ", which has gone quiet") }
                                      ?? "No session started it") {
                            if let rss = process["rss_bytes"].double { Text(String(format: "%.0f MB of memory", rss / 1_048_576)) }
                        }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 6)
    }
}

/// This machine's limits against their load, how much of each model account is used, its locks and what waits.
struct AgentsCapacity: View {
    let model: TodayModel
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static let reading = PageRead("capacity.get")

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "Capacity") { capacity in
            let limits = capacity["limits"].array
            let full = limits.filter { $0["status"].string == "full" }
            InsightsColumn {
                PageHeadline(title: full.isEmpty ? "There is room for more work"
                                 : "No room left: \(full.map { PlainWords.limit($0["name"].text).lowercased() }.joined(separator: " and "))",
                             lead: "New builders wait while a limit is full; heavy runs go one at a time.")
                SectionLabel("Limits", top: 0)
                ForEach(limits, id: \.["name"]) { limit in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(PlainWords.limit(limit["name"].text)).foregroundStyle(Ink.label)
                            Spacer()
                            Text(limit["limit"].isNull ? "\(limit["load"].text), no limit" : "\(limit["load"].text) of \(limit["limit"].text)")
                                .monospacedDigit().foregroundStyle(limit["status"].string == "full" ? Ink.label : Ink.secondary)
                        }
                        if let total = limit["limit"].double, total > 0 { Meter(load: limit["load"].double ?? 0, limit: total) }
                        if let note = PlainWords.limitNote(limit["name"].text, limit["detail"].string, load: limit["load"].double, limit: limit["limit"].double) {
                            Text(note).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                        }
                    }
                    .font(TextStyle.body)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .accessibilityElement(children: .combine)
                }
                let accounts = capacity["accounts"].array
                if !accounts.isEmpty {
                    SectionLabel("Model accounts this week")
                    ForEach(Array(accounts.enumerated()), id: \.offset) { _, account in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(PlainWords.account(account["account"].text == "—" ? "" : account["account"].text)).foregroundStyle(Ink.label)
                                Spacer()
                                Text("\(Int(account["pct"].double ?? 0))% used").monospacedDigit().foregroundStyle(Ink.secondary)
                                if let resets = account["resets_at"].date, resets > Date() {
                                    Text("starts again \(resets.formatted(.relative(presentation: .named)))").foregroundStyle(Ink.tertiary)
                                } else if let read = account["at"].date, !account["fresh"].bool {
                                    Text("last read \(read.formatted(.relative(presentation: .named)))").foregroundStyle(Ink.tertiary)
                                }
                            }
                            Meter(load: account["pct"].double ?? 0, limit: 100)
                        }
                        .font(TextStyle.body)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 8)
                        .accessibilityElement(children: .combine)
                    }
                }
                SectionLabel("Locks")
                ForEach(capacity["domains"].array, id: \.["name"]) { domain in
                    ReportRow(title: PlainWords.lock(domain["name"].text),
                              detail: domain["lock"].isNull ? "Free" : "Held since \(domain["lock"]["acquired_at"].date?.formatted(.relative(presentation: .named)) ?? "a moment ago")") {
                        Text(PlainWords.lockMode(domain["mode"].string))
                        if domain["conflict"].bool { StateWord("Conflict", isBad: true) }
                    }
                }
                let queued = capacity["queued"].array
                if !queued.isEmpty {
                    SectionLabel("Waiting for room")
                    ForEach(Array(queued.enumerated()), id: \.offset) { _, row in
                        ReportRow(title: row["session_name"].string ?? "A run", detail: row["work_id"].string.map(model.named)) { Ago(value: row["since"]) }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 6)
    }
}
