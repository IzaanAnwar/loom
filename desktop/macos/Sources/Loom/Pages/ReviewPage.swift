// Adapted from loom's web board page (routes/review) and the review flow of routes/progress; layout after OpenBoard
// (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// How reviews went: how much passed the first time, how long it waited, what escaped, and where the owner's time
/// went.
struct ReviewFindings: View {
    let model: TodayModel
    let days: Int
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static func reading(days: Int) -> PageRead { PageRead("progress.get", ["weeks": 13]) }

    init(model: TodayModel, days: Int) {
        self.model = model
        self.days = days
        _data = State(initialValue: PageData(Self.reading(days: days), answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "Findings") { progress in
            let review = progress["review"]
            let weeks = review["weeks"].array.filter { within($0["start"], days: days + 6) }
            let sum = { (key: String) in weeks.compactMap { $0[key].double }.reduce(0, +) }
            let reviewed = sum("reviewed"), first = sum("first_pass"), escaped = sum("escaped")
            let waits = weeks.compactMap { $0["wait_median_h"].double }.sorted()
            InsightsColumn {
                PageHeadline(title: reviewed > 0 ? "\(Int((first / reviewed * 100).rounded()))% of changes passed review the first time" : "No change was reviewed yet",
                             lead: "\(plural(Int(reviewed), "change")) reviewed in the last \(days) days, from loom’s own review evidence.")
                StatLine(stats: [
                    .init(value: waits.isEmpty ? "—" : hours(waits[waits.count / 2]), label: "typical wait for a review"),
                    .init(value: short(sum("unreviewed")), label: "merged without a review"),
                    .init(value: short(escaped), label: "mistakes escaped review", isBad: escaped > 0),
                    .init(value: short(sum("reverts")), label: "reverts"),
                ])
                ChartCard(title: "Reviews each week", note: "Changes that passed the first review, and those that needed another round.") {
                    WeekBars(points: weeks.flatMap { week -> [WeekPoint] in
                        guard let start = week["start"].date else { return [] }
                        let passed = week["first_pass"].double ?? 0
                        return [WeekPoint(week: start, series: "Passed first time", value: passed),
                                WeekPoint(week: start, series: "Needed another round", value: max(0, (week["reviewed"].double ?? 0) - passed))]
                    }, series: ["Passed first time", "Needed another round"])
                }
                let evals = review["evals"].array
                SectionLabel("Reviewers checked against known mistakes")
                if evals.isEmpty {
                    EmptyState.line("No reviewer has been checked against known mistakes yet.").padding(.horizontal, 10)
                }
                let reviewers = Dictionary(grouping: evals) { $0["reviewer"].string ?? "Reviewer" }
                ForEach(reviewers.keys.sorted(), id: \.self) { reviewer in
                    let rows = reviewers[reviewer] ?? []
                    let total = { (key: String) in rows.compactMap { $0[key].double }.reduce(0, +) }
                    ReportRow(title: reviewer, detail: plural(rows.count, "check")) {
                        Text("caught \(Int(total("escaped_caught"))) of \(Int(total("escaped")))")
                        Text(total("clean") > 0 ? String(format: "blocked %.0f%% of clean work", total("clean_flagged") / total("clean") * 100) : "no clean samples")
                            .foregroundStyle(Ink.tertiary)
                    }
                }
                let owner = review["owner"].array
                if !owner.isEmpty {
                    SectionLabel("Items that took your time")
                    ForEach(Array(owner.enumerated()), id: \.offset) { _, row in
                        let id = row["id"].text
                        ItemReportRow(model: model, id: id, title: row["title"].string) {
                            Text(plural(row["decisions"].int ?? 0, "decision"))
                            Text("waited \(hours(row["wait_h"].double))").foregroundStyle(Ink.tertiary)
                        }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 60)
    }
}

/// A report line about an item: its short name and id; a click opens it.
struct ItemReportRow<Trailing: View>: View {
    let model: TodayModel
    let id: String
    var title: String?
    @ViewBuilder var trailing: () -> Trailing
    @Environment(\.openItem) private var openItem

    var body: some View {
        ReportRow(title: model.agents.first { $0.id == id }?.short ?? title ?? id, detail: id, action: { openItem(id) }, trailing: trailing)
            .help("Open \(id)")
    }
}

/// What reviewers check in each repo: its profile, line by line with where each came from, and the owner's own layer,
/// which can be edited here.
struct ReviewProfiles: View {
    let model: TodayModel
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static let reading = PageRead("review.list")

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }
    @State private var open: String?
    @State private var editing: String?
    @State private var draft = ""
    @State private var why = ""

    var body: some View {
        PageBody(data: data, title: "review profiles") { profiles in
            let repos = profiles.array
            InsightsColumn {
                PageHeadline(title: "What reviewers check in \(plural(repos.count, "repo"))",
                             lead: "Each line says where it comes from. Your own layer adds to a repo’s files.")
                if repos.isEmpty {
                    EmptyState(symbol: "checklist", title: "No repos set up", detail: "Repos you link to loom show their review profiles here.")
                }
                ForEach(repos, id: \.["repo"]) { profile in
                    let repo = profile["repo"].text
                    let lines = profile["sections"].array.reduce(0) { $0 + $1["lines"].count }
                    FoldRow(isOpen: open == repo) {
                        FoldHead(title: profile["name"].text, count: lines, isOpen: open == repo) {
                            withMotion(open == repo ? Motion.shut : Motion.fold) { open = open == repo ? nil : repo }
                        }
                    } content: {
                        detail(profile)
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 120)
    }

    private func detail(_ profile: JSON) -> some View {
        let repo = profile["repo"].string
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                if let layer = profile["layer"].string { StateWord(layer == "team" ? "Your team’s layer" : layer.sentence) }
                if profile["no_clone"].bool { StateWord("No local copy") }
                Text(profile["files"].array.compactMap(\.string).joined(separator: ", ")).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                Spacer()
                if profile["editable"].bool, editing != repo {
                    Button("Edit Your Layer") {
                        editing = repo
                        draft = profile["edits"].array.last?["body_md"].string ?? ""
                        why = ""
                    }
                    .buttonStyle(.secondary)
                }
            }
            if editing == repo {
                VStack(alignment: .leading, spacing: 8) {
                    TextEditor(text: $draft)
                        .font(TextStyle.code)
                        .scrollContentBackground(.hidden)
                        .padding(8)
                        .frame(minHeight: 160)
                        .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.card))
                        .overlay(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).strokeBorder(Ink.strongLine))
                    TextField("Why it changes", text: $why).textFieldStyle(.roundedBorder)
                    HStack(spacing: 8) {
                        Spacer()
                        Button("Cancel") { editing = nil }.buttonStyle(.secondary)
                        ActionButton("Save") {
                            let args = JSON.args(["repo": profile["repo"], "body_md": .string(draft), "why": Optional(why).json])
                            if await data.act(model, "review.set", args, done: "Review profile saved") { editing = nil }
                        }
                        .buttonStyle(.primary)
                        .off(draft.trimmed.isEmpty ? "Write the review profile first" : nil)
                    }
                }
            }
            ForEach(Array(profile["sections"].array.enumerated()), id: \.offset) { _, section in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(section["heading"].text).font(TextStyle.headline).foregroundStyle(Ink.label)
                        Text("from \(section["source"].text)").font(TextStyle.detail).foregroundStyle(Ink.tertiary)
                    }
                    ForEach(Array(section["lines"].array.enumerated()), id: \.offset) { _, line in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("•").foregroundStyle(Ink.tertiary)
                            Text(line["text"].text).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 8)
                            if let tier = line["tier"].string { StateWord(tier.sentence) }
                        }
                        .font(TextStyle.body)
                    }
                }
            }
            let edits = profile["edits"].array
            if !edits.isEmpty {
                Text("\(plural(edits.count, "version")) of your layer, the last by \(edits.last?["by"].text ?? "you")")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
        }
        .padding(.leading, 32)
        .padding(.trailing, 10)
        .padding(.vertical, 10)
    }
}
