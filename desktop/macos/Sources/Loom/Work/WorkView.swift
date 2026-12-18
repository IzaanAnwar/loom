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
        }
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
                WorkBoard(model: model, groups: groups.filter { ![Place.notMoving.rawValue, WorkGroup.notStarted].contains($0.id) })
                    .transition(.pageEnter)
            } else {
                WorkList(model: model, groups: groups).transition(.pageEnter)
            }
        }
        .motion(Motion.page, value: "\(shell.layout)|\(shell.grouping)|\(shell.spaceKey ?? "")")
    }

    private func subtitle(_ groups: [WorkGroup]) -> String {
        let count = groups.reduce(0) { $0 + $1.items.count }
        switch shell.grouping {
        case .finished: return plural(count, "finished item")
        case .shared:
            if case .failing = model.hub { return "Hub not reachable, showing the last copy" }
            return "\(count) shared"
        case .status:
            // What the page shows: the started groups, then the planned ones the board leaves out.
            let planned = groups.first { $0.id == WorkGroup.notStarted }?.items.count ?? 0
            return "\(count - planned) in flight · \(planned) planned"
        case .changes:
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
            } else {
                Segments(selection: $shell.layout, options: WorkLayout.allCases.map { ($0, $0.title) })
                    .help("List or board (⇧⌘L)")
            }
            GroupMenu(model: model)
            if shell.grouping == .shared {
                Button("New Item", systemImage: "plus") { model.create = true }
                    .buttonStyle(.secondary)
                    .help("New shared item (⌘N)")
                    .off(model.canShare ? nil : "Link this Mac to a hub to share items")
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
    var notes: [String: WorkSince.Line] = [:]

    /// The open items no one has started: on the Status grouping they close the list, so it counts what Plan counts.
    static let notStarted = "not_started"
    /// On Since You Looked, the open items that did not move: folded at the end, so it counts what Plan counts.
    static let unchanged = "unchanged"
    static let moved = "moved"
    static let stuck = "stuck"
}

/// What he looks for when he comes back to Work: what needs him, what moved after he last looked, what is stuck, and
/// the rest out of the way. loom says what moved and what is stuck (`work.since`); each open item goes to the first
/// group that holds, a finished one to none. Moves are newest first, the rest by how long they have been where they are.
struct SinceYouLooked {
    private(set) var needs: [BoardItem] = [], moved: [BoardItem] = [], stuck: [BoardItem] = [], rest: [BoardItem] = []

    init(_ items: [BoardItem], report: WorkSince?) {
        let moves = Dictionary(report?.moved.map { ($0.id, $0.at ?? "") } ?? [], uniquingKeysWith: max)
        let stuckIDs = Set(report?.stuck.map(\.id) ?? [])
        for item in items where !item.isDone {
            if item.place == .needsYou { needs.append(item) }
            else if moves[item.id] != nil { moved.append(item) }
            else if stuckIDs.contains(item.id) { stuck.append(item) }
            else { rest.append(item) }
        }
        let newest: (BoardItem, BoardItem) -> Bool = { ($0.since ?? .distantPast) > ($1.since ?? .distantPast) }
        needs.sort(by: newest); stuck.sort(by: newest); rest.sort(by: newest)
        moved.sort { (moves[$0.id] ?? "", $0.id) > (moves[$1.id] ?? "", $1.id) }
    }
}

extension TodayModel {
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
            let split = SinceYouLooked(items, report: workSince)
            let notes = workSince?.notes ?? [:]
            return [
                WorkGroup(id: Place.needsYou.rawValue, title: Place.needsYou.title, items: split.needs, place: .needsYou, folds: true),
                WorkGroup(id: WorkGroup.moved, title: "Moved since you looked", items: split.moved, folds: true, notes: notes),
                WorkGroup(id: WorkGroup.stuck, title: "Stuck", items: split.stuck, place: .notMoving, folds: true, notes: notes),
                WorkGroup(id: WorkGroup.unchanged, title: "No change", items: split.rest, folds: true),
            ]
        case .plan, .shared:
            return Lane.allCases.map { lane in
                WorkGroup(id: lane.rawValue, title: lane.title, items: self.items(in: lane).filter { !$0.isDone || shell.grouping == .shared }, lane: lane)
            }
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
            return days.map { WorkGroup(id: $0.name, title: $0.name, items: $0.items, folds: true) }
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
