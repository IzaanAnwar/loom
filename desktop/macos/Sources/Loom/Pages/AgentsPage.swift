import SwiftUI

/// The agents at work: each session's runs as a tree, with their state and heartbeat; a run opens in place.
struct AgentTree: View {
    let model: TodayModel
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static let reading = PageRead(.agentsList)

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }
    @State private var open: String?

    var body: some View {
        PageBody(data: data, title: "Agents") { rows in
            let runs = rows.array
            let working = runs.filter { SessionState(run: $0) == .working }
            let sessions = Dictionary(grouping: runs) { $0["session_id"].string ?? "" }
            let order = sessions.keys.sorted { name(sessions[$0] ?? []) < name(sessions[$1] ?? []) }
            InsightsColumn {
                HealthStrip(model: model).padding(.bottom, 18)
                PageHeadline(title: working.isEmpty ? "No helper is at work" : "\(plural(working.count, "helper")) at work",
                             lead: runs.isEmpty ? "Helpers show here while sessions start them."
                                 : "Open one to see what it is on and what it used.")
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
        let state = SessionState(run: run)
        FoldRow(isOpen: isOpen) {
            Button(action: toggle) {
                HStack(spacing: 10) {
                    Image(systemName: "chevron.right").font(Glyph.fold).foregroundStyle(Ink.tertiary)
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                    HealthDot(state).frame(width: 12).help(run["last_seen_at"].date.map { "Last heard \(ago($0))" } ?? "Never heard")
                    VStack(alignment: .leading, spacing: 2) {
                        Text(work.flatMap { id in model.agents.first { $0.id == id }?.short } ?? run["work"]["title"].string ?? work ?? run["kind"].text.sentence)
                            .font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                        Text(detail(work)).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    if state == .quiet {
                        StateWord(run["last_seen_at"].date.map { "Quiet \(age($0))" } ?? "Quiet")
                    } else if let word = StateWord(state: run["exec_state"].string) {
                        // A live run says how long since it last reported, so one silent for hours never reads as
                        // one that wrote a minute ago.
                        if state == .working, let seen = run["last_seen_at"].date {
                            StateWord("\(word.text) · \(age(seen))")
                        } else {
                            word
                        }
                    }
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
    /// What tells one helper from another on the same item: its kind, branch and the minute it started.
    fileprivate func detail(_ work: String?) -> String {
        [run["kind"].string?.sentence, run["branch"].string, run["started_at"].date.map { "started \(Calendar.current.isDateInToday($0) ? Clock.time($0) : Clock.dayAndTime($0))" },
         work].compactMap { $0 }.joined(separator: " · ")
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
        _data = State(initialValue: PageData(.runGet, args: ["id": .string(id)]))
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
    static let reading = PageRead(.coordGet)

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "Coordination") { coord in
            let builders = coord["builders"].double ?? 0, limit = coord["builders_limit"].double
            let queue = coord["queue"].array
            InsightsColumn {
                HealthStrip(model: model).padding(.bottom, 18)
                // No limit: no ceiling is set and no build was measured yet.
                PageHeadline(title: limit.map { "\(Int(builders)) of \(Int($0)) builders at work" } ?? "\(Int(builders)) builders at work, no ceiling",
                             lead: (queue.isEmpty ? "Nothing waits in the queue." : "\(plural(queue.count, "builder")) waiting in the queue.")
                                 + (coord["typical_builder_secs"].double.map { " A build usually takes \(hours($0 / 3600))." } ?? ""))
                if let limit {
                    Meter(load: builders, limit: limit, isFull: coord["builders_full"].bool).padding(.horizontal, 10).padding(.bottom, 8)
                }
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
                        // A topic held for an item goes by the item; the words it was held with (often a prompt) are in
                        // the tooltip.
                        let words = (hold["label"].string.map { "\($0) \(hold["value"].text)" } ?? hold["value"].text).plainLine
                        ReportRow(title: hold["work_id"].string.map(model.named) ?? PlainWords.clipped(words),
                                  detail: [hold["holder"].string.map { PlainWords.session($0) }, hold["repo"].string].compactMap { $0 }.joined(separator: " · ")) {
                            Ago(value: hold["held_at"])
                        }
                        .help(words)
                    }
                }
                let overlaps = coord["overlaps"].array
                if !overlaps.isEmpty {
                    SectionLabel("Working on the same files")
                    ForEach(Array(overlaps.enumerated()), id: \.offset) { _, overlap in
                        // The files both touch, then where and who: each holder with its PR.
                        let files = overlap["files"].array.compactMap(\.string)
                        let sides = [overlap["a"], overlap["b"]].map { side in
                            [side["holder"].string, side["pr_label"].string].compactMap { $0 }.joined(separator: " ")
                        }
                        ReportRow(title: files.first.map { ($0 as NSString).lastPathComponent + (files.count > 1 ? " and \(files.count - 1) more" : "") }
                                      ?? overlap["repo"].text,
                                  detail: ([model.repoNames[overlap["repo"].text] ?? overlap["repo"].text] + sides.filter { !$0.isEmpty })
                                      .joined(separator: " · "))
                        .help(files.joined(separator: "\n"))
                    }
                }
                if !SessionHolds(coord).isEmpty {
                    HoldsSection(model: model, data: data, holds: SessionHolds(coord), namesHolder: true)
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
    static let reading = PageRead(.capacityGet)

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
        _team = State(initialValue: PageData(.teamGet, answered: model))
        _info = State(initialValue: PageData(.settingsGet, answered: model))
        _health = State(initialValue: PageData(PageRead.health, answered: model))
    }

    /// The machine's own verdict, so the headline never says there is room while heavy runs wait on it.
    @State private var health: PageData

    /// loom's people list, so a pool or account goes by its person's name as on every other page.
    @State private var team: PageData
    /// The owner's limits and the guards, edited beside what they hold back.
    @State private var info: PageData

    private var people: [String: String] {
        (team.value?["people"].array ?? []).reduce(into: [:]) { names, person in
            if let id = person["id"].string { names[id.lowercased()] = person["name"].string ?? id }
        }
    }

    /// A limit's name inside the headline: lower case, but a person's name keeps its capital.
    private func inLine(_ key: String) -> String {
        let name = PlainWords.limit(key, people: people)
        return key.hasPrefix("pool:") ? name : name.lowercased()
    }

    var body: some View {
        PageBody(data: data, title: "Capacity") { capacity in
            let limits = capacity["limits"].array
            let full = limits.filter { $0["status"].string == "full" }
            InsightsColumn {
                HealthStrip(model: model).padding(.bottom, 18)
                let machineOK = health.value.map { $0["ok"].isNull || $0["ok"].bool } ?? true
                PageHeadline(title: !full.isEmpty ? "No room left: \(full.map { inLine($0["name"].text) }.joined(separator: " and "))"
                                 : machineOK ? "There is room for more work" : "Builders have room; heavy runs wait on this Mac",
                             lead: "New builders wait while a limit is full; heavy runs go one at a time.")
                SectionLabel("Limits", top: 0)
                ForEach(limits, id: \.["name"]) { limit in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(PlainWords.limit(limit["name"].text, people: people)).foregroundStyle(Ink.label)
                            Spacer()
                            Text(limit["limit"].isNull ? "\(limit["load"].text), no limit" : "\(limit["load"].text) of \(limit["limit"].text)")
                                .monospacedDigit().foregroundStyle(limit["status"].string == "full" ? Ink.label : Ink.secondary)
                        }
                        if let total = limit["limit"].double, total > 0 { Meter(load: limit["load"].double ?? 0, limit: total, isFull: ["full", "warn"].contains(limit["status"].string ?? "")) }
                        if let note = PlainWords.limitNote(limit["name"].text, limit["detail"].string, load: limit["load"].double, limit: limit["limit"].double) {
                            Text(note).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                        }
                    }
                    .font(TextStyle.body)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .accessibilityElement(children: .combine)
                }
                if info.value != nil {
                    CapacityEditor(model: model, info: info).padding(.top, 18)
                    GuardRows(info: info).padding(.top, 18)
                }
                let accounts = capacity["accounts"].array
                if !accounts.isEmpty {
                    SectionLabel("Model accounts this week")
                    ForEach(Array(accounts.enumerated()), id: \.offset) { _, account in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(PlainWords.account(account["account"].text == "—" ? "" : account["account"].text, people: people)).foregroundStyle(Ink.label)
                                Spacer()
                                Text("\(Int(account["pct"].double ?? 0))% used").monospacedDigit().foregroundStyle(Ink.secondary)
                                if let resets = account["resets_at"].date, resets > Date() {
                                    Text("starts again \(Clock.dayAndTime(resets))").foregroundStyle(Ink.tertiary)
                                } else if let read = account["at"].date, !account["fresh"].bool {
                                    Text("last read \(ago(read))").foregroundStyle(Ink.tertiary)
                                }
                            }
                            Meter(load: account["pct"].double ?? 0, limit: 100, isFull: account["stopped"].bool, word: "Stopped")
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
                              detail: domain["lock"].isNull ? "Free" : "Held for \(domain["lock"]["acquired_at"].date.map { age($0) } ?? "a moment")") {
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
        .keepsFresh(team, model, every: 300)
        .keepsFresh(health, model, every: 30)
        .keepsFresh(info, model, every: 30)
    }
}
