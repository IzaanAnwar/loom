import SwiftUI

/// The owner's rules as data: those proposed and waiting on the owner, those in force, and those retired.
struct LearningRules: View {
    let model: TodayModel
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static let reading = PageRead(.rulesList)

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }
    @State private var retiring: JSON?
    @State private var retiredOpen = false
    @State private var allProposals = false

    var body: some View {
        PageBody(data: data, title: "Rules") { rules in
            let proposed = rules.array.filter { $0["status"].string == "proposed" }.sorted { ($0["added_at"].date ?? .distantPast) > ($1["added_at"].date ?? .distantPast) }
            let active = rules.array.filter { $0["status"].string == "active" }
            let retired = rules.array.filter { $0["status"].string == "retired" }
            InsightsColumn {
                PageHeadline(title: proposed.isEmpty ? "\(plural(active.count, "rule")) in force" : "\(plural(proposed.count, "rule")) \(proposed.count == 1 ? "waits" : "wait") for your answer",
                             lead: proposed.isEmpty ? "Sessions follow these. A rule you retire stays in the record." : "\(plural(active.count, "rule")) in force. Accept a proposal and sessions follow it from their next step.")
                if !proposed.isEmpty {
                    SectionLabel("Proposed", top: 0)
                    ForEach(allProposals ? proposed : Array(proposed.prefix(10)), id: \.["id"]) { rule in RuleRow(rule: rule, data: data, model: model) { retiring = rule } }
                    if proposed.count > 10 {
                        Button(allProposals ? "Show Fewer" : "Show All \(proposed.count)") { withMotion(allProposals ? Motion.shut : Motion.fold) { allProposals.toggle() } }
                            .buttonStyle(.quietLink)
                            .font(TextStyle.label)
                            .padding(.horizontal, 10)
                            .padding(.top, 8)
                    }
                }
                SectionLabel("In force", top: proposed.isEmpty ? 0 : 24)
                if active.isEmpty { EmptyState.line("No rule is in force yet.").padding(.horizontal, 10) }
                ForEach(active, id: \.["id"]) { rule in RuleRow(rule: rule, data: data, model: model) { retiring = rule } }
                if !retired.isEmpty {
                    FoldRow(isOpen: retiredOpen) {
                        FoldHead(title: "Retired", count: retired.count, isOpen: retiredOpen) { withMotion(retiredOpen ? Motion.shut : Motion.fold) { retiredOpen.toggle() } }
                            .padding(.top, 18)
                    } content: {
                        ForEach(retired, id: \.["id"]) { rule in RuleRow(rule: rule, data: data, model: model) {} }
                    }
                }
            }
        }
        .sheet(item: Binding(get: { retiring.map(Picked.init) }, set: { if $0 == nil { retiring = nil } })) { pick in
            RetireSheet(rule: pick.value, data: data, model: model) { retiring = nil }
        }
        .keepsFresh(data, model, every: 20)
    }
}

/// A JSON row picked for a sheet.
struct Picked: Identifiable {
    let value: JSON
    var id: String { value["id"].text }
}

/// One rule: what it says, where it came from in a line (what was said, behind Show More), and Accept as a quiet link
/// with Reject or Retire in its menu.
private struct RuleRow: View {
    let rule: JSON
    let data: PageData
    let model: TodayModel
    let retire: () -> Void
    @State private var showsQuotes = false

    var body: some View {
        let status = rule["status"].string
        let evidence = rule["source"].string.map(PlainWords.Evidence.init)
        VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(rule["text"].text).font(TextStyle.body).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                Spacer(minLength: 8)
                if status == "proposed" {
                    ActionButton("Accept") { await data.act(model, .ruleConfirm, ["id": rule["id"]], done: "Rule accepted") }
                        .buttonStyle(.quietLink)
                        .font(TextStyle.label)
                }
                if status != "retired" { menu(proposed: status == "proposed") }
            }
            Text(meta).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            if let evidence {
                FoldRow(isOpen: showsQuotes) {
                    HStack(spacing: 8) {
                        Text(evidence.summary).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                        if !evidence.quotes.isEmpty {
                            Button(showsQuotes ? "Show Less" : "Show More") { withMotion(showsQuotes ? Motion.shut : Motion.fold) { showsQuotes.toggle() } }
                                .buttonStyle(.quietLink)
                                .font(TextStyle.label)
                        }
                    }
                } content: {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(evidence.quotes, id: \.self) { quote in
                            Text(quote).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                                .padding(.leading, MarkdownStyle.quoteIndent)
                                .overlay(alignment: .leading) { Capsule().fill(Ink.strongLine).frame(width: MarkdownStyle.quoteBar) }
                        }
                    }
                    .padding(.top, 4)
                    .textSelection(.enabled)
                }
            }
            if !rule["when_words"].array.isEmpty {
                Text("When a question says \(rule["when_words"].array.compactMap(\.string).map { "“\($0)”" }.joined(separator: ", "))")
                    .font(TextStyle.callout).foregroundStyle(Ink.secondary)
            }
            if let why = rule["retired_why"].string { Text("Retired: \(why)").font(TextStyle.callout).foregroundStyle(Ink.secondary) }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
    }

    /// Where it applies, who added it and when, in one weight.
    private var meta: String {
        let scope = rule["scope"].string.flatMap { $0 == "all" ? nil : $0.replacingOccurrences(of: "repo:", with: "") }
        let by = rule["added_by"].string.map { "added by \(PlainWords.actor($0))" }
        let when = rule["added_at"].date.map { ago($0) }
        return [scope, by, when].compactMap { $0 }.joined(separator: " · ")
    }

    private func menu(proposed: Bool) -> some View {
        Menu {
            Button(proposed ? "Reject…" : "Retire…", action: retire)
        } label: {
            Label(proposed ? "More actions for this proposal" : "More actions for this rule", systemImage: "ellipsis")
        }
        .menuStyle(.button)
        .buttonStyle(.icon)
        .menuIndicator(.hidden)
        .fixedSize()
        .help(proposed ? "Reject it" : "Retire it")
    }
}

/// Why a rule is rejected or retired, before it goes.
private struct RetireSheet: View {
    let rule: JSON
    let data: PageData
    let model: TodayModel
    let close: () -> Void
    @State private var why = ""
    @FocusState private var focused: Bool

    var body: some View {
        let proposed = rule["status"].string == "proposed"
        VStack(alignment: .leading, spacing: 14) {
            Text(proposed ? "Reject this rule" : "Retire this rule").font(TextStyle.title).foregroundStyle(Ink.label)
            Text(rule["text"].text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            TextField("Why", text: $why, axis: .vertical).lineLimit(2...5).textFieldStyle(.roundedBorder).focused($focused)
            Text(proposed ? "It never takes effect; the session that proposed it reads why." : "Sessions stop following it; it stays in the record.")
                .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            HStack(spacing: 8) {
                Spacer()
                Button("Cancel", action: close).buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                ActionButton(proposed ? "Reject Rule" : "Retire Rule") {
                    if await data.act(model, .ruleRetire, ["id": rule["id"], "why": .string(why)], done: proposed ? "Rule rejected" : "Rule retired") { close() }
                }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
                .off(why.trimmed.isEmpty ? "Say why first" : nil)
            }
        }
        .padding(20)
        .frame(width: Metrics.sheet)
        .onAppear { focused = true }
    }
}

/// What went wrong, as observed: how many escaped, how many were caught before a merge or stopped by a guard, by
/// kind and repo, and each record.
struct LearningMistakes: View {
    let model: TodayModel
    let days: Int
    @State private var data = PageData(.mistakesList)
    @State private var noting: JSON?

    var body: some View {
        ScrollViewReader { proxy in
            PageBody(data: data, title: "Mistakes") { page in
                let stats = page["stats"]
                let records = page["mistakes"].array
                InsightsColumn {
                    PageHeadline(title: "\(plural(stats["escaped"].int ?? 0, "mistake")) escaped in \(days) days; \(stats["caught_before_merge"].text) caught before a merge",
                                 lead: "Guards stopped \(stats["prevented"].text) more. Only mistakes loom saw or you recorded count\((stats["claims_left_out"].int ?? 0) > 0 ? "; \(plural(stats["claims_left_out"].int ?? 0, "agent claim")) left out" : "").")
                    StatLine(stats: [
                        .init(value: stats["escaped"].text, label: "escaped", isBad: (stats["escaped"].int ?? 0) > 0),
                        .init(value: stats["caught_before_merge"].text, label: "caught before a merge"),
                        .init(value: stats["prevented"].text, label: "stopped by guards"),
                        .init(value: stats["total"].text, label: "recorded in all"),
                    ])
                    ChartCard(title: "By kind", note: "What sort of mistake it was.") {
                        CountBars(rows: stats["by_kind"].array.prefix(8).map { ($0["key"].text.sentence, $0["n"].double ?? 0) })
                    }
                    ChartCard(title: "Who found them", note: "Where each mistake was noticed.") {
                        CountBars(rows: stats["by_detected_by"].array.prefix(8).map { ($0["key"].text.sentence, $0["n"].double ?? 0) })
                    }
                    SectionLabel("Latest records")
                    if records.isEmpty { EmptyState.line("No mistakes recorded.").padding(.horizontal, 10) }
                    ForEach(Array(records.prefix(40).enumerated()), id: \.offset) { _, mistake in
                        ReportRow(title: (mistake["error_text"].string ?? mistake["signal"].string ?? mistake["kind"].text).plainLine,
                                  detail: [mistake["kind"].string?.sentence, mistake["repo"].string, mistake["work_id"].string, mistake["detected_by"].string.map { "found by \($0)" }]
                                    .compactMap { $0 }.joined(separator: " · "),
                                  action: { noting = mistake }) {
                            if let outcome = StateWord(state: mistake["outcome"].string) { outcome }
                            Ago(value: mistake["at"])
                        }
                        .help("Add a note to \(mistake["id"].text)")
                        .id(mistake["id"].text)
                    }
                }
            }
            // The mistake a search found, once the list holds it.
            .onChange(of: "\(data.revision)|\(String(describing: model.openAt))", initial: true) {
                guard case .mistake(let id)? = model.openAt else { return }
                guard id == nil || data.value != nil else { return }
                let held = data.value?["mistakes"].array.contains { $0["id"].string == id } ?? false
                model.openAt = nil
                if let id, held { withMotion(Motion.panel) { proxy.scrollTo(id, anchor: .center) } }
            }
        }
        .sheet(item: Binding(get: { noting.map(Picked.init) }, set: { if $0 == nil { noting = nil } })) { pick in
            MistakeNote(mistake: pick.value, data: data, model: model) { noting = nil }
        }
        .onChange(of: days, initial: true) { _, value in
            data.args = ["since": .string(Date().addingTimeInterval(-Double(value) * 86_400).formatted(.iso8601))]
        }
        .keepsFresh(data, model, every: 30, key: "\(days)")
    }
}

/// A note on one mistake: what happened, who found it, and the fix.
private struct MistakeNote: View {
    let mistake: JSON
    let data: PageData
    let model: TodayModel
    let close: () -> Void
    @State private var note = ""
    @State private var detectedBy = ""
    @State private var fix = ""
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Note on \(mistake["id"].text)").font(TextStyle.title).foregroundStyle(Ink.label)
            if let text = mistake["error_text"].string ?? mistake["signal"].string {
                Text(text).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(6).textSelection(.enabled)
            }
            Form {
                TextField("What happened", text: $note, axis: .vertical).lineLimit(2...6).focused($focused)
                Picker("Found by", selection: $detectedBy) {
                    Text("Leave as it is").tag("")
                    ForEach(["owner", "reviewer", "ci", "hook", "self"], id: \.self) { Text($0 == "ci" ? "CI" : $0.sentence).tag($0) }
                }
                TextField("Fix", text: $fix, prompt: Text("A PR or a commit"))
            }
            .formStyle(.columns)
            HStack(spacing: 8) {
                Spacer()
                Button("Cancel", action: close).buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                ActionButton("Save Note") {
                    let args = JSON.args(["id": mistake["id"], "text": Optional(note).json, "detected_by": Optional(detectedBy).json, "fix": Optional(fix).json])
                    if await data.act(model, .mistakeNote, args, done: "Note saved") { close() }
                }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: Metrics.sheet)
        .onAppear {
            detectedBy = mistake["detected_by"].string ?? ""
            focused = true
        }
    }
}

/// Whether loom learns: escaped against caught each week, how reviewers do, which mistakes became checks, the
/// guards and flaky tests.
struct LearningLoop: View {
    let model: TodayModel
    let days: Int
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static func reading(days: Int) -> PageRead { PageRead(.learningGet) }

    init(model: TodayModel, days: Int) {
        self.model = model
        self.days = days
        _data = State(initialValue: PageData(Self.reading(days: days), answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "Learning") { learning in
            let weeks = learning["weeks"].array.filter { within($0["start"], days: days + 6) }
            let escaped = weeks.compactMap { $0["escaped"].double }.reduce(0, +)
            let caught = weeks.compactMap { $0["caught"].double }.reduce(0, +)
            InsightsColumn {
                PageHeadline(title: escaped + caught == 0 ? "No mistake in the last \(days) days"
                                 : "\(Int((caught / (escaped + caught) * 100).rounded()))% of mistakes were caught before a merge",
                             lead: "\(plural(Int(caught), "mistake")) caught and \(Int(escaped)) escaped in the last \(days) days. \(plural(learning["classes"].array.filter { $0["status"].string == "enforced" }.count, "kind")) became a check.")
                ChartCard(title: "Caught and escaped each week", note: "Mistakes caught before a merge, and those that reached a merge or prod.") {
                    WeekBars(points: weeks.flatMap { week -> [WeekPoint] in
                        guard let start = week["start"].date else { return [] }
                        return [WeekPoint(week: start, series: "Caught", value: week["caught"].double ?? 0),
                                WeekPoint(week: start, series: "Escaped", value: week["escaped"].double ?? 0)]
                    }, series: ["Caught", "Escaped"], colors: ["Escaped": Series.failed])
                }
                let reviewers = learning["reviews"]["by_reviewer"].array
                SectionLabel("Reviewers")
                if reviewers.isEmpty { EmptyState.line("No review findings recorded.").padding(.horizontal, 10) }
                ForEach(Array(reviewers.enumerated()), id: \.offset) { _, row in
                    ReportRow(title: row["reviewer"].text, detail: "\(plural(row["blockers"].int ?? 0, "blocker")), \(row["unproven"].text) without a repro") {
                        Text(row["false_blocker_rate"].double.map { String(format: "blocked %.0f%% of clean work", $0 * 100) } ?? "too few to rate")
                    }
                }
                section("Mistakes that became checks", learning["classes"]) { row in
                    ReportRow(title: row["title"].text, detail: [row["rule"].string, row["repo"].string, row["level"].string?.sentence].compactMap { $0 }.joined(separator: " · ")) {
                        Text("\(row["count"].text) seen, \(row["escaped"].text) escaped")
                        if let state = StateWord(state: row["status"].string) { state }
                    }
                }
                section("Guards", learning["guards"]) { row in
                    ReportRow(title: row["signal"].text, detail: row["example"].string) {
                        Text("\(row["hits"].text) hits, \(row["recent"].text) lately")
                        if row["missing_lever"].bool { StateWord("No supported way round") }
                    }
                }
                section("Flaky tests", learning["flakes"]) { flake in
                    ReportRow(title: flake["test"].text, detail: flake["repo"].string) {
                        Text(plural(flake["hits"].count, "hit"))
                        if let state = StateWord(state: flake["status"].string) { state }
                    }
                }
                section("Missed in review", learning["reviews"]["missed"]) { row in
                    ReportRow(title: row["mistake_id"].text, detail: row["review"].string ?? "No review recorded",
                              action: URL(string: row["pr_url"].string ?? "").map { url in { Task { await LinkPolicy.open(url, in: model) } } })
                }
            }
        }
        .keepsFresh(data, model, every: 60)
    }

    @ViewBuilder
    private func section<Row: View>(_ title: String, _ rows: JSON, @ViewBuilder row: @escaping (JSON) -> Row) -> some View {
        if !rows.array.isEmpty {
            SectionLabel(title)
            ForEach(Array(rows.array.enumerated()), id: \.offset) { _, value in row(value) }
        }
    }
}
