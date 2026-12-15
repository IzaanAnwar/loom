// Adapted from loom's web board pages (routes/roadmap, routes/planned, routes/progress, routes/overview); layout
// after OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import Charts
import SwiftUI

/// The plan: epics by horizon (now, next, later) with proposed plans as ghost rows to approve, what is planned and
/// the issues not yet triaged, the weekly flow, and what moved this week. Promoting and approving are the owner's.
struct RoadmapPage: View {
    let model: TodayModel
    @State private var tab = Tab.roadmap

    enum Tab: String, CaseIterable {
        case roadmap = "Roadmap"
        case planned = "Planned"
        case progress = "Progress"
        case overview = "This week"
    }

    var body: some View {
        ItemHost(model: model) {
            VStack(alignment: .leading, spacing: 0) {
                HStack { PageTabs(tab: $tab); Spacer() }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 10)
                Divider()
                switch tab {
                case .roadmap: RoadmapEpics(model: model)
                case .planned: RoadmapPlanned(model: model)
                case .progress: RoadmapProgress(model: model)
                case .overview: RoadmapOverview(model: model)
                }
            }
            .navigationTitle("Roadmap")
        }
    }
}

private struct RoadmapEpics: View {
    let model: TodayModel
    @State private var data = PageData("roadmap.get")

    var body: some View {
        PageBody(data: data, title: "Roadmap") { roadmap in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    let changes = roadmap["changes"].array
                    if !changes.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                PageHeading(title: "Plan changes since you last looked", count: changes.count)
                                Button("Mark seen") {
                                    Task { await data.act(model, "roadmap.seen", ["seq": roadmap["seq"]], done: "Marked seen") }
                                }
                            }
                            ForEach(Array(changes.prefix(12).enumerated()), id: \.offset) { _, event in
                                FactRow(title: "\(event["work_id"].text): \(event["type"].string ?? "")",
                                        subtitle: event["data"]["to"].string.map { "to \($0)" } ?? event["actor_id"].string) {
                                    Ago(value: event["ts"])
                                }
                            }
                        }
                        .pagePanel()
                    }
                    ForEach(["now", "next", "later"], id: \.self) { horizon in
                        let epics = roadmap["epics"].array.filter { $0["card"]["horizon"].string == horizon }
                        PageHeading(title: horizon.capitalized, count: epics.count)
                        if epics.isEmpty { EmptyLine("No epics planned for \(horizon).") }
                        ForEach(Array(epics.enumerated()), id: \.offset) { _, epic in
                            RoadmapEpicRow(epic: epic, data: data, model: model)
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 15)
    }
}

private struct RoadmapEpicRow: View {
    let epic: JSON
    let data: PageData
    let model: TodayModel
    @State private var open = false

    private var card: JSON { epic["card"] }
    private var waiting: [JSON] {
        epic["children"].array.filter { $0["horizon"].string != "now" && ["backlog", "todo"].contains($0["state"].string ?? "") }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Button { open.toggle() } label: { Image(systemName: open ? "chevron.down" : "chevron.right") }
                    .buttonStyle(.borderless)
                ItemLink(id: card["id"].text, title: card["title"].string)
                Spacer()
                if let words = epic["progress"]["parts"]["words"].string { Text(words).foregroundStyle(.secondary) }
                StateChip.stage(epic["progress"]["stage"].string ?? card["stage"].string)
                if card["horizon"].string != "now" || !waiting.isEmpty {
                    Button("Put on now") {
                        Task { await data.act(model, "roadmap.promote", ["id": card["id"]], done: "\(card["id"].text) is on now") }
                    }
                    .help("The owner puts the epic and its waiting children on the board. Confirmed with Touch ID.")
                    .disabled(data.acting)
                }
            }
            if let pct = epic["progress"]["parts"]["pct"].double {
                ProgressView(value: pct, total: 100)
            }
            if open {
                ForEach(Array(epic["children"].array.enumerated()), id: \.offset) { _, child in
                    HStack {
                        ItemLink(id: child["id"].text, title: child["title"].string)
                        Spacer()
                        Text(child["horizon"].text).foregroundStyle(.secondary)
                        StateChip.stage(child["stage"].string)
                    }
                    .padding(.leading, 22)
                }
            }
            if !epic["proposal"].isNull {
                let proposal = epic["proposal"]
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Proposed plan by \(proposal["asked_by"].text)").font(.headline)
                        Ago(value: proposal["opened_at"])
                        Spacer()
                        Button("Approve and create") {
                            Task {
                                await data.act(model, "plan.approve", ["id": card["id"], "decision": proposal["decision_id"]],
                                               done: "\(proposal["items"].count) items created under \(card["id"].text)")
                            }
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(data.acting)
                    }
                    ForEach(Array(proposal["items"].array.enumerated()), id: \.offset) { _, item in
                        HStack {
                            Image(systemName: "circle.dashed").foregroundStyle(.secondary)
                            Text(item["title"].text).foregroundStyle(.secondary)
                            Spacer()
                            if let repo = item["repo"].string { Text(repo).font(.caption).foregroundStyle(.tertiary) }
                            Text(item["type"].text).font(.caption).foregroundStyle(.tertiary)
                        }
                    }
                }
                .padding(10)
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(style: StrokeStyle(lineWidth: 1, dash: [4])).foregroundStyle(.secondary.opacity(0.5)))
            }
        }
        .pagePanel()
    }
}

private struct RoadmapPlanned: View {
    let model: TodayModel
    @State private var data = PageData("planned.get")

    var body: some View {
        PageBody(data: data, title: "Planned") { planned in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let free = planned["free_slots"].int { Text("\(plural(free, "builder slot")) free now").foregroundStyle(.secondary) }
                    HStack(alignment: .top, spacing: 14) {
                        column("Now, not on the board", "now", planned["now_off_board"], planned["fits"])
                        column("Next", "next", planned["next"], planned["fits"])
                        column("Later", "later", planned["later"], planned["fits"])
                    }
                    let issues = planned["issues"].array
                    HStack {
                        PageHeading(title: "GitHub issues not planned", count: issues.count,
                                    detail: planned["issues_synced_at"].date.map { "synced \($0.formatted(.relative(presentation: .named)))" })
                        if !issues.isEmpty {
                            Button("Park all") { Task { await data.act(model, "planned.park", ["refs": []], done: "Issues parked") } }
                        }
                    }
                    if issues.isEmpty { EmptyLine("Every open issue is planned or parked.") }
                    ForEach(Array(issues.enumerated()), id: \.offset) { _, issue in
                        HStack {
                            if let url = URL(string: issue["url"].string ?? "") { Link(issue["ref"].text, destination: url) }
                            Text(issue["title"].text).lineLimit(1)
                            Spacer()
                            Menu("Plan") {
                                ForEach(["now", "next", "later"], id: \.self) { horizon in
                                    Button(horizon.capitalized) {
                                        Task { await data.act(model, "planned.issue", ["issue": issue["ref"], "horizon": .string(horizon)], done: "\(issue["ref"].text) planned") }
                                    }
                                }
                            }
                            .fixedSize()
                            Button("Park") { Task { await data.act(model, "planned.park", ["refs": [issue["ref"]]], done: "Parked") } }
                        }
                        .disabled(data.acting)
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 15)
    }

    private func column(_ title: String, _ horizon: String, _ cards: JSON, _ fits: JSON) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            PageHeading(title: title, count: cards.count)
            if cards.array.isEmpty { EmptyLine("Nothing here.") }
            ForEach(Array(cards.array.enumerated()), id: \.offset) { _, card in
                VStack(alignment: .leading, spacing: 3) {
                    ItemLink(id: card["id"].text, title: card["title"].string)
                    HStack {
                        StateChip.stage(card["stage"].string)
                        if !fits[card["id"].text].isNull { StateChip(fits[card["id"].text]["fits"].bool ? "fits now" : "waits on slots") }
                        Spacer()
                        Menu("Move") {
                            ForEach(["now", "next", "later"].filter { $0 != horizon }, id: \.self) { target in
                                Button(target.capitalized) {
                                    Task { await data.act(model, "work.plan", ["id": card["id"], "horizon": .string(target)], done: "Moved to \(target)") }
                                }
                            }
                        }
                        .fixedSize()
                        .controlSize(.small)
                    }
                }
                .pagePanel()
            }
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }
}

private struct RoadmapWeek: Identifiable {
    let start: Date
    let kind: String
    let count: Double
    var id: String { "\(start)\(kind)" }
}

private struct RoadmapProgress: View {
    let model: TodayModel
    @State private var progress = PageData("progress.get", args: ["weeks": 8])
    @State private var flow = PageData("flow.get", args: ["weeks": 12])

    var body: some View {
        PageBody(data: progress, title: "Progress") { value in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    let weeks = value["weeks"].array.flatMap { week -> [RoadmapWeek] in
                        guard let start = week["start"].date else { return [] }
                        return ["merged", "verified", "shipped"].map { RoadmapWeek(start: start, kind: $0, count: week[$0].double ?? 0) }
                    }
                    PageHeading(title: "Work per week", detail: value["record_from"].string.map { "loom’s record starts \($0.prefix(10))" })
                    Text("Merged PRs, items verified on QA and items shipped to prod, per week. Weeks before loom’s record are unknown, not zero.")
                        .font(.caption).foregroundStyle(.secondary)
                    if weeks.allSatisfy({ $0.count == 0 }) {
                        EmptyLine("Nothing merged, verified or shipped in these weeks.")
                    } else {
                        Chart(weeks) { week in
                            BarMark(x: .value("Week", week.start, unit: .weekOfYear), y: .value("Count", week.count))
                                .foregroundStyle(by: .value("What", week.kind))
                                .position(by: .value("What", week.kind))
                        }
                        .frame(height: 200)
                    }
                    PageHeading(title: "Time in each stage")
                    ForEach(Array(value["stages"].array.enumerated()), id: \.offset) { _, stage in
                        FactRow(title: (stage["stage"].string ?? "").words.capitalized, subtitle: "\(plural(stage["n"].int ?? 0, "item"))") {
                            Text("median \(hours(stage["median_h"].double)) · p90 \(hours(stage["p90_h"].double))").monospacedDigit().foregroundStyle(.secondary)
                        }
                    }
                    if let f = flow.value {
                        PageHeading(title: "Flow")
                        HStack(spacing: 10) {
                            PageStat(label: "cycle time, median", value: hours(f["cycle_p50_hours"].double))
                            PageStat(label: "cycle time, 85%", value: hours(f["cycle_p85_hours"].double))
                            PageStat(label: "deploys a week", value: f["dora"]["deploys_per_week"].text)
                            PageStat(label: "change failure rate", value: f["dora"]["change_failure_rate"].double.map { String(format: "%.0f%%", $0 * 100) } ?? "—")
                        }
                        if let p50 = f["forecast"]["p50_date"].string {
                            Text("\(plural(f["forecast"]["remaining"].int ?? 0, "item")) left: likely by \(p50.prefix(10)), 85% sure by \((f["forecast"]["p85_date"].string ?? "—").prefix(10)).")
                        } else {
                            EmptyLine("Not enough finished work to forecast yet.")
                        }
                        let aging = f["aging"].array.filter { $0["old"].bool }
                        if !aging.isEmpty {
                            PageHeading(title: "Aging work", count: aging.count)
                            ForEach(Array(aging.enumerated()), id: \.offset) { _, item in
                                HStack { ItemLink(id: item["id"].text, title: item["title"].string); Spacer(); Text(hours(item["hours"].double)).foregroundStyle(.orange) }
                            }
                        }
                    }
                    let people = value["people"].array
                    if !people.isEmpty {
                        PageHeading(title: "Per person", count: people.count)
                        ForEach(Array(people.enumerated()), id: \.offset) { _, person in
                            FactRow(title: person["name"].text) {
                                Text("\(Int(person["merged"].array.compactMap(\.double).reduce(0, +))) merged · \(Int(person["commits"].array.compactMap(\.double).reduce(0, +))) commits")
                                    .monospacedDigit().foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(progress, model, every: 60)
        .keepsFresh(flow, model, every: 60)
    }
}

private struct RoadmapOverview: View {
    let model: TodayModel
    @State private var data = PageData("overview.get")

    var body: some View {
        PageBody(data: data, title: "This week") { overview in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 10) {
                        ForEach(["started", "merged", "verified", "shipped", "released"], id: \.self) { key in
                            PageStat(label: key, value: overview["counts"][key].text)
                        }
                    }
                    Text("The last 7 days, from recorded facts.").font(.caption).foregroundStyle(.secondary)
                    let ready = overview["ships"]["ready_to_merge"].array
                    if !ready.isEmpty {
                        PageHeading(title: "Ready to merge", count: ready.count)
                        ForEach(Array(ready.enumerated()), id: \.offset) { _, ship in
                            HStack {
                                if let url = URL(string: ship["pr"]["url"].string ?? "") { Link("\(ship["pr"]["repo"].text)#\(ship["pr"]["number"].text)", destination: url) }
                                Text(ship["pr"]["title"].text).lineLimit(1)
                                Spacer()
                                if let work = ship["work"]["id"].string { ItemLink(id: work) }
                            }
                        }
                    }
                    let unreleased = overview["ships"]["done_unreleased"].array
                    if !unreleased.isEmpty {
                        PageHeading(title: "Done, not released", count: unreleased.count)
                        ForEach(Array(unreleased.enumerated()), id: \.offset) { _, work in ItemLink(id: work["id"].text, title: work["title"].string) }
                    }
                    PageHeading(title: "What moved", count: overview["moved"].count)
                    ForEach(Array(overview["moved"].array.prefix(100).enumerated()), id: \.offset) { _, event in
                        let work = overview["works"][event["work_id"].text]
                        HStack {
                            Text((event["type"].string ?? "").replacingOccurrences(of: ".", with: " ")).frame(width: 150, alignment: .leading).foregroundStyle(.secondary)
                            if let id = event["work_id"].string { ItemLink(id: id, title: work["title"].string) }
                            Spacer()
                            Ago(value: event["ts"])
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 30)
    }
}
