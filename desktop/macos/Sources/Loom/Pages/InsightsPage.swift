import SwiftUI

/// What loom counts from its facts: one picker in the bar holds every view, under its report (Progress, Releases,
/// Reviews, Learning, Agents). Each view answers one question in its headline, then shows what backs it.
struct InsightsPage: View {
    let model: TodayModel
    /// The view shown; its report follows from it.
    @State private var view = Tab.progress
    @State private var picked = Tab.progress
    /// The days every view that counts over time covers, so their numbers agree.
    @AppStorage(Preference.insightsDays.rawValue) private var days = 30

    enum Report: String, CaseIterable {
        case progress = "Progress", releases = "Releases", reviews = "Reviews", learning = "Learning", agents = "Agents"

        var views: [Tab] {
            switch self {
            case .progress: [.progress, .kpis, .prs]
            case .releases: [.releases, .train]
            case .reviews: [.findings, .profiles]
            case .learning: [.mistakes, .rules, .learning]
            case .agents: [.sessions, .coordination, .capacity]
            }
        }

        var symbol: String {
            switch self {
            case .progress: "chart.bar"
            case .releases: "shippingbox"
            case .reviews: "checkmark.bubble"
            case .learning: "lightbulb"
            case .agents: "person.2"
            }
        }
    }

    /// One view of a report. ⌘K finds each by the names people look for.
    enum Tab: String, CaseIterable {
        case progress = "Overview", kpis = "KPIs", prs = "Pull Requests"
        case releases = "Services", train = "Release Train"
        case findings = "Findings", profiles = "Profiles"
        case mistakes = "Mistakes", rules = "Rules", learning = "What It Learned"
        case sessions = "Sessions", coordination = "Coordination", capacity = "Capacity"

        /// The view a name people look for means.
        init(alias: String) {
            switch alias {
            case "Releases": self = .releases
            case "Reviews", "Quality": self = .findings
            case "Learning": self = .learning
            case "Rules": self = .rules
            case "Mistakes": self = .mistakes
            case "KPIs": self = .kpis
            case "Sessions": self = .sessions
            case "Coordination": self = .coordination
            case "Capacity": self = .capacity
            default: self = .progress
            }
        }

        var report: Report { Report.allCases.first { $0.views.contains(self) } ?? .progress }

        /// What the view reads first, so picking it reads that ahead and the view opens drawn; nil for a view whose
        /// reading changes by the moment.
        func reading(days: Int, team: Bool) -> PageRead? {
            switch self {
            case .progress: team ? InsightsTeam.reading(days: days) : InsightsLocal.reading(days: days)
            case .kpis: InsightsKpi.reading(days: days)
            case .prs: InsightsPullRequests.reading(days: days)
            case .releases: ReleasesStatus.reading(days: days)
            case .train: ReleasesTrain.reading
            case .findings: ReviewFindings.reading(days: days)
            case .profiles: ReviewProfiles.reading
            case .rules: LearningRules.reading
            case .mistakes: nil
            case .learning: LearningLoop.reading(days: days)
            case .sessions: AgentTree.reading
            case .coordination: AgentsCoord.reading
            case .capacity: AgentsCapacity.reading
            }
        }

        /// Whether it counts over a span of days; the rest show how things stand now.
        var countsOverTime: Bool { [.progress, .kpis, .prs, .releases, .findings, .mistakes, .learning].contains(self) }
    }

    var body: some View {
        PageFrame(title: "Insights", subtitle: view.countsOverTime ? "Last \(days) days" : "As it stands now") {
            if view.countsOverTime {
                BarMenu(title: "\(days) Days", symbol: "calendar", help: "The days every report counts") {
                    Picker("Over", selection: $days) {
                        Text("7 Days").tag(7)
                        Text("30 Days").tag(30)
                        Text("90 Days").tag(90)
                    }
                    .pickerStyle(.inline)
                }
            }
            BarMenu(title: picked.rawValue, symbol: picked.report.symbol, help: "Pick a report") {
                Picker("Report", selection: Binding(get: { picked }, set: { pick($0) })) {
                    ForEach(Report.allCases, id: \.self) { report in
                        Section(report.rawValue) {
                            ForEach(report.views, id: \.self) { Text($0.rawValue).tag($0) }
                        }
                    }
                }
                .pickerStyle(.inline)
            }
        } content: {
            ItemHost(model: model) {
                current
                    .id(view)
                    .transition(.pageEnter)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
        }
        .onAppear {
            guard let wanted = model.insightsTab else { return }
            view = wanted
            picked = wanted
            model.insightsTab = nil
        }
        .onChange(of: model.insightsTab) { _, wanted in
            guard let wanted else { return }
            pick(wanted)
            model.insightsTab = nil
        }
    }

    /// The view the bar marks moves on the pick; the page swaps once the new view's answer is read (at most half a
    /// second), so the old view stays until the new one can draw.
    private func pick(_ next: Tab) {
        guard next != picked else { return }
        picked = next
        Task {
            if let reading = next.reading(days: days, team: model.hub == .connected) {
                await PageData.readAhead(model, reading.operation, args: reading.args)
            }
            guard picked == next else { return }
            withMotion(Motion.page) { view = next }
        }
    }

    @ViewBuilder
    private var current: some View {
        switch view {
        case .progress:
            if model.hub == .connected { InsightsTeam(model: model, days: days) } else { InsightsLocal(model: model, days: days) }
        case .kpis: InsightsKpi(model: model, days: days)
        case .prs: InsightsPullRequests(model: model, days: days)
        case .releases: ReleasesStatus(model: model, days: days)
        case .train: ReleasesTrain(model: model)
        case .findings: ReviewFindings(model: model, days: days)
        case .profiles: ReviewProfiles(model: model)
        case .mistakes: LearningMistakes(model: model, days: days)
        case .rules: LearningRules(model: model)
        case .learning: LearningLoop(model: model, days: days)
        case .sessions: AgentTree(model: model)
        case .coordination: AgentsCoord(model: model)
        case .capacity: AgentsCapacity(model: model)
        }
    }
}

/// Whether a loom time falls within the last `days` days.
nonisolated func within(_ value: JSON, days: Int) -> Bool {
    guard let date = value.date else { return false }
    return date >= Date().addingTimeInterval(-Double(days) * 86_400)
}

/// This Mac's own record: what finished each week, how agent runs went, what they used.
private struct InsightsLocal: View {
    let model: TodayModel
    let days: Int
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static func reading(days: Int) -> PageRead { PageRead(.insightsGet, ["window": .string("\(days)d")]) }

    init(model: TodayModel, days: Int) {
        self.model = model
        self.days = days
        _data = State(initialValue: PageData(Self.reading(days: days), answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "Insights") { value in
            let weeks = value["weeks"].array
            let total = { (key: String) in weeks.compactMap { $0[key].double }.reduce(0, +) }
            let runs = total("runs"), failed = total("runs_failed")
            InsightsColumn {
                PageHeadline(title: "\(plural(Int(total("done")), "item")) finished in \(span)",
                             lead: "\(plural(Int(total("merged_prs")), "pull request")) merged and \(plural(Int(total("released")), "release")) recorded on this Mac."
                                 + (model.hub == .notLinked ? " This Mac is linked to no team hub, so these are its own numbers." : ""))
                StatLine(stats: [
                    .init(value: lead(value["lead"]["idea_to_merged"]), label: "half of all items merge within", help: "The median time from an item's creation to its merge"),
                    .init(value: short(runs), label: "agent runs"),
                    .init(value: runs > 0 ? "\(Int((failed / runs * 100).rounded()))%" : "—", label: "of runs failed", isBad: runs > 0 && failed / runs > 0.1),
                    .init(value: short(total("tokens_out")), label: "tokens written by agents"),
                ])
                ChartCard(title: "Finished each week", note: "Items done, and pull requests merged, per week.") {
                    // Done in the finished green; merged PRs only compare, so grey: no other status colour is borrowed.
                    WeekBars(points: points(weeks, [("done", "Items done"), ("merged_prs", "PRs merged")]), series: ["Items done", "PRs merged"],
                             colors: ["Items done": Ink.ok, "PRs merged": Series.neutral], stacked: false)
                }
                ChartCard(title: "Agent runs each week", note: "Runs that ended well, and those that failed or were lost.") {
                    WeekBars(points: weeks.flatMap { week -> [WeekPoint] in
                        guard let start = week["start"].date else { return [] }
                        let failed = week["runs_failed"].double ?? 0
                        return [WeekPoint(week: start, series: "Ended well", value: (week["runs"].double ?? 0) - failed),
                                WeekPoint(week: start, series: "Failed", value: failed)]
                    }, series: ["Ended well", "Failed"], colors: ["Ended well": Series.neutral, "Failed": Series.failed])
                }
                BlockedByLoom(blocked: value["blocked"])
                SectionLabel("How long work takes")
                ForEach([("idea_to_merged", "Created to merged"), ("idea_to_done", "Created to verified"), ("idea_to_prod", "Created to prod"),
                         ("review_wait", "Waiting for review"), ("qa_to_prod", "QA to prod")], id: \.0) { key, name in
                    let stat = value["lead"][key]
                    ReportRow(title: name, detail: (stat["n"].int ?? 0) == 0 ? "None yet" : "From \(plural(stat["n"].int ?? 0, "item"))") {
                        if (stat["n"].int ?? 0) > 0 {
                            Text("half within \(lead(stat))")
                            Text("9 in 10 within \(hours(stat["p90_s"].double.map { $0 / 3600 }))").foregroundStyle(Ink.tertiary)
                        }
                    }
                }
                let failures = value["agents"]["failures"].array
                if !failures.isEmpty {
                    SectionLabel("Why runs failed")
                    CountBars(rows: failures.map { ($0["reason"].text.sentence, $0["n"].double ?? 0) }, tone: Series.failed).padding(.horizontal, 10)
                }
                SectionLabel("Models")
                ForEach(Array(value["models"].array.enumerated()), id: \.offset) { _, row in
                    ReportRow(title: row["model"].text, detail: plural(row["runs"].int ?? 0, "run")) {
                        Text("\(short(row["tokens_out"].double)) written")
                        Text("\(short(row["cache_read"].double)) read from cache").foregroundStyle(Ink.tertiary)
                    }
                }
                SectionLabel("Items that used the most")
                ForEach(Array(value["items"].array.prefix(12).enumerated()), id: \.offset) { _, row in
                    let id = row["work_id"].text
                    ReportRow(title: model.agents.first { $0.id == id }?.short ?? row["title"].string ?? id, detail: id) {
                        Text(plural(row["runs"].int ?? 0, "run"))
                        Text("\(short((row["tokens_in"].double ?? 0) + (row["tokens_out"].double ?? 0))) tokens")
                    }
                }
            }
        }
        .onChange(of: days, initial: true) { _, value in data.args = Self.reading(days: value).args }
        .keepsFresh(data, model, every: 60, key: "\(days)")
    }

    private var span: String { "the last \(days) days" }

    private func lead(_ stat: JSON) -> String { hours(stat["median_s"].double.map { $0 / 3600 }) }

    private func points(_ weeks: [JSON], _ keys: [(String, String)]) -> [WeekPoint] {
        keys.flatMap { key, name in
            weeks.compactMap { week in week["start"].date.map { WeekPoint(week: $0, series: name, value: week[key].double ?? 0) } }
        }
    }
}

/// Time loom itself held work back: runs waiting for the machine or a slot, retries of a busy database, and runs it
/// turned away. The target is near zero, so a day with any shows as a bar. What loom can't record is named.
private struct BlockedByLoom: View {
    let blocked: JSON

    private static let causes = [("gate_s", "Waiting for the machine"), ("queue_s", "Waiting for a slot"), ("busy_s", "Busy database")]
    private static let uncounted = "Not counted: builder starts loom queued, a loom killed outright (SIGKILL), and a record a busy database dropped."

    var body: some View {
        let total = Self.causes.map { blocked[$0.0].double ?? 0 }.reduce(0, +)
        let away = Int(blocked["turned_away"].double ?? 0)
        let days = blocked["days"].array
        let said = total == 0 && away == 0
            ? "None recorded in these days."
            : "\(heldFor(total)) in all\(away > 0 ? ", \(away) run\(away == 1 ? "" : "s") turned away" : ""). Heavy runs that can't start are answered within 30 s, so this should stay near zero."
        ChartCard(title: "Time loom held work back", note: "\(said) \(Self.uncounted)") {
            if !days.isEmpty {
                DayBars(points: days.flatMap { day -> [WeekPoint] in
                    guard let date = day["day"].date else { return [] }
                    return Self.causes.map { WeekPoint(week: date, series: $0.1, value: (day[$0.0].double ?? 0) / 60) }
                }, series: Self.causes.map(\.1), colors: ["Busy database": Series.neutral], unit: { "\(Int($0.rounded()))m" })
            }
            StatLine(stats: Self.causes.map { key, name in
                .init(value: heldFor(blocked[key].double ?? 0), label: name.lowercased(), isBad: (blocked[key].double ?? 0) >= 600)
            } + [.init(value: "\(away)", label: "runs turned away", help: "Sent to CI or refused by loom's guards")])
            .padding(.top, 8)
        }
    }

    /// Seconds as a short span: "40s", "12m", "1.5h".
    private func heldFor(_ seconds: Double) -> String {
        seconds < 60 ? "\(Int(seconds.rounded()))s" : hours(seconds / 3600)
    }
}

/// The team's numbers from the hub: merged and released, time to release, what waited on people, and each member.
private struct InsightsTeam: View {
    let model: TodayModel
    let days: Int
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static func reading(days: Int) -> PageRead { PageRead(.insightsTeam, ["days": .number(Double(days)), "weeks": 12]) }

    init(model: TodayModel, days: Int) {
        self.model = model
        self.days = days
        _data = State(initialValue: PageData(Self.reading(days: days), answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "Insights") { value in content(value) }
            .onChange(of: days, initial: true) { _, value in data.args = Self.reading(days: value).args }
            .keepsFresh(data, model, every: 60, key: "\(days)")
    }

    private func content(_ value: JSON) -> some View {
        let insights = value["insights"], team = insights["team"], charts = value["charts"]
        let weeks = charts["weeks"].array.compactMap(\.date)
        let people = insights["people"].entries.map(\.key)
        return InsightsColumn {
            PageHeadline(title: "\(plural(team["merged"].int ?? 0, "item")) merged in \(days) days",
                         lead: "\(plural(team["released"].int ?? 0, "release")); half reached prod within \(hours(team["assigned_to_released_h"].double)) of getting an owner.")
            StatLine(stats: [
                .init(value: hours(team["waiting_on_people_h"].double), label: "agents waited on people", help: "Hours agents waited for an answer"),
                .init(value: short(team["tokens_per_merge"].double), label: "tokens per merge"),
                .init(value: "\(people.count)", label: people.count == 1 ? "member" : "members"),
            ])
            ChartCard(title: "Verified on QA", note: "Items each member had verified on QA, per week.") {
                WeekBars(points: charts["flow"]["verified"].array.flatMap { JSON.weekly(weeks, $0["values"], $0["person"].text) }, series: people, colors: hues(people))
            }
            ChartCard(title: "Shipped to prod", note: "Items each member shipped, per week.") {
                WeekBars(points: charts["flow"]["shipped"].array.flatMap { JSON.weekly(weeks, $0["values"], $0["person"].text) }, series: people, colors: hues(people))
            }
            SectionLabel("Each member")
            ForEach(insights["people"].entries, id: \.key) { person in
                let n = person.value
                ReportRow(title: person.key, detail: "\(n["reverts"].text) reverts, \(n["mistakes_escaped"].text) mistakes escaped, \(n["mistakes_caught"].text) caught") {
                    Text("\(n["merged"].text) merged")
                    Text("\(n["released"].text) released")
                    Text(hours(n["assigned_to_released_h"].double) + " to release").foregroundStyle(Ink.tertiary)
                }
            }
            let queue = charts["waits"]["queue"].array
            if !queue.isEmpty {
                SectionLabel("Waiting on people now")
                ForEach(Array(queue.enumerated()), id: \.offset) { _, row in
                    ReportRow(title: row["person"].text, detail: "\(plural(row["decisions"].int ?? 0, "decision")), \(plural(row["reviews"].int ?? 0, "review"))") {
                        if let oldest = row["oldest_secs"].double { Text("oldest \(hours(oldest / 3600))").foregroundStyle(Ink.ask) }
                    }
                }
            }
            ChartCard(title: "Cost", note: "Estimated US dollars of model use by each member, per week.") {
                WeekBars(points: charts["cost"]["cost_usd_by_person"].array.flatMap { JSON.weekly(weeks, $0["values"], $0["person"].text) },
                         series: people, colors: hues(people), unit: { String(format: "$%.0f", $0) })
            }
        }
    }
}

extension InsightsTeam {
    /// Each member in their avatar's colour, as the sidebar and Room draw them, never the accent or a status colour.
    fileprivate func hues(_ people: [String]) -> [String: Color] {
        Dictionary(people.map { ($0, AvatarColors.hues[AvatarColors.look(of: $0, in: model.avatarHues).hue]) }) { first, _ in first }
    }
}

/// The KPIs loom keeps, each a median with how widely it spreads, split by repo or kind on request.
private struct InsightsKpi: View {
    let model: TodayModel
    let days: Int
    /// The median and the spread each in its own column, so every row's values line up.
    private static let median: CGFloat = 80, spread: CGFloat = 150
    @State private var by = ""
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static func reading(days: Int) -> PageRead { PageRead(.kpiGet, ["window": .string("\(days)d")]) }

    init(model: TodayModel, days: Int) {
        self.model = model
        self.days = days
        _data = State(initialValue: PageData(Self.reading(days: days), answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "KPIs") { report in
            let kpis = report["kpis"].array
            let merged = kpis.first { $0["id"].string == "lead_time_merged" && $0["shown"].bool }
            let groups = Dictionary(grouping: kpis) { $0["class"].string ?? "" }
            let order = groups.keys.sorted()
            InsightsColumn {
                PageHeadline(title: merged.map { "Half of all work merges within \(format($0["total"]["value"].double, unit: $0["unit"].string))" } ?? "Key numbers",
                             lead: "\(plural(kpis.filter { $0["shown"].bool }.count, "measure")) since \(report["since"].date?.formatted(date: .abbreviated, time: .omitted) ?? "the start"), from \(plural(report["releases"].int ?? 0, "release")).")
                ForEach(order, id: \.self) { group in
                    SectionLabel(group.sentence, top: group == order.first ? 4 : 24)
                    ForEach(Array((groups[group] ?? []).enumerated()), id: \.offset) { _, kpi in
                        let unit = kpi["unit"].string
                        ReportRow(title: kpi["label"].text, detail: Self.detail(kpi)) {
                            if kpi["shown"].bool {
                                Text(format(kpi["total"]["value"].double, unit: unit)).font(TextStyle.rowTitle).foregroundStyle(Ink.label)
                                    .frame(width: Self.median, alignment: .trailing)
                                Text(kpi["total"]["p90"].double.map { "9 in 10 within \(format($0, unit: unit))" } ?? "")
                                    .foregroundStyle(Ink.tertiary).frame(width: Self.spread, alignment: .trailing)
                            }
                        }
                        ForEach(Array(kpi["groups"].array.enumerated()), id: \.offset) { _, value in
                            ReportRow(title: value["key"].text, detail: nil) {
                                Text(format(value["value"].double, unit: unit)).frame(width: Self.median, alignment: .trailing)
                                Text("from \(value["n"].text)").foregroundStyle(Ink.tertiary).frame(width: Self.spread, alignment: .trailing)
                            }
                            .padding(.leading, 18)
                        }
                    }
                }
            }
        }
        .barTools("insights.split") {
            BarMenu(title: by.isEmpty ? "Not Split" : by == "repo" ? "By Repo" : "By Kind", symbol: "square.split.2x1", help: "Split each number by repo or kind") {
                Picker("Split", selection: $by) {
                    Text("Not Split").tag("")
                    Text("By Repo").tag("repo")
                    Text("By Kind").tag("kind")
                }
                .pickerStyle(.inline)
            }
        }
        .onChange(of: "\(days)|\(by)", initial: true) { data.args = JSON.args(["window": .string("\(days)d"), "by": by.isEmpty ? nil : .string(by)]) }
        .keepsFresh(data, model, every: 60, key: "\(days)|\(by)")
    }

    /// How many it is measured from, unless it counts them: a count's value is that number, and "from 12" says nothing.
    private static func detail(_ kpi: JSON) -> String? {
        guard kpi["shown"].bool else { return kpi["reason"].string ?? "Shown once there is enough" }
        return kpi["stat"].string == "count" ? nil : "From \(kpi["total"]["n"].text)"
    }

    private func format(_ value: Double?, unit: String?) -> String {
        guard let value else { return "—" }
        switch unit {
        case "seconds": return hours(value / 3600)
        case "ratio": return String(format: "%.0f%%", value * 100)
        case "tokens": return short(value)
        case "per_week": return String(format: "%.1f a week", value)
        default: return value.rounded() == value ? String(Int(value)) : String(format: "%.1f", value)
        }
    }
}

/// Each person's and each agent's merged pull requests, and what is still open, over the days the bar picks.
private struct InsightsPullRequests: View {
    let model: TodayModel
    let days: Int
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn. loom counts the same
    /// days Overview does, so both say one total.
    static func reading(days: Int) -> PageRead { PageRead(.teamGet, ["days": .number(Double(days))]) }

    init(model: TodayModel, days: Int) {
        self.model = model
        self.days = days
        _data = State(initialValue: PageData(Self.reading(days: days), answered: model))
    }
    /// The median time to merge over the same days, for the lead.
    @State private var kpis = PageData(.kpiGet)
    @State private var open: String?

    /// One author's pull requests merged in the window: loom's count, and its newest few.
    private struct Author {
        let person: JSON
        var id: String { person["id"].text }
        var count: Int { person["merged_count"].int ?? 0 }
        var merged: [JSON] { person["merged"].array }
    }

    var body: some View {
        PageBody(data: data, title: "Pull requests") { team in
            let people = team["people"].array.map(Author.init).filter { $0.count > 0 }.sorted { $0.count > $1.count }
            let agents = byAgent(team["sessions"].array)
            InsightsColumn {
                PageHeadline(title: "\(plural(team["merged_count"].int ?? 0, "pull request")) merged in \(days) days",
                             lead: lead(byPeople: people.reduce(0) { $0 + $1.count },
                                        byAgents: Int(agents.reduce(0) { $0 + $1.count }),
                                        byOthers: team["others_count"].int ?? 0,
                                        open: team["people"].array.compactMap { $0["open_count"].int }.reduce(0, +)))
                if (team["merged_count"].int ?? 0) == 0 {
                    EmptyState(symbol: "arrow.triangle.pull", title: "No pull requests", detail: "None merged in this window.")
                } else {
                    // One measure on both charts, merged in the same days; an agent's PR counts under the agent,
                    // never again under the person its agents write as.
                    if !people.isEmpty {
                        ChartCard(title: "By person", note: "Merged pull requests a person opened without an agent.") {
                            CountBars(rows: people.map { (name(of: $0), Double($0.count)) })
                        }
                    }
                    if !agents.isEmpty {
                        ChartCard(title: "By agent", note: "Merged pull requests each agent opened.") {
                            CountBars(rows: agents, avatars: true)
                        }
                    }
                    if !people.isEmpty {
                        SectionLabel("People")
                        ForEach(people, id: \.id) { list($0) }
                    }
                }
            }
        }
        .onChange(of: days, initial: true) { _, value in
            data.args = Self.reading(days: value).args
            kpis.args = ["window": .string("\(value)d")]
        }
        .keepsFresh(data, model, every: 30, key: "\(days)")
        .keepsFresh(kpis, model, every: 60, key: "\(days)")
    }

    /// Each agent's merged pull requests, its sessions together: an agent that started again is still one agent.
    private func byAgent(_ sessions: [JSON]) -> [(name: String, count: Double)] {
        let counts = sessions.reduce(into: [String: Double]()) { counts, session in
            counts[session["name"].text, default: 0] += session["merged_count"].double ?? 0
        }
        return counts.filter { $0.value > 0 }.map { ($0.key, $0.value) }.sorted { $0.1 > $1.1 || ($0.1 == $1.1 && $0.0 < $1.0) }
    }

    /// Where loom's total came from, people's, agents' and others' shares adding up to it, then how fast they merged
    /// and what is still open.
    private func lead(byPeople: Int, byAgents: Int, byOthers: Int, open: Int) -> String {
        let shares = [(byPeople, "by people"), (byAgents, "by agents"), (byOthers, "by others")].filter { $0.0 > 0 }
        // Named whenever more than one holds some, or others hold any: a total nothing on the page explains is a puzzle.
        let split = shares.count > 1 || byOthers > 0
            ? shares.enumerated().map { i, share in i == 0 ? "\(share.0) opened \(share.1)" : "\(share.0) \(share.1)" }
                .joined(separator: ", ") + ". "
            : ""
        let merge = kpis.value?["kpis"].array.first { $0["id"].string == "lead_time_merged" }?["total"]["value"].double
        let still = "\(plural(open, "pull request")) still open."
        return split + (merge.map { "Median time to merge \(hours($0 / 3600)). " } ?? "") + still
    }

    private func name(of author: Author) -> String {
        author.person["name"].text + (author.person["self"].bool ? " (you)" : "")
    }

    private func list(_ author: Author) -> some View {
        FoldRow(isOpen: open == author.id) {
            FoldHead(title: name(of: author), count: author.count, isOpen: open == author.id) {
                withMotion(open == author.id ? Motion.shut : Motion.fold) { open = open == author.id ? nil : author.id }
            }
        } content: {
            ForEach(author.merged, id: \.["url"]) { pr in
                ReportRow(title: pr["title"].text, detail: "\(pr["repo"].text)#\(pr["number"].text)",
                          action: URL(string: pr["url"].string ?? "").map { url in { Task { await LinkPolicy.open(url, in: model) } } }) {
                    Ago(value: pr["merged_at"])
                }
                .padding(.leading, 22)
            }
            if author.count > author.merged.count {
                Text("The newest \(author.merged.count) of \(author.count)")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                    .padding(.leading, 32).padding(.vertical, 6)
            }
        }
    }
}
