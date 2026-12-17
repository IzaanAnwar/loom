import AppKit
import SwiftUI

/// Work: every open item, by where it sits (needs you, being worked on, in review, ready to ship, not moving), as a
/// list or as columns. The Group menu turns it to the plan (Now, Next, Later), where dragging plans an item, to the
/// team's shared items, or to what finished.
struct WorkView: View {
    let model: TodayModel

    private var shell: Shell { model.shell }

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .navigationTitle("Work")
            .navigationSubtitle(subtitle)
            .toolbar { WorkTools(model: model) }
            .onChange(of: shell.grouping, initial: true) { _, grouping in
                model.showAgents(grouping == .finished ? .done : .active)
            }
    }

    @ViewBuilder
    private var content: some View {
        Group {
            if groups.allSatisfy(\.items.isEmpty) {
                WorkEmpty(model: model)
            } else if shell.layout == .board {
                WorkBoard(model: model, groups: groups.filter { $0.place != .notMoving })
            } else {
                WorkList(model: model, groups: groups)
            }
        }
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

/// Work's toolbar: list or board, the Group menu, and New Item on the shared items.
private struct WorkTools: ToolbarContent {
    let model: TodayModel

    var body: some ToolbarContent {
        @Bindable var shell = model.shell
        ToolbarItemGroup {
            Segments(selection: $shell.layout, options: WorkLayout.allCases.map { ($0, $0.title) })
                .help("List or board (⇧⌘L)")
            GroupMenu(model: model)
            if shell.grouping == .shared {
                Button("New Item", systemImage: "plus") { model.create = true }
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
        Menu {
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
        } label: {
            Label(shell.space?.name ?? "All repos", systemImage: shell.hasFilters ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease")
                .labelStyle(.titleAndIcon)
        }
        .menuIndicator(.hidden)
        .help("Group by status, plan, shared items or finished; pick a repo")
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

/// The list: one line per item in groups that fold. A click opens the item beside it; a double-click or Return opens
/// it in its own window instead. Up and down move through it.
private struct WorkList: View {
    let model: TodayModel
    let groups: [WorkGroup]

    var body: some View {
        List(selection: Binding(get: { model.selection }, set: { model.select($0) })) {
            ForEach(groups.filter { !$0.items.isEmpty || $0.lane != nil }) { group in
                // The heading is a line of its own, not a section header: the list draws a rule under headers.
                GroupHead(group: group, isOpen: expanded(group))
                    .frame(height: 36)
                    .listRowSeparator(.hidden)
                    .selectionDisabled()
                    .dropDestination(for: String.self) { ids, _ in _ = drop(ids, on: group, before: nil) }
                ForEach(expanded(group).wrappedValue ? group.items : []) { item in
                    WorkRow(model: model, item: item)
                        .tag(item.selection)
                        .listRowSeparator(.hidden)
                        .draggable(item.id)
                        .dropDestination(for: String.self) { ids, _ in _ = drop(ids, on: group, before: item.id) }
                }
                if group.items.isEmpty {
                    Text(model.shell.hasFilters ? "No matching items" : "Nothing planned. Drag an item here.")
                        .foregroundStyle(.tertiary)
                        .listRowSeparator(.hidden)
                        .selectionDisabled()
                }
            }
        }
        .listStyle(.inset)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 38)
        .contextMenu(forSelectionType: TodayModel.Selection.self) { picked in
            if let item = picked.first.flatMap(model.item) { ItemMenu(model: model, item: item) }
        } primaryAction: { picked in
            guard let selection = picked.first else { return }
            model.select(nil)
            model.openWindow(selection)
        }
    }

    private func expanded(_ group: WorkGroup) -> Binding<Bool> {
        let shell = model.shell
        return Binding(
            get: { group.place.map { !shell.folded.contains($0) } ?? true },
            set: { open in
                guard let place = group.place else { return }
                withAnimation(Motion.fold) { if open { shell.folded.remove(place) } else { shell.folded.insert(place) } }
            }
        )
    }

    /// A drop on a plan lane plans the item there, before the row it fell on.
    private func drop(_ ids: [String], on group: WorkGroup, before target: String?) -> Bool {
        guard let lane = group.lane, let id = ids.first, id != target, let item = model.boardItems.first(where: { $0.id == id }) else { return false }
        Task { await model.move(item, to: lane, before: target) }
        return true
    }
}

/// A group's title and count; a status group folds with a click on it.
private struct GroupHead: View {
    let group: WorkGroup
    @Binding var isOpen: Bool

    var body: some View {
        Button { isOpen.toggle() } label: {
            HStack(spacing: 8) {
                if group.place != nil {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                        .foregroundStyle(.tertiary)
                }
                Text(group.title).foregroundStyle(.secondary)
                Text("\(group.items.count)").foregroundStyle(.tertiary).monospacedDigit()
            }
            .font(.system(size: 13, weight: .medium))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(group.place == nil)
        .accessibilityLabel("\(group.title), \(group.items.count)")
        .accessibilityValue(isOpen ? "open" : "folded")
    }
}

/// One item on a line: its status, its short name, its PR or what it waits for, its repo and how long it has been
/// where it is.
struct WorkRow: View {
    let model: TodayModel
    let item: BoardItem
    var finished = false

    var body: some View {
        HStack(spacing: 11) {
            StatusMark(place: finished ? .readyToShip : item.place, stage: item.stage, ended: item.ended)
            if model.shell.renaming == item.selection {
                TitleField(title: item.title, font: .body) { title in
                    if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
                }
            } else {
                Text(item.short).fadesOut()
            }
            ItemFact(item: item)
            Text(model.repoNames[item.repo ?? ""] ?? item.repo ?? "")
                .foregroundStyle(.secondary).lineLimit(1)
                .frame(width: 96, alignment: .trailing)
                .help(item.repo ?? "No repo")
            Text(item.since.map(age) ?? "")
                .foregroundStyle(.secondary).monospacedDigit()
                .frame(width: 38, alignment: .trailing)
                .help(item.since.map { "In this step since \($0.formatted(date: .abbreviated, time: .shortened))" } ?? "")
        }
        .font(.system(size: 13))
        .padding(.horizontal, 2)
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
                    .foregroundStyle(pr.ci == "failure" && pr.state == "open" ? Ink.bad : .secondary)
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

/// The same groups as columns of cards; Not moving stays on the list. A column shows six and folds the rest. On
/// the plan, a card dropped on a column or before another card is planned there.
private struct WorkBoard: View {
    let model: TodayModel
    let groups: [WorkGroup]
    @State private var width: CGFloat = 0
    @State private var opened: Set<String> = []

    private static let minimum: CGFloat = 210
    private static let gap: CGFloat = 18

    var body: some View {
        let shown = groups.filter { !$0.items.isEmpty || $0.lane != nil }
        let room = (width - 40 - Self.gap * CGFloat(max(shown.count - 1, 0))) / CGFloat(max(shown.count, 1))
        let column = max(Self.minimum, room)
        ScrollView(room < Self.minimum ? [.horizontal, .vertical] : .vertical) {
            // A row of stacks, not a lazy grid: a lazy grid gives each cell the height it guessed, which cut titles
            // that had room for another line.
            HStack(alignment: .top, spacing: Self.gap) {
                ForEach(shown) { group in
                    BoardColumn(model: model, group: group, isOpen: opened.contains(group.id)) { opened.insert(group.id) }
                        .frame(width: column)
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
        }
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
                Text(group.title).fontWeight(.medium).foregroundStyle(.secondary)
                Text("\(group.items.count)").foregroundStyle(.tertiary).monospacedDigit()
            }
            .frame(height: 34)
            .padding(.horizontal, 4)
            .accessibilityAddTraits(.isHeader)
            ForEach(isOpen ? group.items : Array(group.items.prefix(Self.shown))) { item in
                WorkCard(model: model, item: item)
                    .dropDestination(for: String.self) { ids, _ in _ = drop(ids, before: item.id) }
            }
            if !isOpen && group.items.count > Self.shown {
                Button("Show \(group.items.count - Self.shown) more", action: open)
                    .buttonStyle(.borderless)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
            }
            if group.items.isEmpty {
                Text(model.shell.hasFilters ? "No matching items" : "Drag an item here to plan it")
                    .foregroundStyle(.tertiary)
                    .frame(maxWidth: .infinity, minHeight: 60)
            }
        }
        .padding(4)
        .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(isTargeted ? Ink.accentFill : .clear))
        .dropDestination(for: String.self) { ids, _ in drop(ids, before: nil) } isTargeted: { isTargeted = group.lane != nil && $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(group.title), \(group.items.count)")
    }

    private func drop(_ ids: [String], before target: String?) -> Bool {
        guard let lane = group.lane, let id = ids.first, id != target, let item = model.boardItems.first(where: { $0.id == id }) else { return false }
        Task { await model.move(item, to: lane, before: target) }
        return true
    }
}

/// A card: the short name on two lines, then what it waits for or its PR, and how long it has been where it is.
private struct WorkCard: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: 6) {
                Text(item.short)
                    .lineLimit(2, reservesSpace: true)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 8) {
                    if item.ask != nil || item.pr != nil {
                        ItemFact(item: item)
                    } else {
                        Text(model.repoNames[item.repo ?? ""] ?? item.repo ?? "").foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    Text(item.since.map(age) ?? "").foregroundStyle(.secondary).monospacedDigit()
                }
                .font(.system(size: 12))
            }
        }
        .buttonStyle(CardPress(isSelected: model.selection == item.selection))
        .help(item.title)
        .draggable(item.id) { Text(item.short).padding(8).frame(width: 220, alignment: .leading).background(.background, in: .rect(cornerRadius: 9)) }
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

/// A card's surface: it sinks a little while pressed, lifts on hover, and is ringed while its item is open.
private struct CardPress: ButtonStyle {
    let isSelected: Bool
    @State private var isHovered = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
        configuration.label
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(shape.fill(Ink.card).shadow(color: .black.opacity(isHovered ? 0.13 : 0), radius: isHovered ? 5 : 0, y: isHovered ? 3 : 0))
            .overlay(shape.strokeBorder(isSelected ? Ink.accent : Ink.line, lineWidth: isSelected ? 1.5 : 1))
            .contentShape(shape)
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.985 : 1)
            .animation(Motion.press, value: configuration.isPressed)
            .animation(Motion.hover, value: isHovered)
            .onHover { isHovered = $0 }
    }
}

/// What Work says when a group has nothing in it.
private struct WorkEmpty: View {
    let model: TodayModel

    var body: some View {
        switch model.shell.grouping {
        case .shared:
            switch model.hub {
            case .notLinked:
                ContentUnavailableView("No hub linked", systemImage: "person.2", description: Text(
                    "A hub holds the items you share with your team. To link this Mac, run “loom link join” with your hub’s address in Terminal."
                ))
            case .failing(let why):
                ContentUnavailableView {
                    Label("Can’t reach the hub", systemImage: "wifi.exclamationmark")
                } description: {
                    Text(why)
                } actions: {
                    ActionButton("Try Again") {
                        await model.loadTeammates()
                        await model.reloadShared()
                    }
                }
            case .checking, .connected:
                ContentUnavailableView("Nothing shared yet", systemImage: "person.2", description: Text(
                    model.shell.showsArchived ? "Nothing is archived." : "Items the team plans together show here. Press + to add the first."
                ))
            }
        case .finished:
            ContentUnavailableView("Nothing finished yet", systemImage: "checkmark.circle")
        default:
            if model.snapshot == nil, model.error == nil {
                LoadingMark()
            } else {
                ContentUnavailableView("No work open", systemImage: "list.bullet", description: Text(
                    model.shell.hasFilters || model.shell.space != nil ? "Nothing matches the repo and filters picked." : "Items your agents work on show here."
                ))
            }
        }
    }
}

/// The app's timings: press 80 ms, hover 120 ms, a fold 260 ms, a page change 200 ms; none bounces.
enum Motion {
    static let press = Animation.easeOut(duration: 0.08)
    static let hover = Animation.easeOut(duration: 0.12)
    static let fold = Animation.timingCurve(0.2, 0, 0, 1, duration: 0.26)
    static let page = Animation.easeOut(duration: 0.2)
}

extension TodayModel {
    /// Whether an item can be shared: every hub state but not having one.
    var canShare: Bool { hub != .notLinked }
}
