import AppKit
import SwiftUI

/// Work: every open item, by where it sits (needs you, being worked on, in review, ready to ship, not moving), as a
/// list or as columns. The Group menu turns it to the plan (Now, Next, Later), where dragging plans an item, to the
/// team's shared items, or to what finished.
struct WorkView: View {
    let model: TodayModel

    private var shell: Shell { model.shell }

    var body: some View {
        PageFrame(title: "Work", subtitle: subtitle) {
            WorkTools(model: model)
        } content: {
            content
        }
        .onChange(of: shell.grouping, initial: true) { _, grouping in
            model.showAgents(grouping == .finished ? .done : .active)
        }
    }

    @ViewBuilder
    private var content: some View {
        ZStack {
            if groups.allSatisfy(\.items.isEmpty) {
                WorkEmpty(model: model)
            } else if shell.layout == .board {
                WorkBoard(model: model, groups: groups.filter { $0.place != .notMoving }).transition(.pageEnter)
            } else {
                WorkList(model: model, groups: groups).transition(.pageEnter)
            }
        }
        .motion(Motion.page, value: "\(shell.layout)|\(shell.grouping)|\(shell.spaceKey ?? "")")
    }

    private var groups: [WorkGroup] { model.workGroups }

    private var subtitle: String {
        let count = groups.reduce(0) { $0 + $1.items.count }
        switch shell.grouping {
        case .finished: return plural(count, "finished item")
        case .shared:
            if case .failing = model.hub { return "Hub not reachable, showing the last copy" }
            return "\(count) shared"
        default: return "\(count) open"
        }
    }
}

/// Work's bar: list or board, the Group menu, and New Item on the shared items.
private struct WorkTools: View {
    let model: TodayModel

    var body: some View {
        @Bindable var shell = model.shell
        HStack(spacing: 8) {
            Segments(selection: $shell.layout, options: WorkLayout.allCases.map { ($0, $0.title) })
                .help("List or board (⇧⌘L)")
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
}

extension TodayModel {
    /// Work's groups for its grouping, in the repo and filters picked.
    var workGroups: [WorkGroup] {
        let items = boardItems.filter(shell.matches)
        switch shell.grouping {
        case .status:
            return Place.allCases.map { place in
                WorkGroup(id: place.rawValue, title: place.title,
                          items: items.filter { $0.place == place }.sorted { ($0.since ?? .distantPast) > ($1.since ?? .distantPast) },
                          place: place)
            }
        case .plan, .shared:
            return Lane.allCases.map { lane in
                WorkGroup(id: lane.rawValue, title: lane.title, items: self.items(in: lane).filter { !$0.isDone || shell.grouping == .shared }, lane: lane)
            }
        case .finished:
            return [WorkGroup(id: "finished", title: "Finished", items: items)]
        }
    }
}

extension BoardItem {
    /// When it reached its stage.
    var since: Date? { stageSince }
}

/// Group: Status, Now/Next/Later, Shared with the Team or Finished; the repo; and, for shared items, who, which label
/// and which module.
private struct GroupMenu: View {
    let model: TodayModel

    var body: some View {
        @Bindable var shell = model.shell
        BarMenu(title: shell.space?.name ?? "All repos",
                symbol: shell.hasFilters ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease",
                help: "Group by status, plan, shared items or finished; pick a repo") {
            Picker("Group", selection: $shell.grouping) {
                ForEach(Shell.Grouping.allCases) { grouping in
                    Text(grouping.title).tag(grouping)
                }
            }
            .pickerStyle(.inline)
            if !shell.spaces.isEmpty {
                Picker("Repo", selection: $shell.spaceKey) {
                    Text("All Repos").tag(String?.none)
                    ForEach(shell.spaces) { space in Text(space.name).tag(Optional(space.key)) }
                }
                .pickerStyle(.inline)
            }
            if shell.grouping == .shared { SharedFilters(model: model) }
            if shell.hasFilters {
                Divider()
                Button("Clear Filters") { shell.clearFilters() }
            }
        }
    }
}

/// Who, which label, which module, and archived: the shared items' filters.
private struct SharedFilters: View {
    let model: TodayModel

    var body: some View {
        @Bindable var shell = model.shell
        Divider()
        Menu("Assignee") {
            Toggle("No one", isOn: member(\.assigneeFilter, ""))
            ForEach(model.allAssignees, id: \.self) { Toggle(model.person($0), isOn: member(\.assigneeFilter, $0)) }
        }
        if !model.allLabels.isEmpty {
            Menu("Label") {
                ForEach(model.allLabels, id: \.self) { Toggle($0, isOn: member(\.labelFilter, $0)) }
            }
        }
        if !model.modules.isEmpty {
            Picker("Module", selection: $shell.moduleFilter) {
                Text("Any").tag(String?.none)
                ForEach(model.modules) { Text($0.short).tag(Optional($0.id)) }
            }
        }
        Toggle("Archived Only", isOn: $shell.showsArchived)
    }

    private func member(_ keyPath: ReferenceWritableKeyPath<Shell, Set<String>>, _ value: String) -> Binding<Bool> {
        let shell = model.shell
        return Binding(
            get: { shell[keyPath: keyPath].contains(value) },
            set: { isOn in
                if isOn { shell[keyPath: keyPath].insert(value) } else { shell[keyPath: keyPath].remove(value) }
            }
        )
    }
}

/// The list: one line per item in groups whose heads stay at the top while their group scrolls, and fold with a
/// click. A click opens the item beside the list; a double-click opens it in its own window instead. Up and down move
/// the open item, Return opens it in its own window, Esc closes the panel.
private struct WorkList: View {
    let model: TodayModel
    let groups: [WorkGroup]
    @FocusState private var focused: Bool

    private var shown: [WorkGroup] { groups.filter { !$0.items.isEmpty || $0.lane != nil } }

    var body: some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0, pinnedViews: .sectionHeaders) {
                    ForEach(shown) { group in
                        Section {
                            if isOpen(group) {
                                ForEach(group.items) { item in
                                    // Rows leave quickly, so the group below never slides under them while they fade.
                                    WorkLine(model: model, item: item, group: group).id(item.selection)
                                        .transition(.asymmetric(insertion: .opacity, removal: .opacity.animation(Motion.leave)))
                                }
                                if group.items.isEmpty {
                                    Text(model.shell.hasFilters ? "No matching items" : "Nothing planned. Drag an item here.")
                                        .foregroundStyle(Ink.tertiary)
                                        .padding(.horizontal, 12)
                                        .frame(height: 38)
                                        .dropDestination(for: String.self) { ids, _ in model.drop(ids, on: group, before: nil) }
                                }
                            }
                        } header: {
                            head(group)
                        }
                        Color.clear.frame(height: 10)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.top, 12)
                .padding(.bottom, 60)
                .frame(maxWidth: 1080)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, 12)
            }
            .pageScroll()
            .focusable()
            .focusEffectDisabled()
            .focused($focused)
            .onKeyPress(.downArrow) { move(1, reader) }
            .onKeyPress(.upArrow) { move(-1, reader) }
            .onKeyPress(.return) {
                guard let selection = model.selection else { return .ignored }
                model.openWindow(selection)
                return .handled
            }
            .onKeyPress(.escape) {
                guard model.selection != nil else { return .ignored }
                model.select(nil)
                return .handled
            }
            .onAppear { focused = true }
        }
    }

    private func head(_ group: WorkGroup) -> some View {
        Group {
            if group.place != nil {
                FoldHead(title: group.title, count: group.items.count, isOpen: isOpen(group)) {
                    guard let place = group.place else { return }
                    withMotion(Motion.fold) {
                        if model.shell.folded.contains(place) { model.shell.folded.remove(place) } else { model.shell.folded.insert(place) }
                    }
                }
            } else {
                HStack(spacing: 8) {
                    Text(group.title).foregroundStyle(Ink.secondary)
                    Text("\(group.items.count)").fontWeight(.regular).foregroundStyle(Ink.tertiary).monospacedDigit()
                    Spacer(minLength: 0)
                }
                .font(.system(size: 13, weight: .medium))
                .padding(.horizontal, 12)
                .frame(height: 36)
                .accessibilityAddTraits(.isHeader)
            }
        }
        .background(Ink.window)
        .dropDestination(for: String.self) { ids, _ in model.drop(ids, on: group, before: nil) }
    }

    private func isOpen(_ group: WorkGroup) -> Bool {
        group.place.map { !model.shell.folded.contains($0) } ?? true
    }

    /// Moves the open item up or down the visible lines; with none open, opens the first.
    private func move(_ step: Int, _ reader: ScrollViewProxy) -> KeyPress.Result {
        let lines = shown.filter(isOpen).flatMap(\.items).map(\.selection)
        guard !lines.isEmpty else { return .ignored }
        let index = model.selection.flatMap(lines.firstIndex) ?? (step > 0 ? -1 : lines.count)
        let next = lines[min(max(index + step, 0), lines.count - 1)]
        model.select(next)
        reader.scrollTo(next)
        return .handled
    }
}

/// A list line that opens its item, takes drags, and on the plan takes drops before it.
private struct WorkLine: View {
    let model: TodayModel
    let item: BoardItem
    let group: WorkGroup

    var body: some View {
        Button(action: open) {
            WorkRow(model: model, item: item)
                .padding(.horizontal, 12)
                .frame(height: 38)
                .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: model.selection == item.selection))
        .contextMenu { ItemMenu(model: model, item: item) }
        .draggable(item.id) { DragCard(title: item.short) }
        .dropDestination(for: String.self) { ids, _ in model.drop(ids, on: group, before: item.id) }
    }

    private func open() {
        if NSApp.currentEvent?.clickCount == 2 {
            model.select(nil)
            model.openWindow(item.selection)
        } else {
            model.select(model.selection == item.selection ? nil : item.selection)
        }
    }
}

/// What travels under the pointer while an item is dragged: its name on a raised card.
private struct DragCard: View {
    let title: String

    var body: some View {
        Text(title)
            .font(TextStyle.body)
            .foregroundStyle(Ink.label)
            .lineLimit(2)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(width: 240, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Ink.card).shadow(color: .black.opacity(0.18), radius: 10, y: 5))
    }
}

extension TodayModel {
    /// A drop on a plan lane plans the item there, before the line it fell on. Other groups take no drops.
    func drop(_ ids: [String], on group: WorkGroup, before target: String?) -> Bool {
        guard let lane = group.lane, let id = ids.first, id != target, let item = boardItems.first(where: { $0.id == id }) else { return false }
        Task { await move(item, to: lane, before: target) }
        return true
    }
}

/// One item on a line: its status, its short name, its PR or what it waits for, its repo and how long it has been
/// where it is.
struct WorkRow: View {
    let model: TodayModel
    let item: BoardItem
    var finished = false
    @State private var width: CGFloat = 800

    /// Below 640 pt a line keeps its mark, name and fact; the repo and the age give their room to the name.
    private var compact: Bool { width < 640 }

    var body: some View {
        HStack(spacing: 11) {
            StatusMark(place: finished ? .readyToShip : item.place, stage: item.stage, ended: item.ended)
            if model.shell.renaming == item.selection {
                TitleField(title: item.title, font: .body) { title in
                    if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
                }
            } else {
                Text(item.short).foregroundStyle(Ink.label).lineLimit(1).truncationMode(.tail)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            ItemFact(item: item)
            if !finished && !compact {
                Text(model.repoNames[item.repo ?? ""] ?? item.repo ?? "")
                    .font(.system(size: 12)).foregroundStyle(Ink.tertiary).lineLimit(1)
                    .frame(width: 96, alignment: .trailing)
                    .help(item.repo ?? "No repo")
            }
            if !compact {
                Text(item.since.map(age) ?? "")
                    .font(.system(size: 12)).foregroundStyle(Ink.tertiary).monospacedDigit()
                    .frame(width: 38, alignment: .trailing)
                    .help(item.since.map { "In this step since \($0.formatted(date: .abbreviated, time: .shortened))" } ?? "")
            }
        }
        .font(.system(size: 13))
        .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { width = $0 ? 600 : 800 }
        .help(item.title)
        .accessibilityElement(children: .combine)
    }
}

/// What a line says after the name: what it waits for, else its PR and whether its checks failed.
private struct ItemFact: View {
    let item: BoardItem

    var body: some View {
        Group {
            if item.ask != nil {
                Text("Waits on you").foregroundStyle(Ink.ask).help(item.askName ?? "It waits on your answer")
            } else if let pr = item.pr {
                Text(pr.ci == "failure" && pr.state == "open" ? "#\(String(pr.number)) checks failed" : "#\(String(pr.number))")
                    .foregroundStyle(pr.ci == "failure" && pr.state == "open" ? Ink.bad : Ink.tertiary)
                    .help("Pull request #\(pr.number), \(pr.words)")
            }
        }
        .font(.system(size: 12))
        .lineLimit(1)
        .fixedSize()
    }
}

/// How long ago, in one short word: "7h", "1d", "37d".
func age(_ date: Date) -> String {
    let minutes = max(0, Int(Date().timeIntervalSince(date) / 60))
    switch minutes {
    case ..<60: return "\(minutes)m"
    case ..<1440: return "\(minutes / 60)h"
    default: return "\(minutes / 1440)d"
    }
}

/// Where an item sits, as a small ring: needs you, half full while it is worked on, three quarters in review, a
/// check once ready to ship, dashed while nothing moves.
struct StatusMark: View {
    let place: Place?
    var stage = "planned"
    var ended: String?

    var body: some View {
        ZStack {
            switch place {
            case .needsYou?:
                Image(systemName: "exclamationmark.circle").foregroundStyle(Ink.ask)
            case .workedOn?:
                ring(Ink.working).overlay(Pie(start: -90, end: 90).fill(Ink.working).padding(3.5))
            case .inReview?:
                ring(Ink.merged).overlay(Pie(start: 0, end: 270).fill(Ink.merged).padding(3.5))
            case .readyToShip?:
                Image(systemName: "checkmark.circle").foregroundStyle(Ink.ok)
            case .notMoving?:
                Circle().strokeBorder(Ink.tertiary, style: StrokeStyle(lineWidth: 1.3, dash: [2.2, 2.2])).padding(1.5)
            case nil:
                if ended != nil || stage == "in_prod" {
                    Image(systemName: "checkmark.circle").foregroundStyle(Ink.tertiary)
                } else {
                    Circle().strokeBorder(Ink.tertiary, lineWidth: 1.3).padding(1.5)
                }
            }
        }
        .font(.system(size: 14))
        .frame(width: 16, height: 16)
        .accessibilityLabel(place?.title ?? StageTrack.name(stage))
    }

    private func ring(_ color: Color) -> some View {
        Circle().strokeBorder(color, lineWidth: 1.3).padding(1.5)
    }
}

/// A slice of a circle, clockwise from `start` to `end` degrees, 0 at three o'clock.
private struct Pie: Shape {
    let start: Double
    let end: Double

    func path(in rect: CGRect) -> Path {
        var path = Path()
        let center = CGPoint(x: rect.midX, y: rect.midY)
        path.move(to: center)
        path.addArc(center: center, radius: min(rect.width, rect.height) / 2, startAngle: .degrees(start), endAngle: .degrees(end), clockwise: false)
        path.closeSubpath()
        return path
    }
}

/// The same groups as columns of cards; Not moving stays on the list. A column shows six and unfolds the rest in
/// place. On the plan, a card dropped on a column or before another card is planned there, and the column under the
/// pointer lights up.
private struct WorkBoard: View {
    let model: TodayModel
    let groups: [WorkGroup]
    @State private var width: CGFloat = 0
    @State private var opened: Set<String> = []

    private static let minimum: CGFloat = 210
    private static let gap: CGFloat = 18

    var body: some View {
        let shown = groups.filter { !$0.items.isEmpty || $0.lane != nil }
        let room = (width - 44 - Self.gap * CGFloat(max(shown.count - 1, 0))) / CGFloat(max(shown.count, 1))
        let column = max(Self.minimum, room)
        ScrollView(room < Self.minimum ? [.horizontal, .vertical] : .vertical) {
            // A row of stacks, not a lazy grid: a lazy grid gives each cell the height it guessed, which cut titles
            // that had room for another line.
            HStack(alignment: .top, spacing: Self.gap) {
                ForEach(shown) { group in
                    BoardColumn(model: model, group: group, isOpen: opened.contains(group.id)) {
                        withMotion(Motion.fold) { _ = opened.insert(group.id) }
                    }
                    .frame(width: column)
                }
            }
            .padding(.horizontal, 22)
            .padding(.top, 12)
            .padding(.bottom, 40)
        }
        .pageScroll()
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }
}

private struct BoardColumn: View {
    let model: TodayModel
    let group: WorkGroup
    let isOpen: Bool
    let open: () -> Void
    @State private var isTargeted = false

    private static let shown = 6

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 8) {
                if let place = group.place { StatusMark(place: place) }
                Text(group.title).fontWeight(.medium).foregroundStyle(Ink.secondary)
                Text("\(group.items.count)").foregroundStyle(Ink.tertiary).monospacedDigit()
            }
            .frame(height: 34)
            .padding(.horizontal, 4)
            .accessibilityAddTraits(.isHeader)
            ForEach(isOpen ? group.items : Array(group.items.prefix(Self.shown))) { item in
                WorkCard(model: model, item: item)
                    .dropDestination(for: String.self) { ids, _ in model.drop(ids, on: group, before: item.id) }
                    .transition(.opacity)
            }
            if !isOpen && group.items.count > Self.shown {
                Button("Show \(group.items.count - Self.shown) More", action: open)
                    .buttonStyle(.quietLink)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 4)
            }
            if group.items.isEmpty {
                Text(model.shell.hasFilters ? "No matching items" : "Drag an item here to plan it")
                    .foregroundStyle(Ink.tertiary)
                    .frame(maxWidth: .infinity, minHeight: 60)
            }
        }
        .padding(4)
        .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(isTargeted ? Ink.hover : .clear))
        .motion(Motion.hover, value: isTargeted)
        .dropDestination(for: String.self) { ids, _ in model.drop(ids, on: group, before: nil) } isTargeted: { isTargeted = group.lane != nil && $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(group.title), \(group.items.count)")
    }
}

/// A card: the short name on two lines, then what it waits for or its PR, and how long it has been where it is. The
/// same parts in the same places on every card.
private struct WorkCard: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: 6) {
                Text(item.short)
                    .foregroundStyle(Ink.label)
                    .lineLimit(2, reservesSpace: true)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 8) {
                    if item.ask != nil || item.pr != nil {
                        ItemFact(item: item)
                    } else {
                        Text(model.repoNames[item.repo ?? ""] ?? item.repo ?? "").foregroundStyle(Ink.tertiary).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    Text(item.since.map(age) ?? "").foregroundStyle(Ink.tertiary).monospacedDigit()
                }
                .font(.system(size: 12))
            }
        }
        .buttonStyle(.card(selected: model.selection == item.selection))
        .help(item.title)
        .draggable(item.id) { DragCard(title: item.short) }
        .contextMenu { ItemMenu(model: model, item: item) }
    }

    /// A click opens the item beside the board, or closes it when it is open; the second click of a double-click
    /// opens it in its own window instead, so only one of the two shows.
    private func open() {
        if NSApp.currentEvent?.clickCount == 2 {
            model.select(nil)
            model.openWindow(item.selection)
        } else {
            model.select(model.selection == item.selection ? nil : item.selection)
        }
    }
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
                EmptyState(symbol: "line.3.horizontal.decrease", title: "Nothing matches",
                           detail: "No open item in \(model.shell.space?.name ?? "this repo") matches the filters.") {
                    Button("Show All Repos") {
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
