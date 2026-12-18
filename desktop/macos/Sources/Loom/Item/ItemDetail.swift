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
                    .frame(maxWidth: isPanel ? .infinity : Metrics.column, alignment: .leading)
                }
                .scrollIndicators(.automatic)
                .pinnedHeader { header(item) }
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
        .frame(height: Metrics.bar)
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
