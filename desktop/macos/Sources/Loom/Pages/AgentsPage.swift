// Adapted from loom's web board pages (routes/agents, routes/runs, routes/sessions, routes/coord, routes/team);
// layout after OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The agents at work: live sessions and their subagents as a tree, each run with its stage and heartbeat, the
/// machine's capacity, locks and claims, and each person's merged work.
struct AgentsPage: View {
    let model: TodayModel
    @State private var tab = Tab.live

    enum Tab: String, CaseIterable {
        case live = "Sessions and runs"
        case coord = "Coordination"
        case capacity = "Capacity"
        case team = "Team"
    }

    var body: some View {
        ItemHost(model: model) {
            VStack(alignment: .leading, spacing: 0) {
                HStack { PageTabs(tab: $tab); Spacer() }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 10)
                Divider()
                switch tab {
                case .live: AgentTree(model: model)
                case .coord: AgentsCoord(model: model)
                case .capacity: AgentsCapacity(model: model)
                case .team: AgentsTeam(model: model)
                }
            }
            .navigationTitle("Agents")
        }
    }
}

private enum AgentPick: Hashable {
    case run(String)
    case session(String)
}

private struct AgentTree: View {
    let model: TodayModel
    @State private var data = PageData("agents.list")
    @State private var pick: AgentPick?

    var body: some View {
        HSplitView {
            PageBody(data: data, title: "Agents") { rows in
                let runs = rows.array
                let sessions = Dictionary(grouping: runs) { $0["session_id"].string ?? "" }
                List(selection: $pick) {
                    if runs.isEmpty { EmptyLine("No agent runs are live.") }
                    ForEach(sessions.keys.sorted(), id: \.self) { session in
                        let inSession = sessions[session] ?? []
                        let ids = Set(inSession.compactMap { $0["id"].string })
                        let roots = inSession.filter { run in run["parent_run_id"].string.map { !ids.contains($0) } ?? true }
                        Section {
                            ForEach(roots, id: \.self) { run in
                                runRow(run, all: inSession, depth: 0)
                            }
                        } header: {
                            HStack {
                                Text(session.isEmpty ? "No session" : String(session.prefix(8)))
                                Spacer()
                                if !session.isEmpty {
                                    Button("Session") { pick = .session(session) }.buttonStyle(.link).font(.caption)
                                }
                            }
                        }
                    }
                }
            }
            .frame(minWidth: 340, idealWidth: 420)
            Group {
                switch pick {
                case .run(let id)?: AgentsRunDetail(model: model, id: id)
                case .session(let id)?: AgentsSessionDetail(model: model, id: id)
                case nil: ContentUnavailableView("Pick a run or a session", systemImage: "cpu")
                }
            }
            .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)
        }
        .keepsFresh(data, model, every: 5)
    }

    private func runRow(_ run: JSON, all: [JSON], depth: Int) -> AnyView {
        let children = all.filter { $0["parent_run_id"].string == run["id"].string }
        return AnyView(Group {
            HStack(spacing: 6) {
                Image(systemName: depth == 0 ? "cpu" : "arrow.turn.down.right").foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(run["work"]["title"].string ?? run["kind"].text).lineLimit(1)
                    Text([run["kind"].string, run["work"]["id"].string, run["last"]["type"].string].compactMap { $0 }.joined(separator: " · "))
                        .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                StateChip.stage(run["exec_state"].string)
                AgentsHeartbeat(at: run["last_seen_at"])
            }
            .padding(.leading, CGFloat(depth) * 14)
            .tag(AgentPick.run(run["id"].text))
            ForEach(children, id: \.self) { child in runRow(child, all: all, depth: depth + 1) }
        })
    }
}

/// A run's heartbeat: green while it reported in the last two minutes, orange after, grey once old.
private struct AgentsHeartbeat: View {
    let at: JSON

    var body: some View {
        let age = at.date.map { Date().timeIntervalSince($0) } ?? .infinity
        Circle()
            .fill(age < 120 ? Color.green : age < 900 ? Color.orange : Color.secondary.opacity(0.4))
            .frame(width: 8, height: 8)
            .help(at.date.map { "Last heard \($0.formatted(.relative(presentation: .named)))" } ?? "Never heard")
    }
}

private struct AgentsRunDetail: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData("run.get", args: ["id": .string(id)]))
    }

    var body: some View {
        PageBody(data: data, title: "Run") { view in
            let run = view["run"]
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text(view["names"][id].string ?? run["kind"].text).font(.title3.weight(.semibold))
                        StateChip.stage(run["exec_state"].string)
                        Spacer()
                        AgentsHeartbeat(at: run["last_seen_at"])
                    }
                    if let work = view["work"]["id"].string { ItemLink(id: work, title: view["work"]["title"].string) }
                    Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 4) {
                        GridRow { Text("Started").foregroundStyle(.secondary); Ago(value: run["started_at"]) }
                        GridRow { Text("Model").foregroundStyle(.secondary); Text(run["model"].text) }
                        GridRow { Text("Branch").foregroundStyle(.secondary); Text(run["branch"].text) }
                        GridRow { Text("Folder").foregroundStyle(.secondary); Text(run["cwd"].text).lineLimit(1).truncationMode(.middle) }
                        GridRow {
                            Text("Tokens").foregroundStyle(.secondary)
                            Text("\(run["tokens_in"].text) in · \(run["tokens_out"].text) out · \(run["cache_read"].text) cached")
                        }
                        if let ended = run["end_reason"].string { GridRow { Text("Ended").foregroundStyle(.secondary); Text(ended) } }
                    }
                    if let summary = run["summary"].string { Text(summary).pagePanel() }
                    if !view["parent"].isNull {
                        Text("Parent: \(view["names"][view["parent"]["id"].text].string ?? view["parent"]["id"].text)").foregroundStyle(.secondary)
                    }
                    if !view["children"].array.isEmpty {
                        PageHeading(title: "Subagents", count: view["children"].count)
                        ForEach(view["children"].array, id: \.self) { child in
                            FactRow(title: view["names"][child["id"].text].string ?? child["kind"].text, subtitle: child["summary"].string) {
                                StateChip.stage(child["exec_state"].string)
                            }
                        }
                    }
                    PageHeading(title: "Timeline", count: view["events"].count)
                    ForEach(Array(view["events"].array.suffix(200).reversed().enumerated()), id: \.offset) { _, event in
                        HStack(alignment: .firstTextBaseline) {
                            Text(event["type"].string ?? event["kind"].text).font(.callout.monospaced())
                            Text(eventLine(event)).foregroundStyle(.secondary).lineLimit(1)
                            Spacer()
                            Ago(value: event["ts"])
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 5, key: id)
    }

    private func eventLine(_ event: JSON) -> String {
        let data = event["data"]
        return data["summary"].string ?? data["tool"].string ?? data["text"].string ?? data["command"].string ?? ""
    }
}

private struct AgentsSessionDetail: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData
    @State private var message = ""
    @State private var name = ""

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData("session.get", args: ["id": .string(id)]))
    }

    var body: some View {
        PageBody(data: data, title: "Session") { view in
            let session = view["session"]
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text(session["name"].string ?? String(id.prefix(8))).font(.title3.weight(.semibold))
                        if let status = view["lane"]["status"].string { StateChip.stage(status) }
                        Spacer()
                        AgentsHeartbeat(at: session["last_seen_at"])
                    }
                    Text(session["cwd"].text).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    HStack {
                        TextField("Name", text: $name)
                        Button("Rename") {
                            Task { await data.act(model, "session.name", ["id": .string(id), "name": .string(name)], done: "Renamed") }
                        }
                        .disabled(name.isEmpty || data.acting)
                    }
                    if !view["repos"].array.isEmpty {
                        Text("Repos: \(view["repos"].array.compactMap(\.string).joined(separator: ", "))").foregroundStyle(.secondary)
                    }
                    PageHeading(title: "Claims", count: view["claims"].count)
                    ForEach(view["claims"].array, id: \.self) { claim in
                        FactRow(title: claim["target"].text, subtitle: claim["kind"].string) {
                            Button("Release") {
                                Task { await data.act(model, "claim.release", ["kind": claim["kind"], "target": claim["target"]], done: "Released") }
                            }
                        }
                    }
                    PageHeading(title: "Areas", count: view["areas"].count)
                    ForEach(view["areas"].array, id: \.self) { area in
                        FactRow(title: "\(area["repo"].text) \(area["glob"].string ?? "")", subtitle: area["live"].bool ? "live" : "lapses soon") {
                            Button("Release") {
                                Task { await data.act(model, "area.release", JSON.args(["repo": area["repo"], "glob": area["glob"].isNull ? nil : area["glob"]]), done: "Released") }
                            }
                        }
                    }
                    PageHeading(title: "Messages", count: view["messages"].count)
                    ForEach(view["messages"].array, id: \.self) { message in
                        FactRow(title: message["text"].text, subtitle: "\(message["from_name"].string ?? message["from_actor"].text) → \(message["to"].text)") {
                            Ago(value: message["at"])
                        }
                    }
                    HStack {
                        TextField("Message this session (it reads it on its next turn)", text: $message)
                        Button("Send") {
                            let text = message
                            Task { if await data.act(model, "session.message", ["id": .string(id), "text": .string(text)], done: "Sent") { message = "" } }
                        }
                        .disabled(message.isEmpty || data.acting)
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 6, key: id)
    }
}

private struct AgentsCoord: View {
    let model: TodayModel
    @State private var data = PageData("coord.get")

    var body: some View {
        PageBody(data: data, title: "Coordination") { coord in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 10) {
                        PageStat(label: "builders", value: coord["builders_limit"].isNull ? "\(coord["builders"].text), no ceiling" : "\(coord["builders"].text) of \(coord["builders_limit"].text)")
                        PageStat(label: "queued", value: "\(coord["queue"].count)")
                        PageStat(label: "processes", value: "\(coord["processes"].count)")
                        PageStat(label: "typical build", value: hours(coord["typical_builder_secs"].double.map { $0 / 3600 }))
                    }
                    PageHeading(title: "Machine")
                    Text(coord["health"].entries.map { "\($0.key.words): \($0.value.string ?? "")" }.joined(separator: " · "))
                        .foregroundStyle(.secondary)
                    Text(coord["facts"].entries.filter { $0.value.string != nil }.map { "\($0.key.words): \($0.value.text)" }.joined(separator: " · "))
                        .font(.caption).foregroundStyle(.secondary)
                    if !coord["qa"].isNull {
                        PageHeading(title: "QA slot")
                        Text("Held by \(coord["qa"]["session_name"].string ?? "a session") for \(coord["qa"]["pr_label"].string ?? "its work")")
                    }
                    list("Queue", coord["queue"]) { row in
                        FactRow(title: row["session"].string ?? row["run_id"].text, subtitle: row["work_id"].string) {
                            Text("#\(row["position"].text)").monospacedDigit()
                            Ago(value: row["since"])
                        }
                    }
                    list("Holds", JSON.array(coord["topics"].array + coord["reservations"].array)) { hold in
                        FactRow(title: hold["topic"].string ?? hold["domain"].string ?? hold["name"].text, subtitle: hold["holder"].string ?? hold["session_name"].string) {
                            Ago(value: hold["since"].isNull ? hold["acquired_at"] : hold["since"])
                        }
                    }
                    list("Overlaps", coord["overlaps"]) { overlap in
                        FactRow(title: overlap["what"].string ?? overlap["repo"].text, subtitle: overlap["items"].array.compactMap(\.string).joined(separator: ", ")) {
                            EmptyView()
                        }
                    }
                    list("Processes", coord["processes"]) { process in
                        FactRow(title: "\(process["name"].text) (\(process["pid"].text))",
                                subtitle: [process["holder"].string, process["cwd"].string, process["stop_hint"].string].compactMap { $0 }.joined(separator: " · ")) {
                            if !process["ports"].array.isEmpty { Text(process["ports"].array.compactMap(\.string).joined(separator: ", ")).monospaced() }
                            if let rss = process["rss_bytes"].double { Text(String(format: "%.0f MB", rss / 1_048_576)).foregroundStyle(.secondary) }
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 6)
    }

    @ViewBuilder
    private func list<Row: View>(_ title: String, _ rows: JSON, @ViewBuilder row: @escaping (JSON) -> Row) -> some View {
        PageHeading(title: title, count: rows.count)
        if rows.array.isEmpty { EmptyLine("None.") }
        ForEach(Array(rows.array.enumerated()), id: \.offset) { _, value in row(value) }
    }
}

private struct AgentsCapacity: View {
    let model: TodayModel
    @State private var data = PageData("capacity.get")

    var body: some View {
        PageBody(data: data, title: "Capacity") { capacity in
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(capacity["line"].text).foregroundStyle(.secondary)
                    PageHeading(title: "Limits", count: capacity["limits"].count)
                    ForEach(capacity["limits"].array, id: \.self) { limit in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack {
                                Text(limit["name"].text.words.capitalized)
                                Spacer()
                                Text("\(limit["load"].text) of \(limit["limit"].string ?? "no limit")").monospacedDigit()
                                StateChip.stage(limit["status"].string)
                            }
                            if let total = limit["limit"].double, total > 0 {
                                ProgressView(value: min(limit["load"].double ?? 0, total), total: total)
                            }
                            if let detail = limit["detail"].string { Text(detail).font(.caption).foregroundStyle(.secondary) }
                        }
                    }
                    PageHeading(title: "Locks", count: capacity["domains"].count)
                    ForEach(capacity["domains"].array, id: \.self) { domain in
                        FactRow(title: domain["name"].text, subtitle: domain["lock"].isNull ? "free" : "held by pid \(domain["lock"]["pid"].text) on \(domain["lock"]["host"].text)") {
                            Text(domain["mode"].text).foregroundStyle(.secondary)
                            if domain["conflict"].bool { StateChip("conflict", tint: .red) }
                        }
                    }
                    PageHeading(title: "Queued", count: capacity["queued"].count)
                    ForEach(capacity["queued"].array, id: \.self) { row in
                        FactRow(title: row["run_id"].text, subtitle: row["work_id"].string) { Ago(value: row["since"]) }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 6)
    }
}

private struct AgentsTeam: View {
    let model: TodayModel
    @State private var data = PageData("team.get")

    var body: some View {
        PageBody(data: data, title: "Team") { team in
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Merged and open PRs over the last \(team["days"].text) days, counted from GitHub facts.").foregroundStyle(.secondary)
                    if team["people"].array.isEmpty { EmptyLine("No merged or open PRs in this window.") }
                    ForEach(team["people"].array, id: \.self) { person in
                        DisclosureGroup {
                            ForEach(person["merged"].array, id: \.self) { pr in
                                HStack {
                                    if let url = URL(string: pr["url"].string ?? "") { Link("\(pr["repo"].text)#\(pr["number"].text)", destination: url) }
                                    Text(pr["title"].text).lineLimit(1)
                                    Spacer()
                                    Ago(value: pr["merged_at"])
                                }
                            }
                        } label: {
                            HStack {
                                Text(person["name"].text + (person["self"].bool ? " (you)" : ""))
                                Spacer()
                                Text("\(person["merged_count"].text) merged · \(person["open_count"].text) open").foregroundStyle(.secondary).monospacedDigit()
                            }
                        }
                    }
                    let sessions = team["sessions"].array
                    if !sessions.isEmpty {
                        PageHeading(title: "By session", count: sessions.count)
                        ForEach(sessions, id: \.self) { session in
                            FactRow(title: session["name"].text) { Text("\(session["merged_count"].text) merged").monospacedDigit() }
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 30)
    }
}
