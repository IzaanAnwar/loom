// Adapted from loom's web board pages (routes/now, routes/decisions, routes/my, routes/home); layout after
// OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// What waits on the owner and what is theirs: the Now queue (Needs you's rows, most blocking first, then every ask
/// in full), every decision by state with its answers, the owner's own items, and Home.
struct NeedsYouPage: View {
    let model: TodayModel
    @State private var tab = Tab.now

    enum Tab: String, CaseIterable {
        case now = "Now"
        case decisions = "Decisions"
        case mine = "My work"
        case home = "Home"
    }

    var body: some View {
        ItemHost(model: model) {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    PageTabs(tab: $tab)
                    Spacer()
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 10)
                Divider()
                switch tab {
                case .now: NowQueue(model: model)
                case .decisions: DecisionsList(model: model)
                case .mine: NeedsYouMine(model: model)
                case .home: NeedsYouHome(model: model)
                }
            }
            .navigationTitle("Needs you")
        }
    }
}

// MARK: Now

private struct NowQueue: View {
    let model: TodayModel
    @State private var data = PageData("now.get")
    @State private var inFull = false

    var body: some View {
        PageBody(data: data, title: "Now") { now in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack {
                        Spacer()
                        if now["away"].bool {
                            Label("Away until \(now["presence"]["away_until"].date?.formatted(date: .abbreviated, time: .shortened) ?? "later")",
                                  systemImage: "moon").foregroundStyle(.secondary)
                            Button("I’m back") { Task { await data.act(model, "presence.set", [:], done: "Welcome back") } }
                        } else {
                            Menu("Away") {
                                ForEach(["2h", "12h", "1d", "3d"], id: \.self) { span in
                                    Button("For \(span)") {
                                        Task { await data.act(model, "presence.set", ["away_for": .string(span)], done: "Away for \(span)") }
                                    }
                                }
                            }
                            .fixedSize()
                            .help("While you are away, sessions ask the supervisor first.")
                        }
                    }
                    if let stalled = now["sync_stalled"].string {
                        Label(stalled, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    }
                    NeedsYouRows(model: model)
                    let cards = now["cards"].array
                    let gates = cards.filter { !$0["gate_for"].isNull } + cards.filter { $0["gate_for"].isNull }
                    if !gates.isEmpty {
                        DisclosureGroup("Each question in full (\(gates.count))", isExpanded: $inFull) {
                            ForEach(Array(gates.enumerated()), id: \.offset) { _, card in
                                AskCard(card: card, data: data, model: model)
                            }
                        }
                    }
                    let reviews = now["needs"]["reviews"].array
                    if !reviews.isEmpty {
                        PageHeading(title: "Reviews waiting", count: reviews.count)
                        ForEach(Array(reviews.enumerated()), id: \.offset) { _, pr in
                            if let url = URL(string: pr["url"].string ?? "") {
                                Link("\(pr["repo"].text)#\(pr["number"].text) \(pr["title"].string ?? "")", destination: url)
                            }
                        }
                    }
                    let messages = now["needs"]["messages"].array
                    if !messages.isEmpty {
                        PageHeading(title: "Messages for you", count: messages.count)
                        ForEach(Array(messages.enumerated()), id: \.offset) { _, message in
                            FactRow(title: message["text"].text, subtitle: message["from_label"].string ?? message["from"].string) {
                                Ago(value: message["at"])
                            }
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 5)
    }
}

/// One ask, in full: the headline, the situation, why it matters, the gate's facts, the options with their
/// descriptions, and Explain more, Done and Drop. Approving a gate asks for Touch ID with loom's words.
private struct AskCard: View {
    let card: JSON
    let data: PageData
    let model: TodayModel
    @State private var typed = ""
    @State private var forAgents = false

    private var id: String { card["id"].text }
    private var options: [String] {
        let given = card["options"].array.compactMap(\.string)
        return given.isEmpty ? ["Approve", "Reject"] : given
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                if let gate = card["gate_for"].string { StateChip("\(gate) gate", tint: .orange) }
                Text(card["headline"].string ?? card["what"].text).font(.headline)
                Spacer()
                Text(id).font(.caption.monospaced()).foregroundStyle(.secondary)
                Ago(value: card["opened_at"])
            }
            if let origin = card["origin"].string { Text(origin).font(.caption).foregroundStyle(.secondary) }
            if let situation = card["situation"].string { Text(situation) }
            Text(card["ask_plain"].string ?? card["ask"].text).textSelection(.enabled)
            if let why = card["why"].string, !why.isEmpty { Text("Why it matters: \(why)").foregroundStyle(.secondary) }
            if !card["gate"].isNull { NeedsYouGate(gate: card["gate"]) }
            ForEach(Array(card["fields"].array.enumerated()), id: \.offset) { _, field in
                HStack {
                    LabeledContent(field["name"].text, value: field["value"].text)
                    Button {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(field["value"].text, forType: .string)
                    } label: { Image(systemName: "doc.on.doc") }
                    .buttonStyle(.borderless)
                    .help("Copy")
                }
            }
            if !card["diff"].isNull {
                LabeledContent("Before", value: card["diff"]["before"].text)
                LabeledContent("After", value: card["diff"]["after"].text)
            }
            if let verify = card["verify"].string { Text("Checked by: \(verify)").foregroundStyle(.secondary) }
            ForEach(Array(card["earlier"].array.enumerated()), id: \.offset) { _, earlier in
                Text("Earlier, \(earlier["id"].text): \(earlier["what"].text) → \(earlier["answer"].text)")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let liveness = card["liveness"].string { Text(liveness).font(.caption).foregroundStyle(.secondary) }
            if let held = card["held"]["said"].string { Label("You said: \(held)", systemImage: "hand.raised").foregroundStyle(.orange) }
            if let work = card["work"]["id"].string { ItemLink(id: work, title: card["work"]["title"].string) }
            ForEach(Array(options.enumerated()), id: \.offset) { index, option in
                HStack(alignment: .firstTextBaseline) {
                    if index == 0 {
                        Button(option) { answer(option) }.buttonStyle(.borderedProminent)
                    } else {
                        Button(option, role: option.lowercased().hasPrefix("reject") ? .destructive : nil) { answer(option) }
                    }
                    let descriptions = card["descriptions"].array
                    if descriptions.indices.contains(index) { Text(descriptions[index].text).foregroundStyle(.secondary) }
                }
            }
            HStack {
                TextField("Or type an answer", text: $typed)
                    .onSubmit { if !typed.isEmpty { answer(typed) } }
                Button("Answer") { answer(typed) }.disabled(typed.trimmingCharacters(in: .whitespaces).isEmpty)
                Divider().frame(height: 16)
                Button("Explain more") {
                    Task { await data.act(model, "decision.explain", ["id": .string(id)], done: "Asked for a plainer explanation") }
                }
                .disabled(card["explain_asked"].string != nil)
                Button("Done") { Task { await data.act(model, "decision.done", ["id": .string(id)], done: "\(id) done") } }
                Button("Drop", role: .destructive) { Task { await data.act(model, "decision.drop", ["id": .string(id)], done: "\(id) dropped") } }
            }
            if let commands = card["for_agents"].array.compactMap(\.string) as [String]?, !commands.isEmpty {
                DisclosureGroup("For agents", isExpanded: $forAgents) {
                    Text(commands.joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled)
                }
                .font(.caption)
            }
        }
        .disabled(data.acting)
        .fixedSize(horizontal: false, vertical: true)
        .pagePanel()
    }

    private func answer(_ text: String) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        Task {
            if await data.act(model, "decision.answer", ["id": .string(id), "answer": .string(text)], done: "\(id) answered: \(text)") {
                typed = ""
            }
        }
    }
}

private struct NeedsYouGate: View {
    let gate: JSON

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                if let url = URL(string: gate["pr_url"].string ?? "") { Link(gate["pr_label"].text, destination: url) }
                Text(gate["pr_title"].string ?? "").lineLimit(1)
                Spacer()
                StateChip("CI \(gate["ci"].text)", tint: gate["ci"].string == "green" ? .green : gate["ci"].string == "red" ? .red : .blue)
                StateChip(gate["review"].text, tint: gate["review_ok"].bool ? .green : .orange)
            }
            Text(gate["reason"].text).foregroundStyle(.secondary)
            HStack(spacing: 12) {
                if let files = gate["files_changed"].int { Text(plural(files, "file") + " changed") }
                Text(plural(gate["rounds"].int ?? 0, "review round"))
                if let domain = gate["domain"].string { Text(domain) }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            ForEach(gate["summary"].array.compactMap(\.string), id: \.self) { line in Text("• \(line)").font(.callout) }
        }
        .padding(8)
        .background(Color.orange.opacity(0.06), in: RoundedRectangle(cornerRadius: 6))
    }
}

// MARK: Decisions

private struct DecisionsList: View {
    let model: TodayModel
    @State private var state = "open"
    @State private var data = PageData("decision.list", args: ["state": "open"])
    @State private var selected: String?

    var body: some View {
        HSplitView {
            VStack(alignment: .leading, spacing: 8) {
                Picker("State", selection: $state) {
                    ForEach(["open", "answered", "done", "dropped"], id: \.self) { Text($0.capitalized).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .padding([.horizontal, .top], 12)
                PageBody(data: data, title: "Decisions") { list in
                    List(selection: $selected) {
                        if list.array.isEmpty { EmptyLine("No \(state) decisions.") }
                        ForEach(Array(list.array.enumerated()), id: \.offset) { _, decision in
                            VStack(alignment: .leading, spacing: 2) {
                                HStack {
                                    Text(decision["id"].text).font(.caption.monospaced()).foregroundStyle(.secondary)
                                    if let gate = decision["gate_for"].string { StateChip("\(gate) gate", tint: .orange) }
                                    Spacer()
                                    Ago(value: decision["opened_at"])
                                }
                                Text(decision["what"].text).lineLimit(2)
                                if let answer = decision["answer"].string { Text("→ \(answer)").font(.caption).foregroundStyle(.secondary) }
                            }
                            .tag(decision["id"].text)
                        }
                    }
                }
            }
            .frame(minWidth: 280, idealWidth: 340)
            Group {
                if let selected {
                    DecisionDetail(model: model, id: selected)
                } else {
                    ContentUnavailableView("Pick a decision", systemImage: "checkmark.bubble")
                }
            }
            .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)
        }
        .onChange(of: state) { _, value in
            data.args = ["state": .string(value)]
            selected = nil
            Task { await data.load(model) }
        }
        .keepsFresh(data, model, every: 8, key: state)
    }
}

private struct DecisionDetail: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData
    @State private var newAnswer = ""
    @State private var reason = ""

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData("decision.get", args: ["id": .string(id)]))
    }

    var body: some View {
        PageBody(data: data, title: id) { view in
            let decision = view["decision"]
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text(id).font(.callout.monospaced()).foregroundStyle(.secondary)
                        StateChip.stage(decision["state"].string)
                        if let gate = decision["gate_for"].string { StateChip("\(gate) gate", tint: .orange) }
                        Text(decision["kind"].text).foregroundStyle(.secondary)
                    }
                    Text(decision["what"].text).font(.title3.weight(.semibold))
                    Text(decision["ask"].text).textSelection(.enabled)
                    Text(decision["unblocks"].text).foregroundStyle(.secondary)
                    if let work = view["work"]["id"].string { ItemLink(id: work, title: view["work"]["title"].string) }
                    if view["owner_confirms"].bool, let work = decision["work_id"].string {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("An agent approved this plan for you. It waits for your own Approve and create.")
                            Button("Approve and create") {
                                Task { await data.act(model, "plan.approve", ["id": .string(work), "decision": .string(id)], done: "Plan items created") }
                            }
                            .buttonStyle(.borderedProminent)
                        }
                        .pagePanel()
                    }
                    PageHeading(title: "Answers", count: view["answers"].count)
                    ForEach(Array(view["answers"].array.enumerated()), id: \.offset) { _, step in
                        FactRow(title: step["answer"].text, subtitle: "\(step["kind"].text) by \(step["by"].text) via \(step["from"]["via"].text)") {
                            Ago(value: step["at"])
                        }
                    }
                    if !view["conflicts"].array.isEmpty {
                        PageHeading(title: "Conflicts", count: view["conflicts"].count)
                        ForEach(Array(view["conflicts"].array.enumerated()), id: \.offset) { _, conflict in
                            Text("\(conflict["what"].text): \(conflict["standing"].text) vs \(conflict["other_answer"].text)")
                                .foregroundStyle(.orange)
                        }
                    }
                    if decision["state"].string == "answered" {
                        PageHeading(title: "Change the answer")
                        TextField("New answer", text: $newAnswer)
                        TextField("Why it changed", text: $reason)
                        Button("Change answer") {
                            Task {
                                await data.act(model, "decision.supersede",
                                               ["id": .string(id), "answer": .string(newAnswer), "reason": .string(reason)],
                                               done: "Answer changed")
                            }
                        }
                        .disabled(newAnswer.isEmpty || reason.isEmpty || data.acting)
                    }
                    PageHeading(title: "Timeline", count: view["events"].count)
                    ForEach(Array(view["events"].array.suffix(50).enumerated()), id: \.offset) { _, event in
                        FactRow(title: event["type"].string ?? event["kind"].text, subtitle: event["actor_id"].string) { Ago(value: event["ts"]) }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 10, key: id)
    }
}

// MARK: My work

private struct NeedsYouMine: View {
    let model: TodayModel
    @State private var data = PageData("board.get")

    var body: some View {
        PageBody(data: data, title: "My work") { board in
            let cards = board["columns"].array.flatMap { $0["cards"].array }
            let me = owner(of: cards)
            let mine = cards.filter { $0["accountable_id"].string == me && $0["state"].string != "cancelled" }
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let me { Text("Items you are accountable for (\(me)).").foregroundStyle(.secondary) }
                    ForEach(Array(board["columns"].array.enumerated()), id: \.offset) { _, column in
                        let rows = column["cards"].array.filter { card in mine.contains { $0["id"] == card["id"] } }
                        if !rows.isEmpty {
                            PageHeading(title: (column["state"].string ?? "").words.capitalized, count: rows.count)
                            ForEach(Array(rows.enumerated()), id: \.offset) { _, card in
                                row(card)
                            }
                        }
                    }
                    if mine.isEmpty { EmptyLine("Nothing is assigned to you on this board.") }
                    let needs = board["needs_you"].array
                    if !needs.isEmpty {
                        PageHeading(title: "Waiting on you", count: needs.count)
                        ForEach(Array(needs.enumerated()), id: \.offset) { _, decision in
                            FactRow(title: decision["what"].text, subtitle: decision["id"].string) { Ago(value: decision["opened_at"]) }
                        }
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 10)
    }

    /// One item the owner is accountable for: its title, its PRs with their CI, and its stage.
    private func row(_ card: JSON) -> some View {
        HStack {
            ItemLink(id: card["id"].text, title: card["title"].string)
            Spacer()
            ForEach(Array(card["prs"].array.enumerated()), id: \.offset) { _, pr in
                StateChip("#" + pr["number"].text + " CI " + pr["ci"].text)
            }
            StateChip.stage(card["stage"].string)
        }
    }

    /// The board's most common accountable person stands for the owner, as the web page did without a directory.
    private func owner(of cards: [JSON]) -> String? {
        var counts: [String: Int] = [:]
        for card in cards { if let id = card["accountable_id"].string { counts[id, default: 0] += 1 } }
        return counts.max { $0.value < $1.value }?.key
    }
}

// MARK: Home

private struct NeedsYouHome: View {
    let model: TodayModel
    @State private var data = PageData("home.get")

    var body: some View {
        PageBody(data: data, title: "Home") { home in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    HStack(spacing: 10) {
                        PageStat(label: "need you", value: home["needs_me"]["count"].text)
                        PageStat(label: "live sessions", value: "\(home["live"]["sessions"].count)")
                        PageStat(label: "free builder slots", value: home["up_next"]["free_slots"].text)
                        PageStat(label: "reviews waiting", value: home["needs_me"]["waiting_on_review"].text)
                    }
                    if let stalled = home["sync_stalled"].string { Label(stalled, systemImage: "exclamationmark.triangle").foregroundStyle(.orange) }
                    if let truth = home["truth"].string { Text(truth).foregroundStyle(.secondary) }
                    PageHeading(title: "Live now", count: home["live"]["sessions"].count)
                    ForEach(Array(home["live"]["sessions"].array.enumerated()), id: \.offset) { _, lane in
                        FactRow(title: lane["session"]["name"].string ?? lane["session"]["id"].text,
                                subtitle: lane["now"]["summary"].string ?? lane["now"]["work"]["title"].string) {
                            if let work = lane["now"]["work"]["id"].string { ItemLink(id: work) }
                            StateChip.stage(lane["status"].string)
                        }
                    }
                    PageHeading(title: "Up next", count: home["up_next"]["items"].count)
                    ForEach(Array(home["up_next"]["items"].array.enumerated()), id: \.offset) { _, row in
                        HStack {
                            ItemLink(id: row["work_id"].text, title: row["title"].string)
                            Text(row["why"].text).foregroundStyle(.secondary).lineLimit(1)
                            Spacer()
                            StateChip.stage(row["status"].string)
                        }
                    }
                    let epics = home["epics"].array
                    if !epics.isEmpty {
                        PageHeading(title: "Epics on now", count: epics.count)
                        ForEach(Array(epics.enumerated()), id: \.offset) { _, epic in
                            HStack {
                                ItemLink(id: epic["work"]["id"].text, title: epic["title"].string)
                                Spacer()
                                Text(epic["parts"]["words"].text).foregroundStyle(.secondary)
                                StateChip(epic["status"].text, tint: epic["status"].string == "at_risk" ? .red : .secondary)
                            }
                        }
                    }
                    let shipped = home["shipped"].array
                    if !shipped.isEmpty {
                        PageHeading(title: "Shipped since you last looked", count: shipped.count)
                        ForEach(Array(shipped.enumerated()), id: \.offset) { _, row in
                            HStack { ItemLink(id: row["work"]["id"].text, title: row["work"]["title"].string); Spacer(); Ago(value: row["at"]) }
                        }
                    }
                    let people = home["load"]["people"].array
                    if !people.isEmpty {
                        PageHeading(title: "Who carries what")
                        ForEach(Array(people.enumerated()), id: \.offset) { _, load in
                            FactRow(title: load["name"].text, subtitle: "\(load["open"].count) open · \(load["shipped_week"].count) shipped this week") {
                                if load["over"].bool { StateChip("over limit", tint: .orange) }
                            }
                        }
                    }
                    if let line = home["throttle"]["line"].string {
                        PageHeading(title: "Full throttle")
                        Text(line).font(.callout)
                        Text("`loom throttle off` gives you your waits back.").font(.caption).foregroundStyle(.secondary)
                    }
                    PageHeading(title: "This Mac")
                    Text(home["machine"].entries.filter { $0.value.string != nil }.map { "\($0.key.words): \($0.value.text)" }.joined(separator: " · "))
                        .font(.caption).foregroundStyle(.secondary)
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 10)
    }
}
