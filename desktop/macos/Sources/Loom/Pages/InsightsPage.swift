// Adapted from loom's web board pages (routes/insights, routes/kpi, routes/hub/insights); layout after OpenBoard
// (MIT). See THIRD_PARTY_NOTICES.md.
import Charts
import SwiftUI

/// What loom counts from facts: the team's progress, this Mac's own record, the KPIs, the releases, and what reviews,
/// mistakes and rules taught. One pop-up in the toolbar picks the report.
struct InsightsPage: View {
    let model: TodayModel
    @State private var tab = Tab.team

    enum Tab: String, CaseIterable {
        case team = "Team"
        case mac = "This Mac"
        case kpis = "KPIs"
        case prs = "Pull Requests"
        case releases = "Releases"
        case train = "Release Train"
        case findings = "Review Findings"
        case profiles = "Review Profiles"
        case mistakes = "Mistakes"
        case rules = "Rules"
        case learning = "Learning"

        /// The report a name people look for means.
        init(alias: String) {
            self = Tab(rawValue: alias) ?? (alias == "Reviews" || alias == "Quality" ? .findings : .team)
        }
    }

    var body: some View {
        ItemHost(model: model) {
            Group {
                switch tab {
                case .team: InsightsTeam(model: model, fallback: { tab = .mac })
                case .mac: InsightsLocal(model: model)
                case .kpis: InsightsKpi(model: model)
                case .prs: InsightsPullRequests(model: model)
                case .releases: ReleasesStatus(model: model)
                case .train: ReleasesTrain(model: model)
                case .findings: ReviewFindings(model: model)
                case .profiles: ReviewProfiles(model: model)
                case .mistakes: LearningMistakes(model: model)
                case .rules: LearningRules(model: model)
                case .learning: LearningLoop(model: model)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .navigationTitle("Insights")
        .toolbar {
            ToolbarItem {
                Picker("Report", selection: $tab) {
                    Section("Progress") { options([.team, .mac, .prs, .kpis]) }
                    Section("Shipping") { options([.releases, .train]) }
                    Section("Quality") { options([.findings, .profiles, .mistakes, .rules, .learning]) }
                }
                .pickerStyle(.menu)
                .help("Pick a report")
            }
        }
        .onChange(of: model.insightsTab, initial: true) { _, wanted in
            guard let wanted else { return }
            tab = wanted
            model.insightsTab = nil
        }
    }

    private func options(_ tabs: [Tab]) -> some View {
        ForEach(tabs, id: \.self) { Text($0.rawValue).tag($0) }
    }
}

/// The time a report covers, in the toolbar beside the report.
private struct WindowPicker<Value: Hashable>: ToolbarContent {
    @Binding var window: Value
    let options: [(Value, String)]

    var body: some ToolbarContent {
        ToolbarItem {
            Picker("Over", selection: $window) {
                ForEach(options, id: \.0) { Text($0.1).tag($0.0) }
            }
            .pickerStyle(.menu)
            .help("The time it covers")
        }
    }
}

/// One point of a weekly series.
private struct InsightsPoint: Identifiable {
    let week: Date
    let series: String
    let value: Double
    var id: String { "\(series)|\(week.timeIntervalSince1970)" }
}

private func points(_ weeks: [Date], _ series: [JSON], value: String = "values", name: String = "person") -> [InsightsPoint] {
    series.flatMap { row in
        row[value].array.enumerated().compactMap { index, v in
            guard weeks.indices.contains(index), let number = v.double else { return nil }
            return InsightsPoint(week: weeks[index], series: row[name].text, value: number)
        }
    }
}

private func line(_ weeks: [Date], _ values: JSON, _ name: String) -> [InsightsPoint] {
    values.array.enumerated().compactMap { index, v in
        guard weeks.indices.contains(index), let number = v.double else { return nil }
        return InsightsPoint(week: weeks[index], series: name, value: number)
    }
}

/// A titled weekly chart that says what it counts and since when, or that it has nothing to show.
private struct InsightsChart: View {
    let title: String
    let counts: String
    let since: Date?
    let data: [InsightsPoint]
    var bars = true

    /// The series in the order they first show, so each keeps its colour as data comes in.
    private var series: [String] { data.reduce(into: []) { seen, point in if !seen.contains(point.series) { seen.append(point.series) } } }

    /// Failures are red; the rest take calm colours in turn, never the orange that means something waits on you.
    private static func color(_ series: String, _ index: Int) -> Color {
        if ["runs failed", "reverts", "mistakes escaped", "red after merge"].contains(series) { return Ink.bad }
        return [Color.blue, .teal, .purple, .green, .indigo, .brown, .cyan, .gray][index % 8]
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.headline)
            Text(counts + (since.map { ", since \($0.formatted(date: .abbreviated, time: .omitted))" } ?? "") + ".")
                .font(.caption).foregroundStyle(.secondary)
            if data.allSatisfy({ $0.value == 0 }) {
                EmptyLine("Nothing recorded yet.")
            } else {
                Chart(data) { point in
                    if bars {
                        BarMark(x: .value("Week", point.week, unit: .weekOfYear), y: .value(title, point.value))
                            .foregroundStyle(by: .value("Who", point.series))
                    } else {
                        LineMark(x: .value("Week", point.week, unit: .weekOfYear), y: .value(title, point.value))
                            .foregroundStyle(by: .value("Who", point.series))
                        PointMark(x: .value("Week", point.week, unit: .weekOfYear), y: .value(title, point.value))
                            .foregroundStyle(by: .value("Who", point.series))
                    }
                }
                .chartForegroundStyleScale(domain: series, range: series.enumerated().map { Self.color($1, $0) })
                .chartYAxis {
                    AxisMarks { value in
                        AxisGridLine()
                        AxisValueLabel { if let n = value.as(Double.self) { Text(n, format: .number.notation(.compactName)) } }
                    }
                }
                .frame(height: 170)
                if data.count < 3 { Text("Too little yet to show a trend.").font(TextStyle.caption).foregroundStyle(Ink.tertiary) }
            }
        }
        .pagePanel()
    }
}

private struct InsightsTeam: View {
    let model: TodayModel
    let fallback: () -> Void
    @State private var days = 30
    @State private var data = PageData("insights.team", args: ["days": 30, "weeks": 12])

    var body: some View {
        Group {
            if model.hub == .notLinked {
                ContentUnavailableView {
                    Label("No hub linked", systemImage: "chart.bar")
                } description: {
                    Text("Team numbers come from the hub you share with your team. This Mac keeps its own.")
                } actions: {
                    Button("Show This Mac", action: fallback)
                }
            } else {
                PageBody(data: data, title: "Insights") { value in content(value) }
            }
        }
        .toolbar { WindowPicker(window: $days, options: [(7, "7 days"), (30, "30 days"), (90, "90 days")]) }
        .onChange(of: days) { _, value in data.args = ["days": .number(Double(value)), "weeks": 12] }
        .keepsFresh(data, model, every: 60, key: "\(days)")
    }

    private func content(_ value: JSON) -> some View {
        let insights = value["insights"]
        let charts = value["charts"]
        let weeks = charts["weeks"].array.compactMap(\.date)
        let since = weeks.first
        return PageScroll {
                Text("From the hub’s facts since \(insights["since"].date?.formatted(date: .abbreviated, time: .omitted) ?? "the start").")
                    .foregroundStyle(.secondary)
                let team = insights["team"]
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 10)], spacing: 10) {
                    PageStat(label: "merged", value: team["merged"].text)
                    PageStat(label: "released", value: team["released"].text)
                    PageStat(label: "median to release", value: hours(team["assigned_to_released_h"].double))
                        .help("The median time from an item getting an owner to its release")
                    PageStat(label: "waiting on people", value: hours(team["waiting_on_people_h"].double))
                    PageStat(label: "tokens per merge", value: tokens(team["tokens_per_merge"].double))
                }
                PageHeading(title: "Each member", count: insights["people"].count)
                if insights["people"].object.isEmpty {
                    EmptyLine("No member has a counted fact in this window yet.")
                } else {
                    Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 6) {
                        GridRow {
                            ForEach(["Member", "Merged", "Released", "To release", "Waits on them", "Reverts", "Escaped", "Caught", "Tokens/merge"], id: \.self) {
                                Text($0).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                            }
                        }
                        Divider().gridCellUnsizedAxes(.horizontal)
                        ForEach(insights["people"].entries, id: \.key) { person in
                            let n = person.value
                            GridRow {
                                Text(person.key)
                                Text(n["merged"].text).monospacedDigit()
                                Text(n["released"].text).monospacedDigit()
                                Text(hours(n["assigned_to_released_h"].double))
                                Text(hours(n["waiting_on_people_h"].double))
                                Text(n["reverts"].text).monospacedDigit()
                                Text(n["mistakes_escaped"].text).monospacedDigit()
                                Text(n["mistakes_caught"].text).monospacedDigit()
                                Text(tokens(n["tokens_per_merge"].double))
                            }
                        }
                    }
                    .pagePanel()
                }
                PageHeading(title: "Progress")
                InsightsChart(title: "Verified on QA", counts: "Items each member had verified on QA, per week", since: since,
                              data: points(weeks, charts["flow"]["verified"].array))
                InsightsChart(title: "Shipped", counts: "Items each member shipped to prod, per week", since: since,
                              data: points(weeks, charts["flow"]["shipped"].array))
                InsightsChart(title: "Start to prod", counts: "Median hours from start to prod, per week", since: since,
                              data: line(weeks, charts["flow"]["start_to_prod_h"], "start to prod") + line(weeks, charts["flow"]["start_to_verified_h"], "start to verified"),
                              bars: false)
                PageHeading(title: "Waits on people")
                let queue = charts["waits"]["queue"].array
                if queue.isEmpty { EmptyLine("Nobody has decisions or reviews waiting on them.") }
                ForEach(Array(queue.enumerated()), id: \.offset) { _, row in
                    FactRow(title: row["person"].text) {
                        Text("\(plural(row["decisions"].int ?? 0, "decision")) · \(plural(row["reviews"].int ?? 0, "review"))").monospacedDigit()
                        if let oldest = row["oldest_secs"].double { Text("oldest \(hours(oldest / 3600))").foregroundStyle(Ink.ask) }
                    }
                }
                InsightsChart(title: "Agent wait", counts: "Hours agents waited on each member’s answer, per week", since: since,
                              data: points(weeks, charts["waits"]["agent_wait_h_by_person"].array))
                PageHeading(title: "Stability")
                InsightsChart(title: "Stability", counts: "Merged changes, reverts, escaped mistakes, flaky tests and red builds after merge, per week",
                              since: since,
                              data: ["merged", "reverts", "mistakes_escaped", "flaky_tests", "red_after_merge"].flatMap { line(weeks, charts["stability"][$0], $0.words) },
                              bars: false)
                InsightsChart(title: "Rework", counts: "Review rounds per change, reopened items and rejected rounds, per week", since: since,
                              data: line(weeks, charts["rework"]["review_rounds"], "review rounds") + line(weeks, charts["rework"]["reopened"], "reopened")
                                  + line(weeks, charts["rework"]["rejected_rounds"], "rejected rounds"),
                              bars: false)
                PageHeading(title: "Token use and cost")
                InsightsChart(title: "Cost", counts: "Estimated US dollars of model use by each member, per week", since: since,
                              data: points(weeks, charts["cost"]["cost_usd_by_person"].array))
                InsightsChart(title: "Tokens", counts: "Tokens used by each member’s agents, per week", since: since,
                              data: points(weeks, charts["cost"]["tokens_by_person"].array))
                let models = charts["cost"]["models"].array
                if !models.isEmpty {
                    ForEach(Array(models.enumerated()), id: \.offset) { _, row in
                        FactRow(title: row["model"].text) {
                            Text(tokens(row["tokens"].double)).monospacedDigit()
                            Text(String(format: "$%.2f", row["cost_usd"].double ?? 0)).monospacedDigit()
                        }
                    }
                }
                let cards = charts["cost"]["per_card"].array
                if !cards.isEmpty {
                    PageHeading(title: "Most expensive cards", count: cards.count)
                    ForEach(Array(cards.enumerated()), id: \.offset) { _, row in
                        FactRow(title: row["title"].text) {
                            Text("\(row["merged"].text) merged").foregroundStyle(.secondary)
                            Text(String(format: "$%.2f", row["cost_usd"].double ?? 0)).monospacedDigit()
                        }
                    }
                }
        }
    }
}

/// Tokens as "12k" or "3.4M".
private func tokens(_ value: Double?) -> String {
    guard let value else { return "—" }
    if value >= 1_000_000 { return String(format: "%.1fM", value / 1_000_000) }
    if value >= 1000 { return String(format: "%.0fk", value / 1000) }
    return String(Int(value))
}

private struct InsightsLocal: View {
    let model: TodayModel
    @State private var window = "90d"
    @State private var data = PageData("insights.get", args: ["window": "90d"])

    var body: some View {
        PageBody(data: data, title: "Insights") { value in
            let weeks = value["weeks"].array
            let starts = weeks.compactMap { $0["start"].date }
            PageScroll {
                    InsightsChart(title: "Finished", counts: "Items done, released and PRs merged, per week", since: starts.first,
                                  data: ["done", "released", "merged_prs"].flatMap { key in
                                      weeks.compactMap { week in week["start"].date.map { InsightsPoint(week: $0, series: key.words, value: week[key].double ?? 0) } }
                                  })
                    InsightsChart(title: "Agent runs", counts: "Agent runs, and those that failed, per week", since: starts.first,
                                  data: ["runs", "runs_failed"].flatMap { key in
                                      weeks.compactMap { week in week["start"].date.map { InsightsPoint(week: $0, series: key.words, value: week[key].double ?? 0) } }
                                  })
                    InsightsChart(title: "Tokens", counts: "Tokens used by agents, per week (input, output and cache)", since: starts.first,
                                  data: weeks.compactMap { week in
                                      week["start"].date.map { start in
                                          InsightsPoint(week: start, series: "tokens",
                                                        value: ["tokens_in", "tokens_out", "cache_read", "cache_write"].compactMap { week[$0].double }.reduce(0, +))
                                      }
                                  })
                    PageHeading(title: "Lead times")
                    ForEach(["idea_to_merged", "idea_to_done", "idea_to_prod", "review_wait", "qa_to_prod"], id: \.self) { key in
                        let stat = value["lead"][key]
                        FactRow(title: key.sentence, subtitle: (stat["n"].int ?? 0) == 0 ? "None yet" : "From \(plural(stat["n"].int ?? 0, "item"))") {
                            if (stat["n"].int ?? 0) > 0 {
                                Text("half within \(hours(stat["median_s"].double.map { $0 / 3600 })), nine in ten within \(hours(stat["p90_s"].double.map { $0 / 3600 }))")
                                    .monospacedDigit().foregroundStyle(.secondary)
                            }
                        }
                    }
                    PageHeading(title: "How runs ended")
                    ForEach(Array(value["agents"]["outcomes"].array.enumerated()), id: \.offset) { _, row in
                        FactRow(title: row["outcome"].text.sentence) { Text(row["n"].text).monospacedDigit() }
                    }
                    let failures = value["agents"]["failures"].array
                    if !failures.isEmpty {
                        PageHeading(title: "Why runs failed", count: failures.count)
                        ForEach(Array(failures.enumerated()), id: \.offset) { _, row in
                            FactRow(title: row["reason"].text) { Text(row["n"].text).monospacedDigit() }
                        }
                    }
                    PageHeading(title: "Models", count: value["models"].count)
                    ForEach(Array(value["models"].array.enumerated()), id: \.offset) { _, row in
                        FactRow(title: row["model"].text, subtitle: plural(row["runs"].int ?? 0, "run")) {
                            Text(tokens(["tokens_in", "tokens_out", "cache_read", "cache_write"].compactMap { row[$0].double }.reduce(0, +))).monospacedDigit()
                        }
                    }
                    PageHeading(title: "Items that used the most", count: value["items"].count)
                    ForEach(Array(value["items"].array.prefix(20).enumerated()), id: \.offset) { _, row in
                        HStack {
                            ItemLink(id: row["work_id"].text, title: row["title"].string)
                            Spacer()
                            Text(plural(row["runs"].int ?? 0, "run")).foregroundStyle(.secondary)
                            Text(tokens(["tokens_in", "tokens_out"].compactMap { row[$0].double }.reduce(0, +))).monospacedDigit()
                        }
                    }
            }
        }
        .toolbar { WindowPicker(window: $window, options: [("30d", "30 days"), ("90d", "90 days"), ("365d", "1 year")]) }
        .onChange(of: window) { _, value in data.args = ["window": .string(value)] }
        .keepsFresh(data, model, every: 60, key: window)
    }
}

private struct InsightsKpi: View {
    let model: TodayModel
    @State private var window = "30d"
    @State private var by = ""
    @State private var data = PageData("kpi.get", args: ["window": "30d"])

    var body: some View {
        PageBody(data: data, title: "KPIs") { report in
            PageScroll {
                        Text("Since \(report["since"].date?.formatted(date: .abbreviated, time: .omitted) ?? report["window"].text) · \(plural(report["releases"].int ?? 0, "release")) recorded")
                            .foregroundStyle(.secondary)
                    let groups = Dictionary(grouping: report["kpis"].array) { $0["class"].string ?? "" }
                    ForEach(groups.keys.sorted(), id: \.self) { group in
                        PageHeading(title: group.sentence, count: groups[group]?.count)
                        ForEach(Array((groups[group] ?? []).enumerated()), id: \.offset) { _, kpi in
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(alignment: .firstTextBaseline) {
                                    Text(kpi["label"].text)
                                    Spacer()
                                    if kpi["shown"].bool {
                                        Text(format(kpi["total"]["value"].double, unit: kpi["unit"].string)).font(.headline).monospacedDigit()
                                        if let p90 = kpi["total"]["p90"].double { Text("nine in ten within \(format(p90, unit: kpi["unit"].string))").foregroundStyle(.secondary) }
                                        Text("from \(kpi["total"]["n"].text)").font(.caption).foregroundStyle(.secondary)
                                    } else {
                                        Text(kpi["reason"].string ?? "shown later").foregroundStyle(.secondary)
                                    }
                                }
                                ForEach(Array(kpi["groups"].array.enumerated()), id: \.offset) { _, value in
                                    HStack {
                                        Text(value["key"].text).foregroundStyle(.secondary)
                                        Spacer()
                                        Text(format(value["value"].double, unit: kpi["unit"].string)).monospacedDigit()
                                        Text("from \(value["n"].text)").font(.caption).foregroundStyle(.secondary)
                                    }
                                    .padding(.leading, 14)
                                }
                            }
                            .pagePanel()
                        }
                    }
            }
        }
        .toolbar {
            WindowPicker(window: $window, options: [("7d", "7 days"), ("30d", "30 days"), ("90d", "90 days")])
            ToolbarItem {
                Picker("Split by", selection: $by) {
                    Text("Not split").tag("")
                    Text("By repo").tag("repo")
                    Text("By kind").tag("kind")
                }
                .pickerStyle(.menu)
                .help("Split each number by repo or kind")
            }
        }
        .onChange(of: [window, by]) { data.args = JSON.args(["window": .string(window), "by": by.isEmpty ? nil : .string(by)]) }
        .keepsFresh(data, model, every: 60, key: "\(window)|\(by)")
    }

    private func format(_ value: Double?, unit: String?) -> String {
        guard let value else { return "—" }
        switch unit {
        case "seconds": return hours(value / 3600)
        case "ratio": return String(format: "%.0f%%", value * 100)
        case "tokens": return tokens(value)
        case "per_week": return String(format: "%.1f / week", value)
        default: return value.rounded() == value ? String(Int(value)) : String(format: "%.1f", value)
        }
    }
}
