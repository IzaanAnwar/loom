// Adapted from loom's web board item page (routes/work); layout after OpenBoard's task panel (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// An item's full page, opened over Insights and Room: where it stands and why, its proof, pull requests, evidence,
/// runs, the thread, the handoff note, the plan and its facts. The stage comes from facts only; this page changes the
/// plan (now, next, later), never the stage.
struct WorkPage: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData
    @State private var plan: PageData
    @State private var tab = Tab.overview
    @Environment(\.dismiss) private var dismiss

    enum Tab: String, CaseIterable {
        case overview = "Overview"
        case prs = "Pull requests"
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
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    switch tab {
                    case .overview: WorkOverview(view: view, model: model)
                    case .prs: WorkPrs(view: view, data: data, model: model)
                    case .evidence: WorkEvidence(view: view)
                    case .runs: WorkRuns(view: view)
                    case .thread: WorkThread(view: view, data: data, model: model, id: id)
                    case .handoff: WorkHandoff(view: view, data: data, model: model, id: id)
                    case .plan: WorkPlan(plan: plan, model: model, id: id)
                    case .facts: WorkFacts(view: view, model: model)
                    }
                }
                .id(tab)
                .transition(.pageEnter)
                .padding(.horizontal, 28)
                .padding(.top, 18)
                .padding(.bottom, 40)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .safeAreaInset(edge: .top, spacing: 0) {
                VStack(alignment: .leading, spacing: 0) {
                    WorkHeader(view: view, data: data, model: model) { dismiss() }
                    SubTabs(selection: Binding(get: { tab }, set: { next in withMotion(Motion.page) { tab = next } }),
                            options: Tab.allCases.map { ($0, $0.rawValue) })
                        .padding(.bottom, -8)
                }
                .padding(.horizontal, 22)
                .padding(.top, 18)
                .padding(.bottom, 10)
                .background(Ink.window)
                .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
            }
        }
        .background(Ink.window)
        .keepsFresh(data, model, every: 10, key: id)
        .task(id: tab) { if tab == .plan { await plan.load(model) } }
        .onExitCommand { dismiss() }
    }
}

/// The item's id, stage and plan; its short name and full title; where it stands and what comes next.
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
        let stage = view["standing"]["stage"].string ?? work["stage"].string ?? ""
        let short = model.agents.first { $0.id == work["id"].string }?.short
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                Text(work["id"].text).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                StageTrack(stage: stage)
                Text(StageTrack.name(stage)).font(.system(size: 12)).foregroundStyle(Ink.secondary)
                if work["blocked"].bool { ToneChip("Blocked") }
                if let repo = work["repo"].string { ToneChip(repo) }
                Spacer()
                Segments(selection: horizon, options: [("now", "Now"), ("next", "Next"), ("later", "Later")])
                    .help("When this item is worked on. The stage only moves from facts.")
                IconButton("xmark", help: "Close (Esc)", action: close).keyboardShortcut(.cancelAction)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(short ?? work["title"].text).font(.system(size: 17, weight: .semibold)).foregroundStyle(Ink.label).textSelection(.enabled)
                if let short, short != work["title"].text {
                    Text(work["title"].text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }
            }
            VStack(alignment: .leading, spacing: 4) {
                if let words = view["standing"]["parts"]["headline"].string { Text(words).foregroundStyle(Ink.secondary) }
                if !view["next"].isNull {
                    Label("Next: \(view["next"]["what"].text)\(owner)", systemImage: "arrow.right").foregroundStyle(Ink.label)
                }
                if let note = work["block_note"].string { Label(note, systemImage: "hand.raised").foregroundStyle(Ink.secondary) }
                ForEach(view["standing"]["waits"].array.compactMap(\.string), id: \.self) { wait in
                    Label(wait, systemImage: "hourglass").foregroundStyle(Ink.secondary)
                }
                ForEach(view["standing"]["failing"].array.compactMap(\.string), id: \.self) { failing in
                    Label(failing, systemImage: "xmark.octagon").foregroundStyle(Ink.bad)
                }
            }
            .font(TextStyle.body)
            .padding(.bottom, 6)
        }
    }

    private var owner: String {
        let next = view["next"]
        if let who = next["who"].string { return " (\(who))" }
        if let owes = next["owes"].string, owes != "nobody" { return " (\(owes))" }
        return ""
    }
}

/// What the item says, its proof, the council's verdicts, its proofs, its relations and its decisions.
private struct WorkOverview: View {
    let view: JSON
    let model: TodayModel

    var body: some View {
        if let body = view["work"]["body_md"].string, !body.isEmpty {
            MarkdownText(body).font(TextStyle.body).foregroundStyle(Ink.label).lineSpacing(3).padding(.horizontal, 10).padding(.bottom, 8)
        }
        let cells = view["matrix"]["cells"].array
        SectionLabel(view["matrix"]["ready"].bool ? "Proof: ready" : "Proof: not ready yet")
        if cells.isEmpty { EmptyLine("Proof shows once the item has a pull request.").padding(.horizontal, 10) }
        ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
            let mark = cell["mark"].string
            ReportRow(title: cell["label"].text, detail: cell["text"].string,
                      action: cell["links"].array.first.flatMap { URL(string: $0["url"].string ?? "") }.map { url in { NSWorkspace.shared.open(url) } }) {
                Image(systemName: mark == "yes" ? "checkmark.circle.fill" : mark == "no" ? "xmark.circle.fill" : "circle.dashed")
                    .foregroundStyle(mark == "yes" ? Ink.secondary : mark == "no" ? Ink.bad : Ink.tertiary)
                    .accessibilityLabel(mark == "yes" ? "Has it" : mark == "no" ? "Missing" : "Not needed yet")
            }
        }
        ForEach(Array(view["matrix"]["council"].array.enumerated()), id: \.offset) { _, verdict in
            SectionLabel("Council, \(verdict["when"].text): \(verdict["label"].text)")
            ForEach(Array(verdict["checks"].array.enumerated()), id: \.offset) { _, check in
                ReportRow(title: check["name"].text, detail: check["why"].string) {
                    let mark = check["mark"].string
                    Image(systemName: mark == "pass" ? "checkmark" : mark == "owner" ? "person" : "xmark")
                        .foregroundStyle(mark == "pass" ? Ink.secondary : mark == "owner" ? Ink.ask : Ink.bad)
                }
            }
        }
        let proofs = view["proofs"].array
        if !proofs.isEmpty {
            SectionLabel("Proofs it needs")
            ForEach(Array(proofs.enumerated()), id: \.offset) { _, proof in
                ReportRow(title: "\(proof["n"].text). \(proof["text"].text)") {
                    Image(systemName: proof["evidence_id"].isNull ? "circle" : "checkmark.circle.fill")
                        .foregroundStyle(proof["evidence_id"].isNull ? Ink.tertiary : Ink.secondary)
                }
            }
        }
        relations("Parts", view["children"])
        relations("Blocked by", view["blocked_by"])
        relations("Blocks", view["blocks"])
        let decisions = view["decisions"].array
        if !decisions.isEmpty {
            SectionLabel("Decisions")
            ForEach(Array(decisions.enumerated()), id: \.offset) { _, decision in
                ReportRow(title: decision["what"].text, detail: decision["answer"].string.map { "Answer: \($0)" }) {
                    if let state = ToneChip(state: decision["state"].string) { state }
                }
            }
        }
    }

    @ViewBuilder
    private func relations(_ title: String, _ refs: JSON) -> some View {
        if !refs.array.isEmpty {
            SectionLabel(title)
            ForEach(Array(refs.array.enumerated()), id: \.offset) { _, ref in
                ItemReportRow(model: model, id: ref["id"].text, title: ref["title"].string) {
                    StageTrack(stage: ref["stage"].string ?? "")
                }
            }
        }
    }
}

/// The item's pull requests with CI, review and where they reached; and PRs that name it, to link or dismiss.
private struct WorkPrs: View {
    let view: JSON
    let data: PageData
    let model: TodayModel

    var body: some View {
        let lineage = view["lineage"]["prs"].array
        SectionLabel(syncLine, top: 0)
        if lineage.isEmpty { EmptyLine("No pull request is linked to this item yet.").padding(.horizontal, 10) }
        ForEach(Array(lineage.enumerated()), id: \.offset) { _, row in
            let pr = row["pr"]
            ReportRow(title: pr["title"].string ?? "\(pr["repo"].text)#\(pr["number"].text)",
                      detail: ["\(pr["repo"].text)#\(pr["number"].text)", plural(pr["review_rounds"].int ?? 0, "review round"),
                               pr["base"].string.map { "into \($0)" }, pr["awaiting"].string.flatMap { $0 == "none" ? nil : "waits on \($0)" },
                               row["prod"].isNull ? nil : row["prod"]["in_prod"].bool ? "in prod" : "not in prod yet"]
                        .compactMap { $0 }.joined(separator: " · "),
                      action: URL(string: pr["url"].string ?? "").map { url in { NSWorkspace.shared.open(url) } }) {
                if let state = ToneChip(state: pr["state"].string) { state }
                if let ci = ToneChip(ci: pr["ci"].string) { ci }
                if let review = ToneChip(review: pr["review"].string) { review }
            }
        }
        let proposed = view["proposed_prs"].array
        if !proposed.isEmpty {
            SectionLabel("Pull requests that name this item")
            ForEach(Array(proposed.enumerated()), id: \.offset) { _, link in
                ReportRow(title: "\(link["repo"].text)#\(link["number"].text)", detail: link["author"].string.map { "By \($0), who is not on this item" }) {
                    ActionButton("Link") {
                        await data.act(model, "work.pr.link", ["id": view["work"]["id"], "pr": link["url"]], done: "Pull request linked")
                    }
                    .buttonStyle(.secondary)
                    ActionButton("Dismiss") {
                        await data.act(model, "work.pr.dismiss", ["id": view["work"]["id"], "pr": link["url"]], done: "Dismissed")
                    }
                    .buttonStyle(.secondary)
                }
            }
        }
    }

    private var syncLine: String {
        if view["lineage"]["sync_failing"].bool { return "GitHub sync is failing" }
        return view["lineage"]["synced_at"].date.map { "From GitHub, synced \($0.formatted(.relative(presentation: .named)))" } ?? "From GitHub"
    }
}

/// What proves the item: each piece of evidence, whether it passed, and its note.
private struct WorkEvidence: View {
    let view: JSON

    var body: some View {
        let evidence = view["evidence"].array
        if evidence.isEmpty { EmptyLine("No evidence recorded yet.").padding(.horizontal, 10) }
        ForEach(Array(evidence.enumerated()), id: \.offset) { _, row in
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: row["ok"].bool ? "checkmark.seal" : "xmark.seal").foregroundStyle(row["ok"].bool ? Ink.secondary : Ink.bad)
                    Text(row["kind"].text.sentence).font(TextStyle.headline).foregroundStyle(Ink.label)
                    if let proof = row["proof_n"].int { Text("proof \(proof)").foregroundStyle(Ink.tertiary) }
                    if let revision = row["revision"].string { Text(String(revision.prefix(8))).font(TextStyle.mono).foregroundStyle(Ink.tertiary) }
                    Spacer()
                    Text(row["created_by"].text).foregroundStyle(Ink.tertiary)
                    Ago(value: row["created_at"])
                }
                .font(.system(size: 12))
                if let ref = row["ref"].string { Text(ref).font(.system(size: 12)).foregroundStyle(Ink.tertiary).textSelection(.enabled) }
                if let body = row["body_md"].string, !body.isEmpty { MarkdownText(body).font(TextStyle.body).lineSpacing(3) }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 12)
            .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
        }
    }
}

/// The agent runs that worked on the item, as a tree.
private struct WorkRuns: View {
    let view: JSON

    var body: some View {
        let runs = view["runs"].array
        if runs.isEmpty { EmptyLine("No agent run has worked on this item.").padding(.horizontal, 10) }
        ForEach(Array(flatten(runs).enumerated()), id: \.offset) { _, entry in
            let run = entry.run
            ReportRow(title: run["summary"].string?.plainLine ?? run["kind"].text.sentence,
                      detail: [run["kind"].string?.sentence, run["model"].string, "\(short((run["tokens_in"].double ?? 0) + (run["tokens_out"].double ?? 0))) tokens"]
                        .compactMap { $0 }.joined(separator: " · ")) {
                if let state = ToneChip(state: run["exec_state"].string) { state }
                Ago(value: run["last_seen_at"])
            }
            .padding(.leading, CGFloat(entry.depth) * 18)
        }
    }

    private func flatten(_ runs: [JSON], depth: Int = 0) -> [(run: JSON, depth: Int)] {
        runs.flatMap { [($0, depth)] + flatten($0["children"].array, depth: depth + 1) }
    }
}

/// The item's conversation: comments, GitHub talk and events, and a box to comment.
private struct WorkThread: View {
    let view: JSON
    let data: PageData
    let model: TodayModel
    let id: String
    @State private var draft = ""
    @State private var mirror = false

    var body: some View {
        let thread = view["thread"].array
        if thread.isEmpty { EmptyLine("No comments, GitHub conversation or events yet.").padding(.horizontal, 10) }
        ForEach(Array(thread.enumerated()), id: \.offset) { _, entry in
            HStack(alignment: .top, spacing: 12) {
                SpeakerMark(name: entry["actor"].string ?? entry["source"].text, isAgent: entry["actor_kind"].string != "human")
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(entry["actor"].string ?? entry["source"].text).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label)
                        Text(entry["title"].text).font(.system(size: 12)).foregroundStyle(Ink.tertiary).lineLimit(1)
                        Spacer(minLength: 8)
                        if let url = URL(string: entry["url"].string ?? "") {
                            Button("Open") { NSWorkspace.shared.open(url) }.buttonStyle(.quietLink).font(.system(size: 12, weight: .medium))
                        }
                        Ago(value: entry["at"])
                    }
                    if let body = entry["body_md"].string, !body.isEmpty { MarkdownText(body.pathsAsCode).font(TextStyle.body).lineSpacing(3) }
                }
            }
            .padding(.vertical, 10)
        }
        Composer(placeholder: "Comment in Markdown", draft: $draft, hint: "⌘↩ or Return sends it to the item’s thread.") {
            await data.act(model, "work.comment", ["id": .string(id), "body_md": .string(draft), "mirror": .bool(mirror)], done: "Comment added")
        } extra: {
            Toggle("Also post on the linked issue", isOn: $mirror).toggleStyle(.checkbox).font(.system(size: 12))
        }
        .padding(.horizontal, -24)
        .padding(.top, 8)
    }
}

/// The handoff note: what the next person needs, with an editor.
private struct WorkHandoff: View {
    let view: JSON
    let data: PageData
    let model: TodayModel
    let id: String
    @State private var editing = false
    @State private var draft = ""

    var body: some View {
        let handoff = view["handoff"]
        HStack {
            SectionLabel(handoff.isNull ? "No handoff note yet" : "Version \(handoff["version"].text), by \(handoff["updated_by"].text)", top: 0)
            if !editing {
                Button(handoff.isNull ? "Write a Handoff" : "Edit") {
                    draft = handoff["body_md"].string ?? ""
                    withMotion(Motion.fold) { editing = true }
                }
                .buttonStyle(.secondary)
            }
        }
        if editing {
            VStack(alignment: .leading, spacing: 8) {
                TextEditor(text: $draft)
                    .font(.system(size: 12, design: .monospaced))
                    .scrollContentBackground(.hidden)
                    .padding(8)
                    .frame(minHeight: 240)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.card))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Ink.strongLine))
                HStack(spacing: 8) {
                    Spacer()
                    Button("Cancel") { withMotion(Motion.fold) { editing = false } }.buttonStyle(.secondary)
                    ActionButton("Save Handoff") {
                        if await data.act(model, "work.handoff.set", ["id": .string(id), "body_md": .string(draft)], done: "Handoff saved") {
                            editing = false
                        }
                    }
                    .buttonStyle(.primary)
                    .off(draft.trimmed.isEmpty ? "Write something first" : nil)
                }
            }
            .transition(.opacity)
        } else if let body = handoff["body_md"].string {
            MarkdownText(body.pathsAsCode).font(TextStyle.body).lineSpacing(3).padding(.horizontal, 10)
        }
    }
}

/// The approved plan: its phases with their exit and checkpoints, its items, and the management report.
private struct WorkPlan: View {
    let plan: PageData
    let model: TodayModel
    let id: String
    @State private var report: JSON?

    var body: some View {
        if let live = plan.value {
            if live.isNull {
                EmptyLine("This item has no approved plan.").padding(.horizontal, 10)
            } else {
                Text([live["decision_id"].string.map { "Approved in \($0)" }, live["slip"].double.map { "forecast slip \(hours($0 * 24))" }]
                    .compactMap { $0 }.joined(separator: ", ")).foregroundStyle(Ink.secondary).padding(.horizontal, 10)
                ForEach(Array(live["phases"].array.enumerated()), id: \.offset) { _, phase in
                    SectionLabel(phase["title"].text)
                    Text("Done when: \(phase["exit"].text)").font(TextStyle.callout).foregroundStyle(Ink.secondary).padding(.horizontal, 10).padding(.bottom, 4)
                    ForEach(Array(phase["checkpoints"].array.enumerated()), id: \.offset) { _, checkpoint in
                        Label(checkpoint[0].text, systemImage: checkpoint[1].bool ? "checkmark.square.fill" : "square")
                            .foregroundStyle(checkpoint[1].bool ? Ink.secondary : Ink.label)
                            .padding(.horizontal, 10).padding(.vertical, 3)
                    }
                }
                SectionLabel("Items")
                ForEach(Array(live["items"].array.enumerated()), id: \.offset) { _, item in
                    if let child = item["child"].string {
                        ItemReportRow(model: model, id: child, title: item["title"].string) {
                            if let who = item["accountable"].string { Text(who) }
                            StageTrack(stage: item["stage"].string ?? "planned")
                        }
                    } else {
                        ReportRow(title: item["title"].text, detail: item["key"].string) { StageTrack(stage: item["stage"].string ?? "planned") }
                    }
                }
                HStack {
                    Spacer()
                    ActionButton("Management Report") { report = await plan.fetch(model, "work.plan.report", ["id": .string(id)]) }.buttonStyle(.secondary)
                }
                .padding(.top, 12)
                if let report, let markdown = report["markdown"].string {
                    MarkdownText(markdown).font(TextStyle.body).lineSpacing(3).padding(16).surface(Radius.group).padding(.top, 10)
                }
            }
        } else if let error = plan.loadError {
            ErrorState(title: "Can’t load the plan", reason: error)
        } else {
            LoadingMark().frame(height: 120)
        }
    }
}

/// The facts behind the item: CI on its head, commits, deploys, releases, mistakes, what it waits on, its files.
private struct WorkFacts: View {
    let view: JSON
    let model: TodayModel

    var body: some View {
        let facts = view["facts"]
        if let jira = facts["jira"]["key"].string, let url = URL(string: facts["jira"]["url"].string ?? "") {
            ReportRow(title: "Jira \(jira)", detail: facts["stale_hours"].double.map { "Last fact \(hours($0)) ago" }, action: { NSWorkspace.shared.open(url) })
        }
        list("CI on the head", facts["ci"]) { row in
            ReportRow(title: row["pr"].text, detail: row["failed"].array.compactMap(\.string).joined(separator: ", ")) {
                Text("\(row["passed"].text) of \(row["total"].text) passed")
                if let state = ToneChip(state: row["state"].string) { state }
            }
        }
        list("Commits", facts["commits"]) { row in
            ReportRow(title: row["message"].text.plainLine, detail: "\(row["repo"].text) \(String((row["sha"].string ?? "").prefix(8)))") { Ago(value: row["at"]) }
        }
        list("Deploys", facts["deploys"]) { row in
            ReportRow(title: row["reference"].string ?? row["revision"].text) {
                ToneChip(row["ok"].bool ? "Done" : "Failed", tone: row["ok"].bool ? .ok : .bad)
                Ago(value: row["at"])
            }
        }
        list("Releases", facts["releases"]) { row in
            ReportRow(title: row["tags"].entries.map { "\($0.key) \($0.value.text)" }.joined(separator: ", "), detail: row["id"].string) {
                ToneChip(row["checked"].bool ? "Checked in prod" : "Not checked", tone: row["checked"].bool ? .ok : .neutral)
            }
        }
        list("Mistakes", facts["mistakes"]) { row in
            ReportRow(title: row["kind"].text.sentence, detail: row["outcome"].string?.sentence) { Ago(value: row["at"]) }
        }
        list("Waits on", facts["prereqs"]) { row in
            ItemReportRow(model: model, id: row["work"]["id"].text, title: row["work"]["title"].string) { StageTrack(stage: row["stage"].string ?? "") }
        }
        if !facts["files"].array.isEmpty {
            SectionLabel("Files")
            Text(facts["files"].array.compactMap(\.string).joined(separator: "\n"))
                .font(.system(size: 11.5, design: .monospaced)).foregroundStyle(Ink.secondary).textSelection(.enabled).padding(.horizontal, 10)
        }
    }

    @ViewBuilder
    private func list<Row: View>(_ title: String, _ rows: JSON, @ViewBuilder row: @escaping (JSON) -> Row) -> some View {
        if !rows.array.isEmpty {
            SectionLabel(title)
            ForEach(Array(rows.array.enumerated()), id: \.offset) { _, value in row(value) }
        }
    }
}
