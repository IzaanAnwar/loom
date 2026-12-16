// Adapted from loom's web board item page (routes/work); layout after OpenBoard's task panel (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// An item's full page, deeper than the board's panel: where it stands and why, its proof matrix, PRs with CI and
/// review, evidence, runs, the thread with comments, the handoff note, the plan with its checkpoints, and its facts.
/// The stage comes from facts only; this page changes the plan (now, next, later), never the stage.
struct WorkPage: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData
    @State private var plan: PageData
    @State private var tab = Tab.overview
    @Environment(\.dismiss) private var dismiss

    enum Tab: String, CaseIterable {
        case overview = "Overview"
        case prs = "PRs"
        case evidence = "Evidence"
        case runs = "Runs"
        case thread = "Thread"
        case handoff = "Handoff"
        case plan = "Plan"
        case facts = "Facts"
    }

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData("work.get", args: ["id": .string(id)]))
        _plan = State(initialValue: PageData("work.plan.live", args: ["id": .string(id)]))
    }

    var body: some View {
        PageBody(data: data, title: id) { view in
            VStack(alignment: .leading, spacing: 0) {
                WorkHeader(view: view, data: data, model: model, close: { dismiss() })
                    .padding(.horizontal, 20)
                    .padding(.top, 16)
                HStack {
                    PageTabs(tab: $tab)
                    Spacer()
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 10)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        switch tab {
                        case .overview: WorkOverview(view: view)
                        case .prs: WorkPrs(view: view, data: data, model: model)
                        case .evidence: WorkEvidence(view: view)
                        case .runs: WorkRuns(view: view)
                        case .thread: WorkThread(view: view, data: data, model: model, id: id)
                        case .handoff: WorkHandoff(view: view, data: data, model: model, id: id)
                        case .plan: WorkPlan(plan: plan, model: model, id: id)
                        case .facts: WorkFacts(view: view)
                        }
                    }
                    .padding(20)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .keepsFresh(data, model, every: 10, key: id)
        .task(id: tab) { if tab == .plan { await plan.load(model) } }
        .onExitCommand { dismiss() }
    }
}

private struct WorkHeader: View {
    let view: JSON
    let data: PageData
    let model: TodayModel
    let close: () -> Void

    private var work: JSON { view["work"] }

    private var horizon: Binding<String> {
        Binding(get: { work["horizon"].string ?? "now" }, set: { value in
            Task { await data.act(model, "work.plan", ["id": work["id"], "horizon": .string(value)], done: "Planned for \(value)") }
        })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(work["id"].text).font(.callout.monospaced()).foregroundStyle(.secondary)
                StateChip.stage(view["standing"]["stage"].string ?? work["stage"].string)
                if work["blocked"].bool { StateChip("blocked", tint: .red) }
                if let repo = work["repo"].string { StateChip(repo) }
                Spacer()
                Picker("Plan", selection: horizon) {
                    Text("Now").tag("now")
                    Text("Next").tag("next")
                    Text("Later").tag("later")
                }
                .pickerStyle(.segmented)
                .fixedSize()
                .disabled(data.acting)
                .help("The plan: when this item is worked on. The stage only moves from facts.")
                Button(action: close) { Image(systemName: "xmark") }.help("Close (Esc)").keyboardShortcut(.cancelAction)
            }
            Text(work["title"].text).font(.title2.weight(.semibold)).textSelection(.enabled)
            if let words = view["standing"]["parts"]["headline"].string {
                Text(words).foregroundStyle(.secondary)
            }
            if !view["next"].isNull {
                Label {
                    Text("Next: \(view["next"]["what"].text)") + Text(owner).foregroundStyle(.secondary)
                } icon: { Image(systemName: "arrow.right.circle") }
            }
            if let note = work["block_note"].string { Label(note, systemImage: "hand.raised").foregroundStyle(.orange) }
            ForEach(view["standing"]["waits"].array.compactMap(\.string), id: \.self) { wait in
                Label(wait, systemImage: "hourglass").foregroundStyle(.secondary)
            }
            ForEach(view["standing"]["failing"].array.compactMap(\.string), id: \.self) { failing in
                Label(failing, systemImage: "xmark.octagon").foregroundStyle(.red)
            }
        }
    }

    private var owner: String {
        let next = view["next"]
        if let who = next["who"].string { return " · \(who)" }
        if let owes = next["owes"].string, owes != "nobody" { return " · \(owes)" }
        return ""
    }
}

private struct WorkOverview: View {
    let view: JSON

    var body: some View {
        if let body = view["work"]["body_md"].string, !body.isEmpty {
            MarkdownText(body).pagePanel()
        }
        PageHeading(title: "Proof matrix", detail: view["matrix"]["ready"].bool ? "ready" : "not ready")
        let cells = view["matrix"]["cells"].array
        if cells.isEmpty { EmptyLine("No proof matrix yet: it appears once the item has a PR.") }
        ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: mark(cell["mark"].string))
                    .foregroundStyle(cell["mark"].string == "yes" ? .green : cell["mark"].string == "no" ? .red : .secondary)
                    .frame(width: 16)
                Text(cell["label"].text).frame(width: 190, alignment: .leading)
                Text(cell["text"].text).foregroundStyle(.secondary).textSelection(.enabled)
                Spacer()
                ForEach(Array(cell["links"].array.enumerated()), id: \.offset) { _, link in
                    if let url = URL(string: link["url"].string ?? "") { Link(link["label"].text, destination: url) }
                }
            }
        }
        ForEach(Array(view["matrix"]["council"].array.enumerated()), id: \.offset) { _, verdict in
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    Text("Council (\(verdict["when"].text)) \(verdict["label"].text)").font(.headline)
                    Spacer()
                    StateChip(verdict["passed"].bool ? "passed" : verdict["needs_owner"].bool ? "needs you" : "not yet",
                         tint: verdict["passed"].bool ? .green : .orange)
                }
                ForEach(Array(verdict["checks"].array.enumerated()), id: \.offset) { _, check in
                    HStack(alignment: .firstTextBaseline) {
                        Image(systemName: check["mark"].string == "pass" ? "checkmark" : check["mark"].string == "owner" ? "person" : "xmark")
                            .frame(width: 16)
                        Text(check["name"].text)
                        Text(check["why"].text).foregroundStyle(.secondary)
                    }
                    .font(.callout)
                }
            }
            .pagePanel()
        }
        PageHeading(title: "Proofs", count: view["proofs"].count)
        ForEach(Array(view["proofs"].array.enumerated()), id: \.offset) { _, proof in
            Label {
                Text("\(proof["n"].text). \(proof["text"].text)")
            } icon: {
                Image(systemName: proof["evidence_id"].isNull ? "circle" : "checkmark.circle.fill")
                    .foregroundStyle(proof["evidence_id"].isNull ? Color.secondary : Color.green)
            }
        }
        relations("Children", view["children"])
        relations("Blocked by", view["blocked_by"])
        relations("Blocks", view["blocks"])
        if !view["progress"].isNull {
            PageHeading(title: "Children's progress")
            Text("\(view["progress"]["children"].text) children · \(view["progress"]["released"].text) released")
                .foregroundStyle(.secondary)
        }
        let decisions = view["decisions"].array
        if !decisions.isEmpty {
            PageHeading(title: "Decisions", count: decisions.count)
            ForEach(Array(decisions.enumerated()), id: \.offset) { _, decision in
                FactRow(title: decision["what"].text, subtitle: decision["answer"].string.map { "Answer: \($0)" }) {
                    Text(decision["id"].text).font(.caption.monospaced()).foregroundStyle(.secondary)
                    StateChip.stage(decision["state"].string)
                }
            }
        }
    }

    @ViewBuilder
    private func relations(_ title: String, _ refs: JSON) -> some View {
        if !refs.array.isEmpty {
            PageHeading(title: title, count: refs.count)
            ForEach(Array(refs.array.enumerated()), id: \.offset) { _, ref in
                HStack {
                    ItemLink(id: ref["id"].text, title: ref["title"].string)
                    Spacer()
                    StateChip.stage(ref["stage"].string ?? ref["state"].string)
                }
            }
        }
    }

    private func mark(_ mark: String?) -> String {
        switch mark {
        case "yes": "checkmark.circle.fill"
        case "no": "xmark.circle"
        default: "minus.circle"
        }
    }
}

private struct WorkPrs: View {
    let view: JSON
    let data: PageData
    let model: TodayModel

    var body: some View {
        let lineage = view["lineage"]["prs"].array
        PageHeading(title: "Pull requests", count: lineage.count, detail: syncLine)
        if lineage.isEmpty { EmptyLine("No PR is linked to this item yet.") }
        ForEach(Array(lineage.enumerated()), id: \.offset) { _, row in
            let pr = row["pr"]
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline) {
                    if let url = URL(string: pr["url"].string ?? "") {
                        Link("\(pr["repo"].text)#\(pr["number"].text)", destination: url).font(.headline)
                    }
                    Text(pr["title"].string ?? "").lineLimit(1)
                    Spacer()
                    StateChip.stage(pr["state"].string)
                    StateChip("CI \(pr["ci"].text)", tint: ciTint(pr["ci"].string))
                    StateChip("review \(pr["review"].text)")
                }
                HStack(spacing: 14) {
                    Text("\(pr["review_rounds"].int ?? 0) review rounds")
                    if let base = pr["base"].string { Text("into \(base)") }
                    if let awaiting = pr["awaiting"].string, awaiting != "none" { Text("waits on \(awaiting)") }
                    if !row["prod"].isNull {
                        Text(row["prod"]["in_prod"].bool ? "in prod (\(row["prod"]["service"].text))" : "not in prod yet")
                    }
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                ForEach(Array(row["deploys"].array.enumerated()), id: \.offset) { _, deploy in
                    Text("Deploy \(deploy["environment"].string ?? deploy["env"].string ?? "") \(deploy["state"].string ?? (deploy["ok"].bool ? "ok" : ""))")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .pagePanel()
        }
        let proposed = view["proposed_prs"].array
        if !proposed.isEmpty {
            PageHeading(title: "Proposed links", count: proposed.count)
            Text("PRs that name this item, by someone not on it. Link them, or dismiss them.").foregroundStyle(.secondary)
            ForEach(Array(proposed.enumerated()), id: \.offset) { _, link in
                HStack {
                    if let url = URL(string: link["url"].string ?? "") {
                        Link("\(link["repo"].text)#\(link["number"].text)", destination: url)
                    }
                    if let author = link["author"].string { Text(author).foregroundStyle(.secondary) }
                    Spacer()
                    Button("Link") {
                        Task { await data.act(model, "work.pr.link", ["id": view["work"]["id"], "pr": link["url"]], done: "PR linked") }
                    }
                    Button("Dismiss") {
                        Task { await data.act(model, "work.pr.dismiss", ["id": view["work"]["id"], "pr": link["url"]], done: "Dismissed") }
                    }
                }
                .disabled(data.acting)
            }
        }
    }

    private var syncLine: String? {
        if view["lineage"]["sync_failing"].bool { return "GitHub sync failing" }
        return view["lineage"]["synced_at"].date.map { "synced \($0.formatted(.relative(presentation: .named)))" }
    }

    private func ciTint(_ ci: String?) -> Color {
        switch ci {
        case "success", "passed", "green": .green
        case "failure", "failed", "red": .red
        case "pending", "running": .blue
        default: .secondary
        }
    }
}

private struct WorkEvidence: View {
    let view: JSON

    var body: some View {
        let evidence = view["evidence"].array
        PageHeading(title: "Evidence", count: evidence.count)
        if evidence.isEmpty { EmptyLine("No evidence recorded yet.") }
        ForEach(Array(evidence.enumerated()), id: \.offset) { _, row in
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline) {
                    Image(systemName: row["ok"].bool ? "checkmark.seal" : "xmark.seal")
                        .foregroundStyle(row["ok"].bool ? .green : .red)
                    Text(row["kind"].text).font(.headline)
                    if let proof = row["proof_n"].int { Text("proof \(proof)").foregroundStyle(.secondary) }
                    if let revision = row["revision"].string { Text(String(revision.prefix(8))).monospaced().foregroundStyle(.secondary) }
                    Spacer()
                    Text(row["created_by"].text).font(.caption).foregroundStyle(.secondary)
                    Ago(value: row["created_at"])
                }
                if let ref = row["ref"].string { Text(ref).font(.caption).foregroundStyle(.secondary).textSelection(.enabled) }
                if let body = row["body_md"].string, !body.isEmpty { MarkdownText(body) }
            }
            .pagePanel()
        }
    }
}

private struct WorkRuns: View {
    let view: JSON

    var body: some View {
        let runs = view["runs"].array
        PageHeading(title: "Runs", count: runs.count)
        if runs.isEmpty { EmptyLine("No agent run has worked on this item.") }
        ForEach(Array(runs.enumerated()), id: \.offset) { _, run in
            RunTreeRow(run: run, depth: 0)
        }
    }
}

private struct RunTreeRow: View {
    let run: JSON
    let depth: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: depth == 0 ? "cpu" : "arrow.turn.down.right").foregroundStyle(.secondary)
                Text(run["kind"].text)
                StateChip.stage(run["exec_state"].string)
                if let model = run["model"].string { Text(model).font(.caption).foregroundStyle(.secondary) }
                Spacer()
                Text("\(tokens) tokens").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                Text("seen").font(.caption).foregroundStyle(.secondary)
                Ago(value: run["last_seen_at"])
            }
            if let summary = run["summary"].string { Text(summary).font(.callout).foregroundStyle(.secondary) }
            ForEach(Array(run["children"].array.enumerated()), id: \.offset) { _, child in
                RunTreeRow(run: child, depth: depth + 1)
            }
        }
        .padding(.leading, CGFloat(depth) * 18)
    }

    private var tokens: String {
        let total = (run["tokens_in"].double ?? 0) + (run["tokens_out"].double ?? 0)
        return total >= 1000 ? String(format: "%.0fk", total / 1000) : String(Int(total))
    }
}

private struct WorkThread: View {
    let view: JSON
    let data: PageData
    let model: TodayModel
    let id: String
    @State private var draft = ""
    @State private var mirror = false

    var body: some View {
        let thread = view["thread"].array
        PageHeading(title: "Thread", count: thread.count)
        if thread.isEmpty { EmptyLine("No comments, GitHub conversation or events yet.") }
        ForEach(Array(thread.enumerated()), id: \.offset) { _, entry in
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline) {
                    Image(systemName: icon(entry["actor_kind"].string)).foregroundStyle(.secondary)
                    Text(entry["actor"].string ?? entry["source"].text).font(.headline)
                    Text(entry["title"].text).foregroundStyle(.secondary).lineLimit(1)
                    Spacer()
                    if let url = URL(string: entry["url"].string ?? "") { Link("Open", destination: url).font(.caption) }
                    Ago(value: entry["at"])
                }
                if let body = entry["body_md"].string, !body.isEmpty { MarkdownText(body) }
            }
            .padding(.vertical, 4)
            Divider()
        }
        VStack(alignment: .leading, spacing: 6) {
            TextField("Comment (Markdown)", text: $draft, axis: .vertical).lineLimit(3...10)
            HStack {
                Toggle("Also post on the linked issue", isOn: $mirror)
                Spacer()
                Button("Comment") {
                    let text = draft
                    Task {
                        if await data.act(model, "work.comment", ["id": .string(id), "body_md": .string(text), "mirror": .bool(mirror)], done: "Comment added") {
                            draft = ""
                        }
                    }
                }
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || data.acting)
            }
        }
        .pagePanel()
    }

    private func icon(_ kind: String?) -> String {
        switch kind {
        case "human": "person"
        case "agent": "cpu"
        case "github": "chevron.left.forwardslash.chevron.right"
        default: "gearshape"
        }
    }
}

private struct WorkHandoff: View {
    let view: JSON
    let data: PageData
    let model: TodayModel
    let id: String
    @State private var editing = false
    @State private var draft = ""

    var body: some View {
        let handoff = view["handoff"]
        PageHeading(title: "Handoff", detail: handoff.isNull ? nil : "version \(handoff["version"].text) by \(handoff["updated_by"].text)")
        if editing {
            TextEditor(text: $draft).font(.body.monospaced()).frame(minHeight: 220).border(Color.secondary.opacity(0.2))
            HStack {
                Spacer()
                Button("Cancel") { editing = false }
                Button("Save handoff") {
                    let text = draft
                    Task {
                        if await data.act(model, "work.handoff.set", ["id": .string(id), "body_md": .string(text)], done: "Handoff saved") {
                            editing = false
                        }
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || data.acting)
            }
        } else {
            if let body = handoff["body_md"].string { MarkdownText(body).pagePanel() } else { EmptyLine("No handoff note yet.") }
            Button(handoff.isNull ? "Write a handoff" : "Edit handoff") {
                draft = handoff["body_md"].string ?? ""
                editing = true
            }
        }
    }
}

private struct WorkPlan: View {
    let plan: PageData
    let model: TodayModel
    let id: String
    @State private var report: JSON?

    var body: some View {
        if let live = plan.value {
            if live.isNull {
                EmptyLine("This item has no approved plan.")
            } else {
                PageHeading(title: "Plan", detail: live["decision_id"].string.map { "approved in \($0)" })
                if let slip = live["slip"].double { Text("Forecast slip: \(hours(slip * 24))").foregroundStyle(.orange) }
                ForEach(Array(live["phases"].array.enumerated()), id: \.offset) { _, phase in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(phase["title"].text).font(.headline)
                        Text("Exit: \(phase["exit"].text)").foregroundStyle(.secondary)
                        ForEach(Array(phase["checkpoints"].array.enumerated()), id: \.offset) { _, checkpoint in
                            Label(checkpoint[0].text, systemImage: checkpoint[1].bool ? "checkmark.square" : "square")
                        }
                    }
                    .pagePanel()
                }
                PageHeading(title: "Items", count: live["items"].count)
                ForEach(Array(live["items"].array.enumerated()), id: \.offset) { _, item in
                    HStack {
                        Text(item["key"].text).monospaced().foregroundStyle(.secondary)
                        if let child = item["child"].string { ItemLink(id: child, title: item["title"].string) } else { Text(item["title"].text) }
                        Spacer()
                        if let who = item["accountable"].string { Text(who).foregroundStyle(.secondary) }
                        StateChip.stage(item["stage"].string ?? "planned")
                    }
                }
                HStack {
                    Spacer()
                    Button("Management report") {
                        Task { report = await plan.fetch(model, "work.plan.report", ["id": .string(id)]) }
                    }
                }
                if let report, let markdown = report["markdown"].string { MarkdownText(markdown).pagePanel() }
            }
        } else if let error = plan.error {
            Text(error).foregroundStyle(.secondary)
        } else {
            ProgressView()
        }
    }
}

private struct WorkFacts: View {
    let view: JSON

    var body: some View {
        let facts = view["facts"]
        if let jira = facts["jira"]["key"].string, let url = URL(string: facts["jira"]["url"].string ?? "") {
            Link("Jira \(jira)", destination: url)
        }
        if let stale = facts["stale_hours"].double { Text("Last fact \(hours(stale)) ago").foregroundStyle(.secondary) }
        list("CI on head", facts["ci"]) { row in
            FactRow(title: row["pr"].text, subtitle: row["failed"].array.compactMap(\.string).joined(separator: ", ")) {
                Text("\(row["passed"].text)/\(row["total"].text)").monospacedDigit()
                StateChip.stage(row["state"].string)
            }
        }
        list("Commits", facts["commits"]) { row in
            FactRow(title: row["message"].text, subtitle: "\(row["repo"].text) \(String((row["sha"].string ?? "").prefix(8)))") {
                Ago(value: row["at"])
            }
        }
        list("Deploys", facts["deploys"]) { row in
            FactRow(title: row["reference"].string ?? row["revision"].text) { StateChip(row["ok"].bool ? "ok" : "failed", tint: row["ok"].bool ? .green : .red); Ago(value: row["at"]) }
        }
        list("Releases", facts["releases"]) { row in
            FactRow(title: row["id"].text, subtitle: row["tags"].entries.map { "\($0.key) \($0.value.text)" }.joined(separator: ", ")) {
                StateChip(row["checked"].bool ? "checked" : "not checked", tint: row["checked"].bool ? .green : .orange)
            }
        }
        list("Mistakes", facts["mistakes"]) { row in
            FactRow(title: row["kind"].text, subtitle: row["outcome"].string) { Ago(value: row["at"]) }
        }
        list("Waits on", facts["prereqs"]) { row in
            HStack { ItemLink(id: row["work"]["id"].text, title: row["work"]["title"].string); Spacer(); StateChip.stage(row["stage"].string) }
        }
        if !facts["files"].array.isEmpty {
            PageHeading(title: "Files", count: facts["files"].count)
            Text(facts["files"].array.compactMap(\.string).joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled)
        }
    }

    @ViewBuilder
    private func list<Row: View>(_ title: String, _ rows: JSON, @ViewBuilder row: @escaping (JSON) -> Row) -> some View {
        if !rows.array.isEmpty {
            PageHeading(title: title, count: rows.count)
            ForEach(Array(rows.array.enumerated()), id: \.offset) { _, value in row(value) }
        }
    }
}
