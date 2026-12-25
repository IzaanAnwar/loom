import SwiftUI

/// Work: every open item, by where it sits (needs you, being worked on, in review, ready to ship, not moving), as a
/// list or as columns. The Group menu turns it to the plan (Now, Next, Later), where dragging plans an item, to the
/// team's shared items, or to what finished.
struct WorkView: View {
    let model: TodayModel

    private var shell: Shell { model.shell }

    var body: some View {
        let groups = model.workGroups
        PageFrame(title: "Work", subtitle: subtitle(groups)) {
            WorkTools(model: model)
        } content: {
            content(groups)
                .overlay(alignment: .bottom) {
                    if !shell.picks.isEmpty { BulkBar(model: model).transition(.move(edge: .bottom).combined(with: .opacity)) }
                }
                .motion(Motion.swap, value: shell.picks.isEmpty)
        }
        // Picks the page no longer shows go, so a bulk act never reaches an item out of sight.
        .onChange(of: groups.flatMap(\.items).map(\.id)) { _, shown in shell.picks.keep(only: Set(shown)) }
        .onChange(of: shell.grouping, initial: true) { _, grouping in
            model.showAgents(grouping == .finished ? .done : .active)
        }
        .onDisappear { model.markWorkSeen() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in shell.leftWork() }
    }

    @ViewBuilder
    private func content(_ groups: [WorkGroup]) -> some View {
        ZStack {
            if groups.allSatisfy(\.items.isEmpty) {
                WorkEmpty(model: model)
            } else if shell.layout == .board && shell.grouping != .changes {
                VStack(spacing: 0) {
                    if shell.grouping == .plan { PlanChanges(model: model, onBoard: true) }
                    // The Stale list is all items that stopped moving, so its board keeps them.
                    WorkBoard(model: model, groups: groups.filter { $0.isOnBoard(shell.grouping) || shell.staleOnly })
                }
                .transition(.pageEnter)
            } else {
                VStack(spacing: 0) {
                    // Never a zero that means "unknown": the page says the read failed and offers it again.
                    if shell.grouping == .changes, let why = model.workSinceFailure {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Ink.bad)
                            Text("Couldn’t read what moved since you looked").foregroundStyle(Ink.label)
                            Spacer(minLength: 8)
                            Button("Try Again") { model.readAgain() }.buttonStyle(.secondary)
                        }
                        .font(TextStyle.callout)
                        .padding(.horizontal, 22)
                        .padding(.vertical, 8)
                        .help(why)
                    }
                    if shell.grouping == .plan {
                        PlanChanges(model: model, onBoard: false)
                        WorkList(model: model, groups: groups) { PlanIssues(model: model) }
                    } else {
                        WorkList(model: model, groups: groups)
                    }
                }
                .transition(.pageEnter)
            }
        }
        .motion(Motion.page, value: "\(shell.layout)|\(shell.grouping)|\(shell.spaceKey ?? "")")
    }

    private func subtitle(_ groups: [WorkGroup]) -> String {
        let count = groups.reduce(0) { $0 + $1.items.count }
        // Filtered to nothing: how many it looked through, so an empty page never reads as no work.
        if count == 0, shell.grouping != .finished, shell.hasFilters || shell.space != nil {
            return "0 of \(model.boardItems.filter { !$0.isDone }.count) match"
        }
        if shell.staleOnly, shell.grouping != .shared, shell.grouping != .finished {
            return "\(plural(count, "stale item")): started, no agent on it, nothing moved for a week"
        }
        switch shell.grouping {
        case .finished: return plural(count, "finished item")
        case .shared:
            if case .failing = model.hub { return "Hub not reachable, showing the last copy" }
            return "\(count) shared"
        case .status:
            // Each number is one place the page shows: the moving groups (the board's columns), then the two the board
            // leaves to the list.
            let planned = groups.first { $0.id == WorkGroup.notStarted }?.items.count ?? 0
            let still = groups.first { $0.id == Place.notMoving.rawValue }?.items.count ?? 0
            return ["\(count - planned - still) in flight", still > 0 ? "\(still) not moving" : nil, "\(planned) planned"]
                .compactMap { $0 }.joined(separator: " · ")
        case .changes:
            if model.workSinceFailure != nil { return "Can’t read what moved" }
            // Mark All Seen's own rule: a filter that hides what moved says 0, never that nothing moved.
            if model.nothingMovedSinceLook { return "Nothing moved since \(Clock.when(shell.lookedAt))" }
            let moved = groups.first { $0.id == WorkGroup.moved }?.items.count ?? 0
            return "\(moved) moved since you looked"
        case .plan: return "\(count) open"
        }
    }
}

/// Work's bar: list or board, the Group menu, and New Item on the shared items.
private struct WorkTools: View {
    let model: TodayModel

    var body: some View {
        @Bindable var shell = model.shell
        HStack(spacing: 8) {
            // Since You Looked is a list to work down, so it has no board.
            if shell.grouping == .changes {
                Button("Mark All Seen") { model.markWorkSeen() }
                    .buttonStyle(.secondary)
                    .help("Everything moved so far counts as seen")
                    .off(model.workSinceFailure.map { _ in "loom couldn’t say what moved" }
                        ?? (model.nothingMovedSinceLook ? "Nothing has moved since you looked" : nil))
            } else {
                Segments(selection: $shell.layout, options: WorkLayout.allCases.map { ($0, $0.title) })
                    .help("List or board (⇧⌘L)")
            }
            GroupMenu(model: model)
            // Without a hub there is nothing to share to, and the page says how to link one.
            if shell.grouping == .shared && model.canShare {
                Button("New Item", systemImage: "plus") { model.create = true }
                    .buttonStyle(.secondary)
                    .help("New shared item (⇧⌘N)")
            } else if shell.grouping != .shared {
                Button("New Item", systemImage: "plus") { model.createLocal = true }
                    .buttonStyle(.secondary)
                    .help("New item for your agents (⌘N)")
            }
        }
    }
}

/// One group of Work: a status, a plan lane, or all of them.
struct WorkGroup: Identifiable {
    let id: String
    let title: String
    let items: [BoardItem]
    /// The status it shows, on the Status grouping.
    var place: Place?
    /// The plan lane it is, where a drop plans the item.
    var lane: Lane?
    /// A status group folds shut with a click; a plan lane stays open to take drops.
    var folds = false
    /// What loom says moved on each item, or why it is stuck, by item.
    var notes: [String: WorkSince.Note] = [:]
    /// Its items are finished: each line says when it finished, and the board leaves the group to the list.
    var isFinished = false

    /// The open items no one has started: on the Status grouping they close the list, so it counts what Plan counts.
    static let notStarted = "not_started"
    /// On Since You Looked, the open items that did not move: folded at the end, so it counts what Plan counts.
    static let unchanged = "unchanged"
    /// On the shared items, the team's finished ones, folded below the lanes.
    static let sharedDone = "shared.done"
    static let moved = "moved"

    /// On Since You Looked, the stuck items for one reason: folded to one line with its count.
    static func stuck(_ reason: WorkSince.Reason) -> String { "\(stuckPrefix)\(reason.rawValue)" }
    static let stuckPrefix = "stuck."

    /// Whether the board shows it as a column: the list keeps finished items (unless finished is the grouping), what is
    /// not moving and what no one started.
    func isOnBoard(_ grouping: Shell.Grouping) -> Bool {
        (!isFinished || grouping == .finished) && ![Place.notMoving.rawValue, Self.notStarted].contains(id)
    }
}

/// What he looks for when he comes back to Work: what moved after he last looked, what is stuck by reason, and the rest
/// out of the way; an item that asks him carries its chip wherever it sits. loom says what moved, in what order, and
/// what is stuck (`work.since`); each open item goes to the first group that holds, a finished one to none. The rest
/// are by how long they have been where they are.
struct SinceYouLooked {
    private(set) var moved: [BoardItem] = [], rest: [BoardItem] = []
    private(set) var stuck: [WorkSince.Reason: [BoardItem]] = [:]

    /// The report to show: only one read from the owner's current look by a read that worked. Under a failure, before
    /// the first read, and between Mark All Seen and the next read, none: then only the open work.
    static func current(_ report: WorkSince?, failure: String?, lookedAt: Date) -> WorkSince? {
        guard failure == nil, let report, report.reads(from: lookedAt) else { return nil }
        return report
    }

    init(_ items: [BoardItem], report: WorkSince?) {
        let order = Dictionary(report?.moved.enumerated().map { ($1.id, $0) } ?? [], uniquingKeysWith: min)
        let reasons = Dictionary(report?.stuck.map { ($0.id, $0.reason) } ?? [], uniquingKeysWith: { first, _ in first })
        for item in items where !item.isDone {
            if order[item.id] != nil { moved.append(item) }
            else if let reason = reasons[item.id] { stuck[reason, default: []].append(item) }
            else { rest.append(item) }
        }
        let newest: (BoardItem, BoardItem) -> Bool = { ($0.since ?? .distantPast) > ($1.since ?? .distantPast) }
        rest.sort(by: newest)
        for reason in stuck.keys { stuck[reason]?.sort(by: newest) }
        moved.sort { order[$0.id] ?? .max < order[$1.id] ?? .max }
    }
}

extension TodayModel {
    /// The Since You Looked report the page shows (`SinceYouLooked.current`).
    var sinceReport: WorkSince? {
        SinceYouLooked.current(sinceLooked, failure: workSinceFailure, lookedAt: shell.lookedAt)
    }

    /// Whether nothing moved since the owner's look, by the report the page shows: one rule for the subtitle and Mark
    /// All Seen, whatever the filters hide.
    var nothingMovedSinceLook: Bool { sinceReport?.moved.isEmpty ?? true }

    /// Everything moved so far counts as seen; loom is asked again what moved after now.
    func markWorkSeen() {
        shell.leftWork()
        readAgain()
    }

    /// Work's groups for its grouping, in the repo and filters picked.
    var workGroups: [WorkGroup] {
        let items = boardItems.filter(shell.matches)
        switch shell.grouping {
        case .status:
            let started = Place.allCases.map { place in
                WorkGroup(id: place.rawValue, title: place.title,
                          items: items.filter { $0.place == place }.sorted { ($0.since ?? .distantPast) > ($1.since ?? .distantPast) },
                          place: place, folds: true)
            }
            let waiting = items.filter { $0.place == nil && !$0.isDone }.sorted { ($0.rank, $0.id) < ($1.rank, $1.id) }
            return started + [WorkGroup(id: WorkGroup.notStarted, title: "Not started", items: waiting, folds: true)]
        case .changes:
            let report = sinceReport
            let split = SinceYouLooked(items, report: report)
            let notes = report?.notes ?? [:]
            let stuck = WorkSince.Reason.allCases.compactMap { reason in
                split.stuck[reason].map {
                    WorkGroup(id: WorkGroup.stuck(reason), title: reason.title, items: $0, place: .notMoving, folds: true, notes: notes)
                }
            }
            let moved = WorkGroup(id: WorkGroup.moved, title: "Moved since you looked", items: split.moved, folds: true, notes: notes)
            let unchanged = WorkGroup(id: WorkGroup.unchanged, title: report == nil ? "Open work" : "No change", items: split.rest, folds: true)
            return [moved] + stuck + [unchanged]
        case .plan, .shared:
            // A lane holds what is still to do; the team's finished items fold away at the end, out of the plan.
            let lanes = Lane.allCases.map { lane in
                WorkGroup(id: lane.rawValue, title: lane.title, items: self.items(in: lane).filter { !$0.isDone }, lane: lane)
            }
            guard shell.grouping == .shared else { return lanes }
            let done = items.filter(\.isDone).sorted { ($0.finishedAt ?? .distantPast) > ($1.finishedAt ?? .distantPast) }
            return lanes + [WorkGroup(id: WorkGroup.sharedDone, title: "Finished", items: done, folds: true, isFinished: true)]
        case .finished:
            // Only what finished, each once, newest first, under the day it finished: while the finished list loads,
            // the open one never shows here.
            var seen = Set<String>()
            let done = items.filter { $0.isDone && seen.insert($0.id).inserted }
                .sorted { ($0.finishedAt ?? $0.since ?? .distantPast) > ($1.finishedAt ?? $1.since ?? .distantPast) }
            var days: [(name: String, items: [BoardItem])] = []
            for item in done {
                let day = FinishedDay.name(item.finishedAt ?? item.since, now: .now, calendar: .current)
                if days.last?.name == day { days[days.count - 1].items.append(item) } else { days.append((day, [item])) }
            }
            return days.map { WorkGroup(id: $0.name, title: $0.name, items: $0.items, folds: true, isFinished: true) }
        }
    }
}

extension BoardItem {
    /// When it reached its stage.
    var since: Date? { stageSince }
}

/// What Work says when there is nothing to show: what goes here, and the one thing to do.
private struct WorkEmpty: View {
    let model: TodayModel

    var body: some View {
        switch model.shell.grouping {
        case .shared:
            switch model.hub {
            case .notLinked:
                EmptyState(symbol: "person.2", title: "No hub linked",
                           detail: "A hub holds the items you share with your team. To link this Mac, run “loom link join” with your hub’s address in Terminal.")
            case .failing(let why):
                ErrorState(title: "Can’t reach the hub", reason: why) {
                    await model.loadTeammates()
                    await model.reloadShared()
                }
            case .checking, .connected:
                EmptyState(symbol: "person.2", title: model.shell.showsArchived ? "Nothing archived" : "Nothing shared yet",
                           detail: model.shell.showsArchived ? nil : "Items the team plans together show here.") {
                    if !model.shell.showsArchived {
                        Button("New Shared Item") { model.create = true }.buttonStyle(.secondary)
                    }
                }
            }
        case .finished:
            EmptyState(symbol: "checkmark.circle", title: "Nothing finished yet",
                       detail: "Items show here once their release reaches prod.")
        default:
            if model.snapshot == nil, model.error == nil {
                LoadingMark()
            } else if let error = model.error, model.snapshot == nil {
                ErrorState(title: "Can’t read the work", reason: error) { await model.refresh() }
            } else if model.shell.hasFilters || model.shell.space != nil {
                EmptyState(symbol: "line.3.horizontal.decrease", title: "Nothing matches", detail: model.shell.nothingMatches) {
                    Button("Clear Filters") {
                        model.shell.clearFilters()
                        model.shell.spaceKey = nil
                    }
                    .buttonStyle(.secondary)
                }
            } else {
                EmptyState(symbol: "text.alignleft", title: "No work open", detail: "Items your agents work on show here.")
            }
        }
    }
}

extension TodayModel {
    /// Whether an item can be shared: every hub state but not having one.
    var canShare: Bool { hub != .notLinked }
}
