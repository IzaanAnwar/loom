// Adapted from loom's web board page (routes/review) and the review flow of routes/progress; layout after OpenBoard
// (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Reviews: the PRs waiting for a review, what independent reviews found and how often a reviewer blocked clean
/// work, and each repo's review profile, line by line with where it came from. A repo with no REVIEW.md takes the
/// owner's own layer, edited here.
struct ReviewPage: View {
    let model: TodayModel
    @State private var tab = Tab.queue

    enum Tab: String, CaseIterable {
        case queue = "Queue"
        case findings = "Findings"
        case profiles = "Profiles"
    }

    var body: some View {
        ItemHost(model: model) {
            VStack(alignment: .leading, spacing: 0) {
                HStack { PageTabs(tab: $tab); Spacer() }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 10)
                Divider()
                switch tab {
                case .queue: ReviewQueue(model: model)
                case .findings: ReviewFindings(model: model)
                case .profiles: ReviewProfiles(model: model)
                }
            }
            .navigationTitle("Reviews")
        }
    }
}

private struct ReviewQueue: View {
    let model: TodayModel
    @State private var data = PageData("board.get")

    var body: some View {
        PageBody(data: data, title: "Reviews") { board in
            let prs = board["team_prs"].array.filter { ["open", "draft"].contains($0["state"].string ?? "") }
            let groups = ["owner", "team", "stale", "none"].map { key in (key, prs.filter { ($0["awaiting"].string ?? "none") == key }) }
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text("\(plural(board["waiting_on_review"].int ?? 0, "PR")) waiting on a review.").foregroundStyle(.secondary)
                    ForEach(groups, id: \.0) { group in
                        if !group.1.isEmpty {
                            PageHeading(title: title(group.0), count: group.1.count)
                            ForEach(Array(group.1.enumerated()), id: \.offset) { _, pr in
                                HStack {
                                    if let url = URL(string: pr["url"].string ?? "") { Link("\(pr["repo"].text)#\(pr["number"].text)", destination: url) }
                                    Text(pr["title"].text).lineLimit(1)
                                    Spacer()
                                    if let work = pr["work_id"].string { ItemLink(id: work) }
                                    Text(plural(pr["review_rounds"].int ?? 0, "round")).foregroundStyle(.secondary)
                                    StateChip("review \(pr["review"].text)")
                                    StateChip("CI \(pr["ci"].text)")
                                    Ago(value: pr["opened_at"])
                                }
                            }
                        }
                    }
                    if prs.isEmpty { EmptyLine("No open PRs.") }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 15)
    }

    private func title(_ awaiting: String) -> String {
        switch awaiting {
        case "owner": "Waiting on you"
        case "team": "Waiting on the team"
        case "stale": "Review out of date"
        default: "Reviewed or not asked"
        }
    }
}

private struct ReviewFindings: View {
    let model: TodayModel
    @State private var data = PageData("progress.get", args: ["weeks": 8])

    var body: some View {
        PageBody(data: data, title: "Findings") { progress in
            let review = progress["review"]
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text("From loom’s own review evidence, findings, defects and decisions.").foregroundStyle(.secondary)
                    PageHeading(title: "Per week")
                    Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 4) {
                        GridRow {
                            ForEach(["Week", "Reviewed", "First pass", "Rounds", "Unreviewed", "Escaped", "Reverts", "Wait"], id: \.self) {
                                Text($0).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                            }
                        }
                        ForEach(Array(review["weeks"].array.enumerated()), id: \.offset) { _, week in
                            GridRow {
                                Text(week["start"].date?.formatted(date: .abbreviated, time: .omitted) ?? "")
                                Text(week["reviewed"].text).monospacedDigit()
                                Text(week["first_pass"].text).monospacedDigit()
                                Text(week["rounds_median"].text).monospacedDigit()
                                Text(week["unreviewed"].text).monospacedDigit()
                                Text(week["escaped"].text).monospacedDigit().foregroundStyle((week["escaped"].int ?? 0) > 0 ? .red : .primary)
                                Text(week["reverts"].text).monospacedDigit()
                                Text(hours(week["wait_median_h"].double))
                            }
                        }
                    }
                    .pagePanel()
                    let evals = review["evals"].array
                    PageHeading(title: "Reviewer checks", count: evals.count)
                    Text("Each reviewer run against known defects: what it caught, and how often it blocked clean work.")
                        .font(.caption).foregroundStyle(.secondary)
                    if evals.isEmpty { EmptyLine("No reviewer has been checked against known defects yet.") }
                    let reviewers = Dictionary(grouping: evals) { $0["reviewer"].string ?? "reviewer" }
                    ForEach(reviewers.keys.sorted(), id: \.self) { reviewer in
                        let rows = reviewers[reviewer] ?? []
                        let caught = rows.compactMap { $0["escaped_caught"].double }.reduce(0, +)
                        let escaped = rows.compactMap { $0["escaped"].double }.reduce(0, +)
                        let flagged = rows.compactMap { $0["clean_flagged"].double }.reduce(0, +)
                        let clean = rows.compactMap { $0["clean"].double }.reduce(0, +)
                        FactRow(title: reviewer, subtitle: plural(rows.count, "check")) {
                            Text("caught \(Int(caught)) of \(Int(escaped))").monospacedDigit()
                            Text(clean > 0 ? String(format: "false blockers %.0f%%", flagged / clean * 100) : "no clean samples")
                                .foregroundStyle(clean > 0 && flagged / clean > 0.2 ? .orange : .secondary)
                        }
                    }
                    let owner = review["owner"].array
                    if !owner.isEmpty {
                        PageHeading(title: "Owner time", count: owner.count)
                        ForEach(Array(owner.enumerated()), id: \.offset) { _, row in
                            HStack {
                                ItemLink(id: row["id"].text, title: row["title"].string)
                                Spacer()
                                Text("\(plural(row["decisions"].int ?? 0, "decision")) · waited \(hours(row["wait_h"].double))").foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 60)
    }
}

private struct ReviewProfiles: View {
    let model: TodayModel
    @State private var data = PageData("review.list")
    @State private var editing: String?
    @State private var draft = ""
    @State private var why = ""

    var body: some View {
        PageBody(data: data, title: "Review profiles") { profiles in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if profiles.array.isEmpty { EmptyLine("No repos are configured.") }
                    ForEach(Array(profiles.array.enumerated()), id: \.offset) { _, profile in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(profile["name"].text).font(.headline)
                                if let layer = profile["layer"].string { StateChip(layer) }
                                if profile["no_clone"].bool { StateChip("no local clone", tint: .orange) }
                                Spacer()
                                if profile["editable"].bool {
                                    Button(editing == profile["repo"].string ? "Cancel" : "Edit your layer") {
                                        if editing == profile["repo"].string { editing = nil } else {
                                            editing = profile["repo"].string
                                            draft = profile["edits"].array.last?["body_md"].string ?? ""
                                            why = ""
                                        }
                                    }
                                }
                            }
                            if !profile["files"].array.isEmpty {
                                Text(profile["files"].array.compactMap(\.string).joined(separator: ", ")).font(.caption.monospaced()).foregroundStyle(.secondary)
                            }
                            if editing == profile["repo"].string {
                                TextEditor(text: $draft).font(.body.monospaced()).frame(minHeight: 160).border(Color.secondary.opacity(0.2))
                                TextField("Why it changes", text: $why)
                                HStack {
                                    Spacer()
                                    Button("Save") {
                                        let args = JSON.args(["repo": profile["repo"], "body_md": .string(draft), "why": Optional(why).json])
                                        Task { if await data.act(model, "review.set", args, done: "Review profile saved") { editing = nil } }
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .disabled(draft.isEmpty || data.acting)
                                }
                            }
                            ForEach(Array(profile["sections"].array.enumerated()), id: \.offset) { _, section in
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack {
                                        Text(section["heading"].text).font(.callout.weight(.semibold))
                                        Text("from \(section["source"].text)").font(.caption).foregroundStyle(.secondary)
                                    }
                                    ForEach(Array(section["lines"].array.enumerated()), id: \.offset) { _, line in
                                        HStack(alignment: .firstTextBaseline) {
                                            Text("•")
                                            Text(line["text"].text).fixedSize(horizontal: false, vertical: true)
                                            Spacer()
                                            if let tier = line["tier"].string { StateChip(tier) }
                                        }
                                        .font(.callout)
                                    }
                                }
                            }
                            let edits = profile["edits"].array
                            if !edits.isEmpty {
                                DisclosureGroup("\(plural(edits.count, "version")) of your layer") {
                                    ForEach(Array(edits.reversed().enumerated()), id: \.offset) { _, edit in
                                        FactRow(title: "Version \(edit["version"].text) by \(edit["by"].text)", subtitle: edit["why"].string) { Ago(value: edit["at"]) }
                                    }
                                }
                                .font(.callout)
                            }
                        }
                        .pagePanel()
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 120)
    }
}
