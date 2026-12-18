// Item panel adapted from OpenBoard's TaskDetailView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

/// An item in full, in the inspector or in its own window: its stage, with the fact that moved it there and what it
/// waits on next; what people own (plan, assignee, module, labels); and its description, activity and thread.
struct ItemDetail: View {
    let model: TodayModel
    let selection: TodayModel.Selection
    var isPanel = false
    @State private var detail: AgentDetail?
    @State private var links: [LinkedWork] = []
    @State private var tab = ItemTab.overview
    @State private var failure: String?
    @Environment(\.openWindow) private var openWindow

    enum ItemTab: String, CaseIterable { case overview = "Overview", activity = "Activity", thread = "Thread" }

    private var shared: SharedCard? {
        guard case .shared(let id) = selection else { return nil }
        return model.shared.first { $0.id == id }
    }

    private var item: BoardItem? {
        switch selection {
        case .shared(let id): model.shared.first { $0.id == id }.map(BoardItem.init)
        case .agent(let id): model.agents.first { $0.id == id }.map(BoardItem.init) ?? detail.map { BoardItem(detail: $0) }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let item {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        TitleLine(model: model, item: item)
                        Steps(stage: item.stage).padding(.top, 2)
                        Properties(model: model, item: item, card: shared, detail: detail, since: since, cause: causeWords(item))
                        Segments(selection: $tab, options: ItemTab.allCases.map { ($0, title(of: $0)) })
                        switch tab {
                        case .overview: ItemOverview(model: model, item: item, card: shared, detail: detail, links: links, open: open)
                        case .activity: ItemActivity(entries: activity)
                        case .thread: ItemThread(model: model, item: item, card: shared)
                        }
                    }
                    .padding(.horizontal, isPanel ? 20 : 28)
                    .padding(.top, 2)
                    .padding(.bottom, 40)
                    .frame(maxWidth: isPanel ? .infinity : 760, alignment: .leading)
                }
                .scrollIndicators(.automatic)
                // An inset, not a row above: a scroll view reaches up under the title bar and would take the header's
                // clicks.
                .safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: 52) }
                .overlay(alignment: .top) { header(item) }
            } else if let failure {
                ErrorState(title: "Can’t open this item", reason: failure) { await load() }
            } else {
                LoadingMark()
            }
        }
        .overlay(alignment: .bottom) {
            if let item, let failure = model.failure, failure.on == item.id {
                FloatingNote(text: failure.text, isError: true) { model.failure = nil }
            }
        }
        .onExitCommand { if isPanel { model.select(nil) } }
        .task(id: "\(selection)|\(model.refreshCount)") { await load() }
    }

    /// A linked item takes the inspector's place, or opens beside this window.
    private func open(_ other: TodayModel.Selection) {
        guard !isPanel else { return model.select(other) }
        switch other {
        case .agent(let id), .shared(let id): openWindow(id: "item", value: id)
        }
    }

    private func title(of tab: ItemTab) -> String {
        guard tab == .thread else { return tab.rawValue }
        let count = shared?.comments?.count ?? detail?.detail.comments.count ?? 0
        return count > 0 ? "Thread \(count)" : "Thread"
    }

    private var since: Date? {
        if case .agent = selection { return detail?.detail.work.stageSince?.loomDate }
        return nil
    }

    private var activity: [TimelineEntry] {
        if let detail { return detail.timeline }
        guard let card = shared else { return [] }
        let edits = card.history.filter { $0.field != "rank" }.map { change in
            TimelineEntry(at: change.at, kind: change.field == "stage" ? "stage" : "edit", tone: change.field == "stage" ? "stage" : "plain",
                          title: words(for: change), detail: change.field == "stage" ? "From a linked item’s facts" : person(change.actor))
        }
        let comments = (card.comments ?? []).map { comment in
            TimelineEntry(at: comment.at, kind: "message", tone: "plain", title: comment.body, detail: person(comment.author))
        }
        return (edits + comments).sorted { $0.at > $1.at }
    }

    private func person(_ id: String) -> String {
        id == model.me.id ? "You" : model.teammates.first { $0.id == id }?.label ?? id
    }

    /// "Plan: Later → Now", "Description edited".
    private func words(for change: FieldChange) -> String {
        let name = FieldChange.name(change.field)
        let say: (String) -> String = { value in
            switch change.field {
            case "stage": StageTrack.name(value)
            case "horizon": value.sentence
            case "assignee" where value != "—": person(value)
            case "parent": model.title(ofShared: value) ?? (value == "—" ? "None" : "another item")
            default: value == "—" || value.isEmpty ? "None" : value
            }
        }
        if change.field == "body" { return "Description edited" }
        return "\(name): \(say(change.old.label)) → \(say(change.new.label))"
    }

    /// "when PR #418 opened": the fact that moved the stage, in words.
    private func causeWords(_ item: BoardItem) -> String? {
        guard let cause = detail?.detail.work.stageCause else { return nil }
        let pr = item.pr.map { "PR #\($0.number)" } ?? "a PR"
        switch cause.kind {
        case "pr.opened", "pr.linked": return "when \(pr) opened"
        case "pr.merged": return "when \(pr) merged"
        case "pr.ci": return "when CI reported on \(pr)"
        case "run.started": return "when a run started"
        case "deploy.finished": return "when a deploy finished"
        case "evidence.added": return "when evidence was recorded"
        default: return cause.kind.hasPrefix("release.") ? "when a release took it" : nil
        }
    }

    /// The item's id and, on the right, its own window, the ••• menu and close; level with the page's bar.
    private func header(_ item: BoardItem) -> some View {
        HStack(spacing: 2) {
            Group {
                if let id = item.shortID {
                    Text(id).font(TextStyle.mono).foregroundStyle(Ink.tertiary).textSelection(.enabled)
                } else {
                    Text("Shared item").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                }
            }
            .padding(.trailing, 6)
            if model.acting.contains(item.id) { Spinner(size: 11).help("Saving") }
            Spacer(minLength: 4)
            if isPanel {
                IconButton("macwindow", help: "Open in its own window (⌘O)") { model.openWindow(selection) }
            }
            Menu {
                Button("Rename") { model.shell.renaming = selection }
                Button("Copy for an Agent") { copy(model.agentBrief(for: item)) }
                Button("Copy Link") { copy(item.link) }
                Button("Copy ID") { copy(item.id) }
                if let card = shared {
                    ShareLink("Share Link", item: card.link)
                    Divider()
                    Button(card.archivedAt == nil ? "Archive" : "Restore") { Task { await model.setArchived(card.id, card.archivedAt == nil) } }
                }
            } label: {
                Label("More actions", systemImage: "ellipsis")
            }
            .menuStyle(.button)
            .buttonStyle(.icon)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Rename, copy, share and archive")
            if isPanel {
                IconButton("xmark", help: "Close (Esc)") { model.select(nil) }
            }
        }
        .padding(.leading, isPanel ? 20 : 28)
        .padding(.trailing, isPanel ? 12 : 20)
        .frame(height: 52)
        .background(WindowDragArea())
        .background(Ink.window)
    }

    private func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    private func load() async {
        guard let client = model.client else { return }
        do {
            switch selection {
            case .agent(let id):
                detail = try await client.call("agent.get", args: ["id": id])
            case .shared(let id):
                detail = nil
                links = (try? await client.call("shared.links", args: ["id": id])) ?? []
            }
            failure = nil
        } catch {
            failure = error.localizedDescription
        }
    }
}

extension BoardItem {
    /// An agent item from its detail, for an item that is not on the board right now (done, or opened by a link).
    init(detail: AgentDetail) {
        let work = detail.detail.work
        self.init(AgentCard(
            id: work.id, title: work.title, short: detail.short, stage: work.stage, place: nil, pr: nil, on: nil, state: nil,
            horizon: work.horizon, planRank: nil, repo: work.repo, parentID: work.parentID, areas: work.areas, accountable: nil,
            stageSince: work.stageSince, stageCause: work.stageCause, ask: nil, askID: nil, askName: nil, health: nil,
            sharedID: detail.sharedID
        ))
    }
}

/// The short name, and the full title under it when it says more; renamed in place with a double-click or ⇧⌘R.
private struct TitleLine: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        if model.shell.renaming == item.selection {
            TitleField(title: item.title, font: .system(size: 17, weight: .semibold)) { title in
                if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
            }
        } else {
            ItemTitle(short: item.short, title: item.title)
                .onTapGesture(count: 2) { model.shell.renaming = item.selection }
                .help("Double-click to rename (⇧⌘R)")
        }
    }
}

/// An item's head, the same in the panel, its own window and its full page: the short name, the full title under it
/// when that says more, and where it is in five steps.
struct ItemHeader: View {
    let short: String
    let title: String
    let stage: String

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            ItemTitle(short: short, title: title)
            Steps(stage: stage).padding(.top, 2)
        }
    }
}

/// The short name in 17 pt, and the full title under it when it says more.
struct ItemTitle: View {
    let short: String
    let title: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(short)
                .font(.system(size: 17, weight: .semibold))
                .tracking(-0.17)
                .foregroundStyle(Ink.label)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            if title != short {
                Text(title).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .textSelection(.enabled)
    }
}

/// Where the item is in five steps: started, in review, merged and on its way, then live. Done steps are grey, the
/// current one the accent.
struct Steps: View {
    let stage: String

    static func step(_ stage: String) -> Int {
        switch stage {
        case "planned": 0
        case "building": 1
        case "in_pr": 2
        case "merged", "on_qa", "qa_verified": 3
        case "in_prod": 5
        default: 0
        }
    }

    var body: some View {
        let current = Self.step(stage)
        HStack(spacing: 4) {
            ForEach(0..<5, id: \.self) { index in
                Capsule()
                    .fill(index < current ? Ink.tertiary : index == current ? Ink.accent : Ink.fill)
                    .frame(height: 3)
            }
        }
        .accessibilityElement()
        .accessibilityLabel("Stage: \(StageTrack.name(stage))")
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
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 8, weight: .semibold)).foregroundStyle(.tertiary)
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

/// What people own: assignee or session, plan, module, labels and repo.
private struct Properties: View {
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

    /// Where it is: its status or stage, and since when.
    private var whereItIs: String {
        let place = item.ended?.sentence ?? item.place?.title ?? StageTrack.name(item.stage)
        guard let since else { return place }
        return "\(place), \(age(since)) in this step"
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
                    Text(health.state == "quiet" ? "\(health.session), quiet \(span(minutes: health.minutes))" : health.session)
                }
            }
            if let pr = item.pr {
                row("Pull request") {
                    Link(destination: pr.url) {
                        let failed = pr.ci == "failure" && pr.state == "open"
                        Text("#\(String(pr.number)), \(Text(failed ? "checks failed" : pr.state).foregroundStyle(failed ? Ink.bad : Ink.label))")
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
                            ToneChip(label).contextMenu { Button("Remove \(label)") { Task { await model.toggleLabel(label, on: item) } } }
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
            } else if let work = detail?.detail.work {
                if let areas = work.areas, !areas.isEmpty {
                    row("Areas") { FlowLayout(spacing: 4) { ForEach(areas, id: \.self) { ToneChip($0) } } }
                }
                row("Repo") { Text(work.repo ?? "None").foregroundStyle(work.repo == nil ? Ink.tertiary : Ink.label) }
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

extension FieldChange {
    /// A field as Activity names it.
    static func name(_ field: String) -> String {
        switch field {
        case "body", "body_md": "Description"
        case "horizon", "plan": "Plan"
        case "rank": "Order"
        case "parent", "parent_id": "Module"
        case "repo": "Repo"
        case "accountable_id", "assignee": "Assignee"
        default: field.sentence
        }
    }
}

extension String {
    /// A loom timestamp as a short date and time.
    var shortTime: String {
        loomDate?.formatted(date: .abbreviated, time: .shortened) ?? self
    }
}
