// Adapted from loom's web board pages (routes/rules, routes/mistakes, routes/learning); layout after OpenBoard
// (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The owner's rules as data: those proposed and waiting on the owner, those in force, and those retired.
struct LearningRules: View {
    let model: TodayModel
    let tabs: ReportTabs
    @State private var data = PageData("rules.list")
    @State private var retiring: JSON?
    @State private var retiredOpen = false

    var body: some View {
        PageBody(data: data, title: "Rules") { rules in
            let proposed = rules.array.filter { $0["status"].string == "proposed" }
            let active = rules.array.filter { $0["status"].string == "active" }
            let retired = rules.array.filter { $0["status"].string == "retired" }
            InsightsColumn {
                tabs
                PageHeadline(title: proposed.isEmpty ? "\(plural(active.count, "rule")) in force" : "\(plural(proposed.count, "rule")) \(proposed.count == 1 ? "waits" : "wait") for your answer",
                             lead: proposed.isEmpty ? "Sessions follow these. A rule you retire stays in the record." : "\(plural(active.count, "rule")) in force. Accept a proposal and sessions follow it from their next step.")
                if !proposed.isEmpty {
                    SectionLabel("Proposed", top: 0)
                    ForEach(proposed, id: \.["id"]) { rule in RuleRow(rule: rule, data: data, model: model) { retiring = rule } }
                }
                SectionLabel("In force", top: proposed.isEmpty ? 0 : 24)
                if active.isEmpty { EmptyLine("No rule is in force yet.").padding(.horizontal, 10) }
                ForEach(active, id: \.["id"]) { rule in RuleRow(rule: rule, data: data, model: model) { retiring = rule } }
                if !retired.isEmpty {
                    FoldHead(title: "Retired", count: retired.count, isOpen: retiredOpen) { withMotion(Motion.fold) { retiredOpen.toggle() } }
                        .padding(.top, 18)
                    VStack(alignment: .leading, spacing: 0) {
                        if retiredOpen {
                            ForEach(retired, id: \.["id"]) { rule in RuleRow(rule: rule, data: data, model: model) {} }.transition(.opacity)
                        }
                    }
                    .clipped()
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

/// One rule: what it says, where it came from, and Accept, Reject or Retire.
private struct RuleRow: View {
    let rule: JSON
    let data: PageData
    let model: TodayModel
    let retire: () -> Void

    var body: some View {
        let status = rule["status"].string
        VStack(alignment: .leading, spacing: 5) {
            Text(rule["text"].text).font(TextStyle.body).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            HStack(spacing: 6) {
                Text([rule["scope"].string.flatMap { $0 == "all" ? nil : $0 }, rule["added_by"].string.map { "added by \(PlainWords.actor($0))" }]
                    .compactMap { $0 }.joined(separator: " · "))
                Ago(value: rule["added_at"])
            }
            .font(.system(size: 12)).foregroundStyle(Ink.tertiary)
            if let source = rule["source"].string {
                ClampedText(Self.evidence(source), lines: 1).font(.system(size: 12)).foregroundStyle(Ink.tertiary)
            }
            if !rule["when_words"].array.isEmpty {
                Text("When a question says \(rule["when_words"].array.compactMap(\.string).map { "“\($0)”" }.joined(separator: ", "))")
                    .font(.system(size: 12)).foregroundStyle(Ink.secondary)
            }
            if let why = rule["retired_why"].string { Text("Retired: \(why)").font(.system(size: 12)).foregroundStyle(Ink.secondary) }
            if status != "retired" {
                HStack(spacing: 8) {
                    if status == "proposed" {
                        ActionButton("Accept") { await data.act(model, "rule.confirm", ["id": rule["id"]], done: "Rule accepted") }
                            .buttonStyle(.secondary)
                    }
                    Button(status == "proposed" ? "Reject…" : "Retire…", action: retire).buttonStyle(.secondary)
                }
                .padding(.top, 4)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
    }
}

extension RuleRow {
    /// Where a rule came from, as prose: list marks and doubled quotes gone, the rest left as Markdown to render.
    static func evidence(_ source: String) -> String {
        source.trimmingCharacters(in: CharacterSet(charactersIn: "-•* "))
            .replacingOccurrences(of: "\"\"", with: "\"")
            .replacingOccurrences(of: " agent:main", with: "")
    }
}

/// Why a rule is rejected or retired, before it goes.
private struct RetireSheet: View {
    let rule: JSON
    let data: PageData
    let model: TodayModel
    let close: () -> Void
    @State private var why = ""

    var body: some View {
        let proposed = rule["status"].string == "proposed"
        VStack(alignment: .leading, spacing: 14) {
            Text(proposed ? "Reject this rule" : "Retire this rule").font(TextStyle.title).foregroundStyle(Ink.label)
            Text(rule["text"].text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            TextField("Why", text: $why, axis: .vertical).lineLimit(2...5).textFieldStyle(.roundedBorder)
            Text(proposed ? "It never takes effect; the session that proposed it reads why." : "Sessions stop following it; it stays in the record.")
                .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            HStack(spacing: 8) {
                Spacer()
                Button("Cancel", action: close).buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                ActionButton(proposed ? "Reject Rule" : "Retire Rule") {
                    if await data.act(model, "rule.retire", ["id": rule["id"], "why": .string(why)], done: proposed ? "Rule rejected" : "Rule retired") { close() }
                }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
                .off(why.trimmed.isEmpty ? "Say why first" : nil)
            }
        }
        .padding(20)
        .frame(width: 460)
    }
}

/// What went wrong, as observed: how many escaped, how many were caught before a merge or stopped by a guard, by
/// kind and repo, and each record.
struct LearningMistakes: View {
    let model: TodayModel
    let tabs: ReportTabs
    let days: Int
    @State private var data = PageData("mistakes.list")
    @State private var noting: JSON?

    var body: some View {
        PageBody(data: data, title: "Mistakes") { page in
            let stats = page["stats"]
            let records = page["mistakes"].array
            InsightsColumn {
                tabs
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
                if records.isEmpty { EmptyLine("No mistakes recorded.").padding(.horizontal, 10) }
                ForEach(Array(records.prefix(40).enumerated()), id: \.offset) { _, mistake in
                    ReportRow(title: (mistake["error_text"].string ?? mistake["signal"].string ?? mistake["kind"].text).plainLine,
                              detail: [mistake["kind"].string?.sentence, mistake["repo"].string, mistake["work_id"].string, mistake["detected_by"].string.map { "found by \($0)" }]
                                .compactMap { $0 }.joined(separator: " · "),
                              action: { noting = mistake }) {
                        if let outcome = StateWord(state: mistake["outcome"].string) { outcome }
                        Ago(value: mistake["at"])
                    }
                    .help("Add a note to \(mistake["id"].text)")
                }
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

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Note on \(mistake["id"].text)").font(TextStyle.title).foregroundStyle(Ink.label)
            if let text = mistake["error_text"].string ?? mistake["signal"].string {
                Text(text).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(6).textSelection(.enabled)
            }
            Form {
                TextField("What happened", text: $note, axis: .vertical).lineLimit(2...6)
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
                    if await data.act(model, "mistake.note", args, done: "Note saved") { close() }
                }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 460)
        .onAppear { detectedBy = mistake["detected_by"].string ?? "" }
    }
}

/// Whether loom learns: escaped against caught each week, how reviewers do, which mistakes became checks, the
/// guards and flaky tests.
struct LearningLoop: View {
    let model: TodayModel
    let tabs: ReportTabs
    let days: Int
    @State private var data = PageData("learning.get")

    var body: some View {
        PageBody(data: data, title: "Learning") { learning in
            let weeks = learning["weeks"].array.filter { within($0["start"], days: days + 6) }
            let escaped = weeks.compactMap { $0["escaped"].double }.reduce(0, +)
            let caught = weeks.compactMap { $0["caught"].double }.reduce(0, +)
            InsightsColumn {
                tabs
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
                if reviewers.isEmpty { EmptyLine("No review findings recorded.").padding(.horizontal, 10) }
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
                              action: URL(string: row["pr_url"].string ?? "").map { url in { NSWorkspace.shared.open(url) } })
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
