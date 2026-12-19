import SwiftUI

/// What people own: assignee or session, plan, module, labels and repo.
struct Properties: View {
    let model: TodayModel
    let item: BoardItem
    let card: SharedCard?
    let detail: AgentDetail?
    let since: Date?
    let cause: String?
    @State private var newLabel = ""
    @State private var messaging = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            fields
            actions
        }
    }

    /// Where it is, as a step, and for how long; "quiet" when nothing has moved it: "In review · quiet 1d".
    private var whereItIs: String {
        if let ended = item.ended { return ended.sentence }
        let step = StageTrack.name(item.stage)
        guard let since else { return step }
        return "\(step) · \(item.place == .notMoving ? "quiet " : "")\(age(since))"
    }

    @ViewBuilder
    private var actions: some View {
        let session = item.health.flatMap { health in model.liveSessions.first { $0.name == health.session } }
        if item.ask != nil || session != nil {
            HStack(spacing: 8) {
                if item.ask != nil {
                    Button("Answer It") { model.showAsk(item.id) }
                        .buttonStyle(.secondary)
                        .help(item.askName ?? "Shows the ask on Today")
                }
                if let session {
                    Button("Message \(session.name)") { messaging = true }
                        .buttonStyle(.secondary)
                        .popover(isPresented: $messaging, arrowEdge: .bottom) {
                            SessionMessage(model: model, session: session) { messaging = false }
                        }
                }
            }
        }
    }

    private var fields: some View {
        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 6) {
            row("Where it is") {
                Text(whereItIs).help(cause.map { "It moved here \($0)" } ?? "Its stage comes from PRs, CI, QA and releases")
            }
            if let health = item.health {
                row("Agent") {
                    let session = model.liveSessions.first { $0.name == health.session }
                    Button { if let session { model.showAgent(session.id) } } label: {
                        HStack(spacing: 6) {
                            AgentMark(name: health.session, state: health.state, minutes: health.minutes, size: 16)
                            Text(health.words)
                        }
                    }
                    .buttonStyle(.quietLink)
                    .disabled(session == nil)
                    .help(session == nil ? health.words : "Open \(health.session)'s page")
                }
            }
            if let pr = item.pr {
                // The item's own record when it has one, so this line and Links and evidence never disagree.
                let facts: any PullRequestFacts = detail?.detail.prs.first { $0.url == pr.url } ?? pr
                row("Pull request") {
                    Link(destination: pr.url) {
                        Text("#\(String(pr.number)), \(Text(facts.status.lowercased()).foregroundStyle(facts.isFailing ? Ink.bad : Ink.label))")
                    }
                    .foregroundStyle(Ink.label)
                    .help("Open \(pr.url.absoluteString)")
                }
            }
            if let card {
                row("Assignee") {
                    choice("Assignee", card.assignee, options: model.teammates.map { ($0.id, $0.label) }, none: "No one") {
                        await model.editShared(card.id, ["assignee": .optional($0)])
                    }
                }
            }
            row("Plan") {
                ValueMenu(title: "Plan", current: item.lane.title, options: Lane.allCases.map { ($0, $0.title) }) { lane in
                    Task { await model.move(item, to: lane, before: nil) }
                }
                .help("Moves it between Now, Next and Later (⌘] and ⌘[). Its stage stays what the facts say.")
            }
            if let card {
                row("Module") {
                    choice("Module", card.parent, options: model.shared.filter { $0.id != card.id && $0.isOpen && $0.archivedAt == nil }.map { ($0.id, $0.title) }) {
                        await model.editShared(card.id, ["parent": .optional($0)])
                    }
                }
                row("Labels") {
                    FlowLayout(spacing: 4) {
                        ForEach(card.labels, id: \.self) { label in
                            StateWord(label).contextMenu { Button("Remove \(label)") { Task { await model.toggleLabel(label, on: item) } } }
                        }
                        TextField("Add", text: $newLabel)
                            .textFieldStyle(.roundedBorder)
                            .controlSize(.small)
                            .frame(width: 72)
                            .onSubmit {
                                let label = newLabel.trimmed.lowercased()
                                newLabel = ""
                                guard !label.isEmpty, !card.labels.contains(label) else { return }
                                Task { await model.editShared(card.id, ["labels": .strings(card.labels + [label])]) }
                            }
                            .accessibilityLabel("Add a label")
                    }
                }
                row("Repo") {
                    choice("Repo", model.shell.spaces.first { $0.holds(card.repo) }?.key ?? card.repo, options: model.shell.spaces.map { ($0.key, $0.name) }) {
                        await model.editShared(card.id, ["repo": .optional($0)])
                    }
                }
            } else {
                // The board's card carries both, so the rows are there from the first frame; the detail only refreshes them.
                let areas = detail?.detail.work.areas ?? item.labels
                let repo = detail?.detail.work.repo ?? item.repo
                if !areas.isEmpty {
                    row("Areas") { Text(areas.joined(separator: ", ")).foregroundStyle(Ink.tertiary) }
                }
                row("Repo") { Text(repo ?? "None").foregroundStyle(repo == nil ? Ink.tertiary : Ink.label) }
            }
        }
        .font(TextStyle.body)
    }

    /// A pop-up of one value or none. A value the options lack (a closed module, a repo of another Mac) still shows.
    private func choice(
        _ title: String, _ value: String?, options: [(id: String, name: String)], none: String = "None", set: @escaping (String?) async -> Void
    ) -> some View {
        let current = value.map { value in options.first { $0.id == value }?.name ?? model.title(ofShared: value) ?? value } ?? none
        return ValueMenu(title: title, current: current, options: [(String?.none, none)] + options.map { (Optional($0.id), $0.name) }) { picked in
            Task { await set(picked) }
        }
    }

    private func row<Value: View>(_ title: String, @ViewBuilder value: () -> Value) -> some View {
        GridRow {
            Text(title).foregroundStyle(Ink.tertiary).frame(width: 104, alignment: .leading)
            value().foregroundStyle(Ink.label).frame(maxWidth: .infinity, minHeight: 22, alignment: .leading)
        }
    }
}

/// A value changed from a menu: plain text like the values beside it, with a small chevron to say it opens.
struct ValueMenu<Value: Hashable>: View {
    let title: String
    let current: String
    let options: [(Value, String)]
    let pick: (Value) -> Void

    var body: some View {
        Menu {
            ForEach(options, id: \.0) { option in Button(option.1) { pick(option.0) } }
        } label: {
            HStack(spacing: 4) {
                Text(current).lineLimit(1).foregroundStyle(Ink.label)
                Image(systemName: "chevron.up.chevron.down").font(Glyph.popUp).foregroundStyle(.tertiary)
            }
            .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel(title)
        .accessibilityValue(current)
    }
}
