// Adapted from loom's web board pages (routes/rules, routes/mistakes, routes/learning); layout after OpenBoard
// (MIT). See THIRD_PARTY_NOTICES.md.
import Charts
import SwiftUI

struct LearningRules: View {
    let model: TodayModel
    @State private var data = PageData("rules.list")
    @State private var retiring: JSON?
    @State private var why = ""

    var body: some View {
        PageBody(data: data, title: "Rules") { rules in
            PageScroll {
                ForEach(["proposed", "active", "retired"], id: \.self) { status in
                    let rows = rules.array.filter { $0["status"].string == status }
                    PageHeading(title: status == "proposed" ? "Proposed, waiting on you" : status.capitalized, count: rows.count)
                    if rows.isEmpty { EmptyLine(status == "proposed" ? "No rule waits for you." : "None.") }
                    ForEach(rows, id: \.["id"]) { rule in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(alignment: .firstTextBaseline) {
                                Text(rule["id"].text).font(.caption.monospaced()).foregroundStyle(.secondary)
                                if !rule["scope"].text.isEmpty, rule["scope"].string != nil { ToneChip(rule["scope"].text) }
                                if let gate = rule["gate"].string { ToneChip("\(gate) gate", tone: .neutral) }
                                Spacer()
                                Text("by \(rule["added_by"].text)").font(.caption).foregroundStyle(.secondary)
                                Ago(value: rule["added_at"])
                            }
                            Text(rule["text"].text).textSelection(.enabled)
                            Text("Source: \(rule["source"].text)").font(.caption).foregroundStyle(.secondary)
                            if !rule["when_words"].array.isEmpty {
                                Text("When a question says: \(rule["when_words"].array.compactMap(\.string).joined(separator: ", "))").font(.caption).foregroundStyle(.secondary)
                            }
                            if let answer = rule["answer"].string { Text("It answers: \(answer)").font(.caption) }
                            if let why = rule["retired_why"].string { Text("Retired: \(why)").font(.caption).foregroundStyle(.secondary) }
                            if status != "retired" {
                                HStack {
                                    if status == "proposed" {
                                        ActionButton("Accept") {
                                            await data.act(model, "rule.confirm", ["id": rule["id"]], done: "Rule accepted")
                                        }
                                        .buttonStyle(.borderedProminent)
                                    }
                                    Button(status == "proposed" ? "Reject…" : "Retire…", role: .destructive) { why = ""; retiring = rule }
                                }
                            }
                        }
                        .pagePanel()
                    }
                }
            }
        }
        .sheet(item: Binding(get: { retiring.map(LearningPick.init) }, set: { if $0 == nil { retiring = nil } })) { pick in
            let proposed = pick.value["status"].string == "proposed"
            Form {
                Section {
                    Text(pick.value["text"].text)
                    TextField("Why", text: $why, axis: .vertical).lineLimit(2...5)
                } footer: {
                    Text(proposed ? "It never takes effect; the session that proposed it reads why." : "Sessions stop following it; it stays in the record.")
                }
            }
            .formStyle(.grouped)
            .fixedSize(horizontal: false, vertical: true)
            .frame(width: 440)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel", role: .cancel) { retiring = nil } }
                ToolbarItem(placement: .confirmationAction) {
                    ActionButton(proposed ? "Reject Rule" : "Retire Rule") {
                        if await data.act(model, "rule.retire", ["id": .string(pick.id), "why": .string(why)], done: proposed ? "Rule rejected" : "Rule retired") {
                            retiring = nil
                        }
                    }
                    .off(why.trimmed.isEmpty ? "Say why first" : nil)
                }
            }
        }
        .keepsFresh(data, model, every: 20)
    }
}

private struct LearningPick: Identifiable {
    let value: JSON
    var id: String { value["id"].text }
}

struct LearningMistakes: View {
    let model: TodayModel
    @State private var data = PageData("mistakes.list")
    @State private var noting: JSON?
    @State private var note = ""
    @State private var detectedBy = ""
    @State private var fix = ""

    var body: some View {
        PageBody(data: data, title: "Mistakes") { page in
            let stats = page["stats"]
            PageScroll {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 10)], spacing: 10) {
                    PageStat(label: "escaped", value: stats["escaped"].text)
                    PageStat(label: "caught before merge", value: stats["caught_before_merge"].text)
                    PageStat(label: "prevented by guards", value: stats["prevented"].text)
                    PageStat(label: "recorded", value: stats["total"].text)
                }
                if let left = stats["claims_left_out"].int, left > 0 {
                    Text("\(plural(left, "agent claim")) left out: only observed and owner-recorded mistakes count.").font(.caption).foregroundStyle(.secondary)
                }
                HStack(alignment: .top, spacing: 14) {
                    counts("By kind", stats["by_kind"])
                    counts("By repo", stats["by_repo"], areNames: true)
                    counts("Found by", stats["by_detected_by"])
                }
                PageHeading(title: "Records", count: page["mistakes"].count)
                if page["mistakes"].array.isEmpty { EmptyLine("No mistakes recorded.") }
                ForEach(Array(page["mistakes"].array.enumerated()), id: \.offset) { _, mistake in
                    record(mistake)
                }
            }
        }
        .sheet(item: Binding(get: { noting.map(LearningPick.init) }, set: { if $0 == nil { noting = nil } })) { pick in
            Form {
                TextField("What happened", text: $note, axis: .vertical).lineLimit(2...6)
                Picker("Found by", selection: $detectedBy) {
                    Text("Leave as it is").tag("")
                    ForEach(["owner", "reviewer", "ci", "hook", "self"], id: \.self) { Text($0.sentence).tag($0) }
                }
                TextField("Fix", text: $fix, prompt: Text("A PR or a commit"))
            }
            .formStyle(.grouped)
            .fixedSize(horizontal: false, vertical: true)
            .frame(width: 440)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel", role: .cancel) { noting = nil } }
                ToolbarItem(placement: .confirmationAction) {
                    ActionButton("Save Note") {
                        let args = JSON.args([
                            "id": .string(pick.id), "text": Optional(note).json,
                            "detected_by": Optional(detectedBy).json, "fix": Optional(fix).json,
                        ])
                        if await data.act(model, "mistake.note", args, done: "Note saved") { noting = nil }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 30)
    }

    private func record(_ mistake: JSON) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline) {
                Text(mistake["id"].text).font(.caption.monospaced()).foregroundStyle(.secondary)
                ToneChip(mistake["kind"].text.sentence)
                ToneChip(state: mistake["outcome"].string)
                if let repo = mistake["repo"].string { Text(repo).foregroundStyle(.secondary) }
                Spacer()
                if let work = mistake["work_id"].string { ItemLink(id: work, title: model.agents.first { $0.id == work }?.title) }
                Ago(value: mistake["at"])
                Button("Note…") { note = ""; fix = ""; detectedBy = mistake["detected_by"].string ?? ""; noting = mistake }
            }
            if let text = mistake["error_text"].string ?? mistake["signal"].string {
                Text(text).lineLimit(3).font(.callout).textSelection(.enabled)
            }
            ForEach(Array(mistake["notes"].array.enumerated()), id: \.offset) { _, entry in
                Text("Note: " + (entry["text"].string ?? entry.string ?? "")).font(.caption).foregroundStyle(.secondary)
            }
        }
        .pagePanel()
    }

    private func counts(_ title: String, _ rows: JSON, areNames: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.headline)
            if rows.array.isEmpty { EmptyLine("None.") }
            ForEach(Array(rows.array.prefix(8).enumerated()), id: \.offset) { _, row in
                HStack { Text(areNames ? row["key"].text : row["key"].text.sentence); Spacer(); Text(row["n"].text).monospacedDigit() }.font(.callout)
            }
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .pagePanel()
    }
}

private struct LearningWeek: Identifiable {
    let start: Date
    let kind: String
    let n: Double
    var id: String { "\(start)\(kind)" }
}

struct LearningLoop: View {
    let model: TodayModel
    @State private var data = PageData("learning.get")

    var body: some View {
        PageBody(data: data, title: "Learning") { learning in
            PageScroll {
                let weeks = learning["weeks"].array.flatMap { week -> [LearningWeek] in
                    guard let start = week["start"].date else { return [] }
                    return [LearningWeek(start: start, kind: "escaped", n: week["escaped"].double ?? 0),
                            LearningWeek(start: start, kind: "caught", n: week["caught"].double ?? 0)]
                }
                PageHeading(title: "Escaped and caught")
                Text("Mistakes that reached a merge or prod (escaped) and those caught before, per week.").font(.caption).foregroundStyle(.secondary)
                if weeks.allSatisfy({ $0.n == 0 }) {
                    EmptyLine("No mistakes recorded in these weeks.")
                } else {
                    Chart(weeks) { week in
                        BarMark(x: .value("Week", week.start, unit: .weekOfYear), y: .value("Mistakes", week.n))
                            .foregroundStyle(by: .value("Outcome", week.kind))
                    }
                    .chartForegroundStyleScale(["escaped": Ink.bad, "caught": Ink.ok])
                    .frame(height: 170)
                }
                let reviewers = learning["reviews"]["by_reviewer"].array
                PageHeading(title: "Reviewers", count: reviewers.count, detail: "\(learning["reviews"]["findings"].text) findings")
                if reviewers.isEmpty { EmptyLine("No review findings recorded.") }
                ForEach(Array(reviewers.enumerated()), id: \.offset) { _, row in
                    FactRow(title: row["reviewer"].text, subtitle: "\(plural(row["blockers"].int ?? 0, "blocker")) · \(row["unproven"].text) unproven") {
                        if let rate = row["false_blocker_rate"].double {
                            Text(String(format: "%.0f%% of clean work blocked", rate * 100)).foregroundStyle(.secondary)
                        } else {
                            Text("too few to rate").foregroundStyle(.secondary)
                        }
                    }
                }
                let missed = learning["reviews"]["missed"].array
                if !missed.isEmpty {
                    PageHeading(title: "Missed in review", count: missed.count)
                    ForEach(Array(missed.enumerated()), id: \.offset) { _, row in
                        HStack {
                            Text(row["mistake_id"].text).monospaced()
                            if let url = URL(string: row["pr_url"].string ?? "") { Link("PR", destination: url) }
                            Text(row["review"].string ?? "no review recorded").foregroundStyle(.secondary)
                        }
                    }
                }
                PageHeading(title: "Mistake classes", count: learning["classes"].count)
                ForEach(Array(learning["classes"].array.enumerated()), id: \.offset) { _, row in
                    FactRow(title: row["title"].text, subtitle: [row["rule"].string, row["repo"].string].compactMap { $0 }.joined(separator: " · ")) {
                        Text("\(row["count"].text) seen · \(row["escaped"].text) escaped").monospacedDigit().foregroundStyle(.secondary)
                        ToneChip(row["level"].text.sentence)
                        ToneChip(state: row["status"].string == "enforced" ? "done" : row["status"].string)
                    }
                }
                PageHeading(title: "Guards", count: learning["guards"].count)
                ForEach(Array(learning["guards"].array.enumerated()), id: \.offset) { _, guardRow in
                    FactRow(title: guardRow["signal"].text, subtitle: guardRow["example"].string) {
                        Text("\(guardRow["hits"].text) hits · \(guardRow["recent"].text) recent").monospacedDigit()
                        if guardRow["missing_lever"].bool { ToneChip("No supported path", tone: .neutral) }
                    }
                }
                PageHeading(title: "Flaky tests", count: learning["flakes"].count)
                ForEach(Array(learning["flakes"].array.enumerated()), id: \.offset) { _, flake in
                    FactRow(title: flake["test"].text, subtitle: flake["repo"].string) {
                        Text(plural(flake["hits"].count, "hit")).monospacedDigit()
                        ToneChip(state: flake["status"].string == "fixed" ? "done" : flake["status"].string)
                    }
                }
                let layers = learning["layers"].array
                if !layers.isEmpty {
                    PageHeading(title: "Where mistakes were caught", count: layers.count)
                    ForEach(Array(layers.enumerated()), id: \.offset) { _, layer in
                        FactRow(title: layer["name"].text) {
                            Text(layer["missing"].bool ? "no results yet" : "\(layer["total"].text) caught").foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 60)
    }
}
