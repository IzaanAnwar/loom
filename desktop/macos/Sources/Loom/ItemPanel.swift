// Item panel adapted from OpenBoard's TaskDetailView.swift (MIT). See THIRD_PARTY_NOTICES.md.
//
// CER-850: the item's stage, with the fact that moved it there and what it waits on next; what people own (plan,
// assignee, module, labels); and three tabs: Overview (the description, rendered; who carries it out; its links and
// evidence), Activity (one timeline of facts and edits) and Thread (its room thread).
import AppKit
import SwiftUI

/// The panel on the right: the selected item's detail, resizable from 360 to 480.
struct ItemPanel: View {
    let model: TodayModel
    @AppStorage(SettingKey.panelWidth) private var width = 400.0
    @State private var startWidth: Double?

    static let widths = 360.0...480.0

    var body: some View {
        Group {
            if let selection = model.selection {
                ItemDetail(model: model, selection: selection, isPanel: true)
            }
        }
        .frame(width: width.clamped(to: Self.widths))
        .frame(maxHeight: .infinity, alignment: .top)
        .background(Ink.grouped)
        .overlay(alignment: .leading) {
            Rectangle().fill(Ink.line).frame(width: 1)
                .overlay {
                    Color.clear.frame(width: 8).contentShape(Rectangle())
                        .pointerStyle(.columnResize)
                        .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                            .onChanged { value in
                                let start = startWidth ?? width
                                startWidth = start
                                width = (start - value.translation.width).clamped(to: Self.widths)
                            }
                            .onEnded { _ in startWidth = nil })
                        .help("Drag to resize the panel")
                }
        }
        .onExitCommand { model.select(nil) }
    }
}

/// An item in full: in the panel, or in its own window.
struct ItemDetail: View {
    let model: TodayModel
    let selection: TodayModel.Selection
    var isPanel = false
    @State private var detail: AgentDetail?
    @State private var links: [LinkedWork] = []
    @State private var tab = ItemTab.overview
    @State private var failure: String?

    enum ItemTab: String, CaseIterable { case overview = "Overview", activity = "Activity", thread = "Thread" }

    private var shared: SharedCard? {
        guard case .shared(let id) = selection else { return nil }
        return model.shared.first { $0.id == id }
    }

    private var item: BoardItem? {
        switch selection {
        case .shared(let id): model.sharedItems.first { $0.id == id }
        case .agent(let id): model.agentItems.first { $0.id == id } ?? detail.map { BoardItem(detail: $0) }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let item {
                header(item)
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        TitleLine(model: model, item: item)
                        StageBlock(model: model, item: item, since: since, cause: causeWords(item))
                        Properties(model: model, item: item, card: shared, detail: detail)
                        Segments(selection: $tab, options: ItemTab.allCases.map { ($0, title(of: $0)) })
                        switch tab {
                        case .overview: ItemOverview(model: model, item: item, card: shared, detail: detail, links: links)
                        case .activity: ItemActivity(entries: activity)
                        case .thread: ItemThread(model: model, item: item, card: shared)
                        }
                    }
                    .padding(.horizontal, isPanel ? 16 : 28)
                    .padding(.top, 4)
                    .padding(.bottom, 20)
                    .frame(maxWidth: isPanel ? .infinity : 760, alignment: .leading)
                }
                .scrollIndicators(.automatic)
            } else if let failure {
                ContentUnavailableView("Can’t open this item", systemImage: "exclamationmark.triangle", description: Text(failure))
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: "\(selection)|\(model.refreshCount)") { await load() }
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
        let edits = card.history.map { change in
            TimelineEntry(at: change.at, kind: change.field == "stage" ? "stage" : "edit", tone: change.field == "stage" ? "stage" : "plain",
                          title: "\(FieldChange.name(change.field)): \(change.old.label.words) → \(change.new.label.words)",
                          detail: change.field == "stage" ? "From a linked item’s facts" : change.actor)
        }
        let comments = (card.comments ?? []).map { comment in
            TimelineEntry(at: comment.at, kind: "message", tone: "plain", title: comment.body, detail: comment.author)
        }
        return (edits + comments).sorted { $0.at > $1.at }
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

    private func header(_ item: BoardItem) -> some View {
        HStack(spacing: 4) {
            Text(item.shortID).font(TextStyle.mono).foregroundStyle(Ink.tertiary).textSelection(.enabled)
            CopyButton(help: "Copy ID") { item.id }
            Spacer(minLength: 4)
            CopyButton(help: "Copy for an agent: ID, title, stage, next step and links as Markdown", size: 26,
                       symbol: "doc.on.clipboard") {
                model.agentBrief(for: item)
            }
            if isPanel {
                IconButton("macwindow", help: "Open in its own window (⌘O)", size: 26) { model.openWindow(selection) }
            }
            Menu {
                Button("Rename") { model.shell.renaming = selection }
                Button("Copy Link") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(item.link, forType: .string)
                }
                if let card = shared {
                    ShareLink("Share Link", item: card.link)
                    Divider()
                    Button(card.archivedAt == nil ? "Archive" : "Restore") { Task { await model.setArchived(card.id, card.archivedAt == nil) } }
                }
            } label: {
                Image(systemName: "ellipsis").font(.system(size: 13, weight: .medium)).foregroundStyle(Ink.secondary).frame(width: 26, height: 26)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Rename, archive, share link and more")
            .accessibilityLabel("More actions")
            if isPanel {
                IconButton("xmark", help: "Close (Esc)", size: 26) { model.select(nil) }
            }
        }
        .padding(.horizontal, isPanel ? 12 : 24)
        .frame(height: 44)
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
            id: work.id, title: work.title, stage: work.stage, pr: nil, on: nil, state: nil, horizon: work.horizon,
            planRank: nil, repo: work.repo, parentID: work.parentID, areas: work.areas, accountable: nil,
            stageSince: work.stageSince, stageCause: work.stageCause, ask: nil, health: nil, sharedID: detail.sharedID
        ))
    }
}

/// The title, renamed in place with a double-click or ⇧⌘R.
private struct TitleLine: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        if model.shell.renaming == item.selection {
            TitleField(title: item.title, font: TextStyle.display) { title in
                if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
            }
        } else {
            Text(item.title)
                .displayStyle()
                .foregroundStyle(Ink.label)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .onTapGesture(count: 2) { model.shell.renaming = item.selection }
                .accessibilityAddTraits(.isHeader)
        }
    }
}

/// The stage, the fact that moved it there and since when, the seven-step track, and what it waits on next.
private struct StageBlock: View {
    let model: TodayModel
    let item: BoardItem
    let since: Date?
    let cause: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(item.ended.map { $0.words.capitalized } ?? StageTrack.name(item.stage)).font(TextStyle.headline).foregroundStyle(Ink.label)
                if let line = sinceLine {
                    Text(line).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(2)
                }
            }
            StageTrack(stage: item.stage, isLarge: true)
            HStack(spacing: 0) {
                ForEach(Array(StageTrack.names.enumerated()), id: \.offset) { index, name in
                    let current = StageTrack.stages.firstIndex(of: item.stage) == index
                    Text(name)
                        .font(.system(size: 11, weight: current ? .semibold : .regular))
                        .foregroundStyle(current ? Ink.label : Ink.tertiary)
                        .lineLimit(1)
                        .minimumScaleFactor(0.85)
                        .frame(maxWidth: .infinity)
                }
            }
            .accessibilityHidden(true)
            Rectangle().fill(Ink.line).frame(height: 1)
            next
        }
        .padding(14)
        .surface(Radius.group)
        .help("The stage comes from PRs, CI, QA and releases; a drag never moves it")
    }

    private var sinceLine: String? {
        let time = since.map { $0.formatted(Calendar.current.isDateInToday($0) ? .dateTime.hour().minute() : .dateTime.day().month().hour().minute()) }
        switch (time, cause) {
        case let (time?, cause?): return "since \(time), \(cause)"
        case let (time?, nil): return "since \(time)"
        case let (nil, cause?): return cause
        default: return nil
        }
    }

    @ViewBuilder
    private var next: some View {
        if let ask = item.ask {
            HStack(spacing: 8) {
                HealthDot(.waits)
                Text(ask == "merge_gate" ? "Waits on your merge approval" : ask == "review" ? "Waits on your review" : "Waits on your answer")
                    .font(TextStyle.callout).foregroundStyle(Ink.label)
                Spacer(minLength: 4)
                Button("Open ask") { model.page = .today }.buttonStyle(.loom(.secondary, small: true))
            }
        } else if let health = item.health {
            HStack(spacing: 8) {
                HealthDot(word: health.state)
                Text(health.state == "quiet" ? "\(health.session) has been quiet for \(health.minutes) min" : "\(health.session) is working on it")
                    .font(TextStyle.callout).foregroundStyle(health.state == "working" ? Ink.secondary : Ink.ask)
            }
        } else {
            Text(Self.waitsFor(item.stage)).font(TextStyle.callout).foregroundStyle(Ink.secondary)
        }
    }

    /// What a stage waits on to move.
    static func waitsFor(_ stage: String) -> String {
        switch stage {
        case "planned": "Next: a run starts on it."
        case "building": "Next: a PR opens."
        case "in_pr": "Next: CI and review pass, then a merge."
        case "merged": "Next: a QA deploy or a release takes it."
        case "on_qa": "Next: QA evidence is recorded."
        case "qa_verified": "Next: a prod release takes it."
        case "in_prod": "Shipped."
        default: "Its stage moves as facts arrive."
        }
    }
}

/// What people own: assignee or session, plan, module, labels and repo.
private struct Properties: View {
    let model: TodayModel
    let item: BoardItem
    let card: SharedCard?
    let detail: AgentDetail?
    @State private var newLabel = ""

    var body: some View {
        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 6) {
            if let card {
                row("Assignee") {
                    Menu {
                        Button("No one") { Task { await model.editShared(card.id, ["assignee": .null]) } }
                        ForEach(model.teammates) { person in
                            Button(person.label) { Task { await model.editShared(card.id, ["assignee": .string(person.id)]) } }
                        }
                    } label: {
                        HStack(spacing: 6) {
                            if let assignee = card.assignee { Avatar(name: assignee) }
                            Text(card.assignee ?? "No one").foregroundStyle(card.assignee == nil ? Ink.tertiary : Ink.label)
                        }
                    }
                    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                    .help("Change the assignee")
                }
            } else {
                row("Session") {
                    if let health = item.health {
                        HStack(spacing: 6) { HealthDot(word: health.state); Text(health.words) }
                    } else {
                        Text("None live").foregroundStyle(Ink.tertiary)
                    }
                }
            }
            row("Plan") {
                Menu {
                    ForEach(Lane.allCases) { lane in
                        Button(lane.title) { Task { await model.move(item, to: lane, before: nil) } }.disabled(lane == item.lane)
                    }
                } label: {
                    PillLabel(title: item.lane.title, symbol: "chevron.down")
                }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .help("Plan: moves it between Now, Next and Later (⌘] and ⌘[); its stage stays what the facts say. Same as: loom work plan \(item.id) <now|next|later>")
            }
            if let card {
                row("Module") {
                    Menu {
                        Button("None") { Task { await model.editShared(card.id, ["parent": .null]) } }
                        ForEach(model.shared.filter { $0.id != card.id && $0.isOpen && $0.archivedAt == nil }) { other in
                            Button(other.title) { Task { await model.editShared(card.id, ["parent": .string(other.id)]) } }
                        }
                    } label: {
                        Text(model.title(ofShared: card.parent) ?? "None").foregroundStyle(card.parent == nil ? Ink.tertiary : Ink.label).lineLimit(1)
                    }
                    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                }
                row("Labels") {
                    FlowLayout(spacing: 4) {
                        ForEach(card.labels, id: \.self) { label in
                            ToneChip(label).contextMenu { Button("Remove \(label)") { Task { await model.toggleLabel(label, on: item) } } }
                        }
                        TextField("Add", text: $newLabel)
                            .textFieldStyle(.plain)
                            .font(TextStyle.callout)
                            .frame(width: 60)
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
                    Menu {
                        Button("None") { Task { await model.editShared(card.id, ["repo": .null]) } }
                        ForEach(model.shell.spaces) { space in
                            Button(space.name) { Task { await model.editShared(card.id, ["repo": .string(space.key)]) } }
                        }
                    } label: {
                        Text(model.shell.spaces.first { $0.holds(card.repo) }?.name ?? card.repo ?? "None").lineLimit(1)
                    }
                    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                }
            } else if let work = detail?.detail.work {
                if let areas = work.areas, !areas.isEmpty {
                    row("Areas") { FlowLayout(spacing: 4) { ForEach(areas, id: \.self) { ToneChip($0) } } }
                }
                row("Repo") { Text(work.repo ?? "None").foregroundStyle(work.repo == nil ? Ink.tertiary : Ink.label) }
            }
        }
        .font(TextStyle.body)
        .task { await model.loadTeammates() }
    }

    private func row<Value: View>(_ title: String, @ViewBuilder value: () -> Value) -> some View {
        GridRow {
            Text(title).font(TextStyle.callout).foregroundStyle(Ink.tertiary).frame(width: 80, alignment: .leading)
            value().frame(maxWidth: .infinity, minHeight: 24, alignment: .leading)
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
        default: field.words.capitalized
        }
    }
}

extension String {
    /// A loom timestamp as a short date and time.
    var shortTime: String {
        loomDate?.formatted(date: .abbreviated, time: .shortened) ?? self
    }
}
