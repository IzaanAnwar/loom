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
    /// Why a shared card's links could not be read: the card still shows, with the reason where its links go.
    @State private var linksFailure: String?
    /// The part a search hit asked for, scrolled to once the item has loaded.
    @State private var spot: SearchOpening.Spot?
    @Environment(\.openWindow) private var openWindow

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
                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 16) {
                            TitleLine(model: model, item: item)
                            Steps(stage: stage(of: item), hue: item.place?.hue).padding(.top, 2)
                            Properties(model: model, item: item, stage: stage(of: item), card: shared, detail: detail, since: since, cause: detail?.movedBy)
                            ItemLevers(model: model, item: item)
                            Segments(selection: $tab, options: ItemTab.allCases.map { ($0, title(of: $0)) })
                            switch tab {
                            case .overview:
                                if let linksFailure {
                                    InlineError(reason: "loom can’t read this card’s links: \(linksFailure)") { await load() }
                                }
                                ItemOverview(model: model, item: item, card: shared, detail: detail, links: links, open: open)
                            case .activity: ItemActivity(entries: activity)
                            case .thread: ItemThread(model: model, item: item, card: shared, detail: detail)
                            }
                        }
                        .padding(.horizontal, isPanel ? 20 : 28)
                        .padding(.bottom, 40)
                        .frame(maxWidth: isPanel ? .infinity : Metrics.column, alignment: .leading)
                    }
                    .scrollIndicators(.automatic)
                    .pinnedHeader { header(item) }
                    .task(id: "\(String(describing: spot))|\(detail != nil)") {
                        guard let wanted = spot, detail != nil else { return }
                        // The section is laid out a frame after its tab shows.
                        await Task.yield()
                        withMotion(Motion.panel) { proxy.scrollTo(wanted, anchor: .top) }
                        spot = nil
                    }
                }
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
        .onChange(of: model.openAt, initial: true) { _, wanted in
            // Only the panel showing the item the hit named takes it; an item's own window leaves it be.
            guard isPanel, case .item(let id, let part)? = wanted, case .agent(id) = selection else { return }
            model.openAt = nil
            tab = part.onThread ? .thread : .overview
            spot = part == .handoff || part == .links ? part : nil
        }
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
        if case .agent = selection { return detail?.detail.work.stageSince?.loomDate ?? item?.stageSince }
        return nil
    }

    /// Its stage from the item's own record when read, as its time in the step and its PR line are, so the steps,
    /// "Where it is" and the pull request never come from two reads.
    private func stage(of item: BoardItem) -> String {
        if case .agent = selection, let stage = detail?.detail.work.stage { return stage }
        return item.stage
    }

    private var activity: [TimelineEntry] {
        detail?.timeline ?? shared?.timeline ?? []
    }

    /// The item's id and, on the right, its own window, the ••• menu and close; level with the page's bar.
    private func header(_ item: BoardItem) -> some View {
        HStack(spacing: 2) {
            Group {
                if let id = item.shortID {
                    Text(id).font(TextStyle.itemID).foregroundStyle(Ink.tertiary).textSelection(.enabled)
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
                if model.hasWaitingParts(item) {
                    Button("Put on Now With Its Parts") { Task { await model.perform(.putOnNow(item.id, short: item.short)) } }
                }
                if item.kind == .agent {
                    Divider()
                    ItemLeverMenu(model: model, item: item)
                    Divider()
                }
                Button("Copy for an Agent") { Pasteboard.copy(model.agentBrief(for: item)) }
                Button("Copy Link") { Pasteboard.copy(item.link) }
                Button("Copy ID") { Pasteboard.copy(item.id) }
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
            .help(item.kind == .agent ? "Rename, hand on, snooze, block, cancel and copy" : "Rename, copy, share and archive")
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

    private func load() async {
        guard let client = model.client else { return }
        do {
            switch selection {
            case .agent(let id):
                detail = try await client.call(.agentGet, args: ["id": id])
            case .shared(let id):
                detail = nil
                do {
                    links = try await client.call(.sharedLinks, args: ["id": id])
                    linksFailure = nil
                } catch {
                    links = []
                    linksFailure = error.localizedDescription
                }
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
            stateSince: nil, stageSince: work.stageSince, stageCause: work.stageCause, ask: nil, askID: nil, askName: nil, health: nil,
            sharedID: detail.sharedID, finished: nil
        ))
    }
}

extension String {
    /// A loom timestamp as a short date and time.
    var shortTime: String {
        loomDate.map { Clock.dayAndTime($0) } ?? self
    }
}
