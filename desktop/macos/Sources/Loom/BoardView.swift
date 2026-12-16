// Board, lanes, cards and filters adapted from OpenBoard's BoardView, TaskParts and ProjectView (MIT).
// See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

enum Board {
    static let laneWidth: CGFloat = 300
    static let minLaneWidth: CGFloat = 230
    static let laneSpacing: CGFloat = 12
    static let cardCorner: CGFloat = 8
    static let laneCorner: CGFloat = 12
    static let motion = Animation.spring(duration: 0.28, bounce: 0.12)
}

/// A board of plan lanes (now, next, later), or the same items as a list. Dragging a card reorders it or moves it
/// to another lane; that changes its plan only. Its stage comes from facts (PRs, CI, QA, releases).
struct BoardView: View {
    let model: TodayModel
    let kind: BoardItem.Kind
    @AppStorage(SettingKey.workLayout) private var layout: WorkLayout = .kanban
    @State private var viewportWidth: CGFloat = 0

    private var showsDone: Bool { kind == .agent && model.agentFilter == .done }

    private var laneWidth: CGFloat {
        let count = CGFloat(Lane.allCases.count)
        let room = viewportWidth - 32 - Board.laneSpacing * (count - 1)
        return (room / count).clamped(to: Board.minLaneWidth...Board.laneWidth)
    }

    var body: some View {
        VStack(spacing: 0) {
            BoardToolbar(model: model, kind: kind, layout: $layout)
            Divider()
            if kind == .shared, let error = model.sharedError {
                Label(error, systemImage: "wifi.exclamationmark")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .padding(10)
            }
            if model.boardItems.isEmpty {
                empty
            } else if showsDone {
                FinishedList(model: model)
            } else if layout == .list {
                BoardList(model: model, kind: kind)
            } else {
                ScrollView(.horizontal) {
                    HStack(alignment: .top, spacing: Board.laneSpacing) {
                        ForEach(Lane.allCases) { lane in
                            LaneColumn(model: model, lane: lane).frame(width: laneWidth)
                        }
                    }
                    .padding(16)
                    .frame(maxHeight: .infinity, alignment: .top)
                }
                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { viewportWidth = $0 }
                .contentShape(Rectangle())
                .onTapGesture { model.select(nil) }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .onExitCommand { model.select(nil) }
    }

    @ViewBuilder
    private var empty: some View {
        if kind == .shared {
            ContentUnavailableView {
                Label("No shared items", systemImage: "square.grid.2x2")
            } description: {
                Text("Items the team plans together show here.")
            } actions: {
                Button("New shared item") { model.create = true }.glassButton(prominent: true)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ContentUnavailableView(
                showsDone ? "Nothing finished yet" : "No agent work in progress", systemImage: "cpu",
                description: Text("Agent items stay on this Mac.")
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// The board's controls: Active and Done on the agent board, the layout, the filters, what cards show and New.
private struct BoardToolbar: View {
    let model: TodayModel
    let kind: BoardItem.Kind
    @Binding var layout: WorkLayout

    var body: some View {
        HStack(spacing: 10) {
            if kind == .agent {
                GlassTabs(
                    selection: Binding(get: { model.agentFilter }, set: { model.showAgents($0) }),
                    options: [(TodayModel.AgentFilter.active, "Active"), (TodayModel.AgentFilter.done, "Done")]
                )
                .frame(width: 160)
            }
            ActiveFilterChips(model: model)
            Spacer()
            Text("\(model.boardItems.filter(model.shell.matches).count) items")
                .font(.caption)
                .foregroundStyle(.secondary)
            Menu {
                Picker("Layout", selection: $layout) {
                    ForEach(WorkLayout.allCases) { Label($0.title, systemImage: $0.symbol).tag($0) }
                }
                .pickerStyle(.inline)
            } label: {
                Label(layout.title, systemImage: layout.symbol)
            }
            .glassMenu()
            .help("Layout")
            FilterControls(model: model)
            DisplayMenu()
            if kind == .shared {
                Button("New item") { model.create = true }
                    .glassButton(prominent: true)
                    .help("New shared item (⌘N)")
            }
        }
        .controlSize(.regular)
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
    }
}

/// The filters in force, each with a button to clear it.
private struct ActiveFilterChips: View {
    let model: TodayModel

    var body: some View {
        let shell = model.shell
        HStack(spacing: 6) {
            if let module = shell.moduleFilter {
                chip("shippingbox", model.title(ofShared: module) ?? module) { shell.moduleFilter = nil }
            }
            ForEach(shell.labelFilter.sorted(), id: \.self) { label in
                chip("tag", label) { shell.labelFilter.remove(label) }
            }
            ForEach(shell.assigneeFilter.sorted(), id: \.self) { person in
                chip("person", person.isEmpty ? "Nobody" : person) { shell.assigneeFilter.remove(person) }
            }
            ForEach(shell.stageFilter.sorted(), id: \.self) { stage in
                chip("circle.dashed", stage.words) { shell.stageFilter.remove(stage) }
            }
        }
    }

    private func chip(_ symbol: String, _ name: String, clear: @escaping () -> Void) -> some View {
        HStack(spacing: 4) {
            Image(systemName: symbol)
            Text(name).lineLimit(1)
            Button(action: clear) { Image(systemName: "xmark.circle.fill") }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("Clear this filter")
        }
        .font(.caption.weight(.medium))
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Capsule().fill(.quaternary.opacity(0.7)))
    }
}

/// Assignee, label, module and stage filters on one glass capsule.
struct FilterControls: View {
    let model: TodayModel

    var body: some View {
        let shell = model.shell
        HStack(spacing: 0) {
            filter("Assignee", symbol: "person", isActive: !shell.assigneeFilter.isEmpty, clear: { shell.assigneeFilter = [] }) {
                Toggle("Nobody", isOn: member(\.assigneeFilter, ""))
                ForEach(model.allAssignees, id: \.self) { Toggle($0, isOn: member(\.assigneeFilter, $0)) }
            }
            separator
            filter("Labels", symbol: "tag", isActive: !shell.labelFilter.isEmpty, clear: { shell.labelFilter = [] }) {
                ForEach(model.allLabels, id: \.self) { Toggle($0, isOn: member(\.labelFilter, $0)) }
            }
            .disabled(model.allLabels.isEmpty)
            separator
            filter("Module", symbol: "shippingbox", isActive: shell.moduleFilter != nil, clear: { shell.moduleFilter = nil }) {
                Picker("Module", selection: Binding(get: { shell.moduleFilter }, set: { shell.moduleFilter = $0 })) {
                    Text("Any").tag(String?.none)
                    ForEach(model.modules) { Text($0.title).tag(Optional($0.id)) }
                }
                .pickerStyle(.inline)
            }
            .disabled(model.modules.isEmpty)
            separator
            filter("Stage", symbol: "circle.dashed", isActive: !shell.stageFilter.isEmpty, clear: { shell.stageFilter = [] }) {
                ForEach(stageOrder, id: \.self) { Toggle($0.words.capitalized, isOn: member(\.stageFilter, $0)) }
            }
        }
        .padding(.horizontal, 3)
        .liquidGlass(in: Capsule(), interactive: true)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Filters")
    }

    private var separator: some View {
        Divider().frame(height: 14)
    }

    private func filter<Options: View>(
        _ title: String, symbol: String, isActive: Bool, clear: @escaping () -> Void, @ViewBuilder options: () -> Options
    ) -> some View {
        Menu {
            options()
            Divider()
            Button("Clear filter", action: clear).disabled(!isActive)
        } label: {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(isActive ? Color.accentColor : Color.primary)
                .frame(width: 30, height: 24)
                .background(isActive ? Color.accentColor.opacity(0.15) : Color.clear, in: Capsule())
                .frame(height: 28)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .accessibilityLabel("\(title) filter")
        .help("Filter by \(title.lowercased())")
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

/// What cards show, their density and their style.
struct DisplayMenu: View {
    @AppStorage(SettingKey.density) private var density: CardDensity = .comfortable
    @AppStorage(SettingKey.cardStyle) private var style: CardStyle = .glass

    var body: some View {
        Menu {
            Section("Show on cards") { CardFieldToggles() }
            Picker("Density", selection: $density) {
                ForEach(CardDensity.allCases) { Text($0.title).tag($0) }
            }
            Picker("Cards", selection: $style) {
                ForEach(CardStyle.allCases) { Text($0.title).tag($0) }
            }
        } label: {
            Image(systemName: "slider.horizontal.3")
        }
        .glassMenu(circle: true)
        .help("Display options")
    }
}

struct CardFieldToggles: View {
    @AppStorage(SettingKey.showID) private var showsID = true
    @AppStorage(SettingKey.showStage) private var showsStage = true
    @AppStorage(SettingKey.showAssignee) private var showsAssignee = true
    @AppStorage(SettingKey.showLabels) private var showsLabels = true
    @AppStorage(SettingKey.showModule) private var showsModule = true
    @AppStorage(SettingKey.showPR) private var showsPR = true

    var body: some View {
        Toggle("ID", isOn: $showsID)
        Toggle("Stage", isOn: $showsStage)
        Toggle("Assignee", isOn: $showsAssignee)
        Toggle("Labels", isOn: $showsLabels)
        Toggle("Module", isOn: $showsModule)
        Toggle("Pull request", isOn: $showsPR)
    }
}

/// One plan lane. Dropping a card on another card puts it before that card; dropping it on the lane's empty part
/// puts it at the end.
private struct LaneColumn: View {
    let model: TodayModel
    let lane: Lane
    @AppStorage(SettingKey.density) private var density: CardDensity = .comfortable
    @State private var isTargeted = false

    var body: some View {
        let items = model.items(in: lane)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: lane.symbol).foregroundStyle(.secondary).fontWeight(.semibold)
                Text(lane.title).font(.system(size: 13, weight: .semibold))
                Text("\(items.count)")
                    .font(.system(size: 11, weight: .semibold).monospacedDigit())
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .frame(minWidth: 20, minHeight: 18)
                    .background(Capsule().fill(.quaternary.opacity(0.8)))
                Spacer(minLength: 4)
            }
            .padding(.horizontal, 12)
            .padding(.top, 12)
            .padding(.bottom, 8)
            ScrollView(.vertical) {
                LazyVStack(spacing: density.spacing) {
                    ForEach(items) { item in
                        BoardCard(model: model, item: item)
                    }
                    if items.isEmpty {
                        Text(model.shell.hasFilters ? "No matching items" : "Drop items here")
                            .font(.callout)
                            .foregroundStyle(.tertiary)
                            .frame(maxWidth: .infinity, minHeight: 64)
                            .background(
                                RoundedRectangle(cornerRadius: Board.cardCorner, style: .continuous)
                                    .strokeBorder(.quaternary, style: StrokeStyle(lineWidth: 1, dash: [4, 4]))
                            )
                    }
                    Color.clear.frame(height: 40)
                }
                .padding(.horizontal, 8)
                .padding(.bottom, 4)
            }
            .scrollIndicators(.never)
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .background(
            RoundedRectangle(cornerRadius: Board.laneCorner, style: .continuous)
                .fill(.quaternary.opacity(isTargeted ? 0.55 : 0.3))
        )
        .dropDestination(for: String.self) { ids, _ in
            guard let id = ids.first, let item = model.boardItems.first(where: { $0.id == id }) else { return false }
            Task { await model.move(item, to: lane, before: nil) }
            return true
        } isTargeted: { isTargeted = $0 }
        .animation(Board.motion, value: items.map(\.id))
    }
}

/// A card that can be dragged, opened and renamed in place.
private struct BoardCard: View {
    let model: TodayModel
    let item: BoardItem
    @State private var isTargeted = false

    var body: some View {
        ItemCard(
            item: item,
            module: model.title(ofShared: item.module),
            isSelected: model.selection == item.selection,
            isRenaming: model.shell.renaming == item.selection,
            onRename: { title in
                if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
            }
        )
        .overlay(alignment: .top) {
            if isTargeted {
                Capsule().fill(.tint).frame(height: 3).offset(y: -5)
            }
        }
        .onTapGesture { model.select(item.selection) }
        .simultaneousGesture(TapGesture(count: 2).onEnded {
            model.select(item.selection)
            model.shell.renaming = item.selection
        })
        .draggable(item.id) {
            ItemCard(item: item, module: nil, isSelected: false).frame(width: 240).opacity(0.9)
        }
        .dropDestination(for: String.self) { ids, _ in
            guard let id = ids.first, id != item.id, let moved = model.boardItems.first(where: { $0.id == id }) else { return false }
            Task { await model.move(moved, to: item.lane, before: item.id) }
            return true
        } isTargeted: { isTargeted = $0 }
        .contextMenu { ItemMenu(model: model, item: item) }
    }
}

/// A board card: id, title, then a row of property chips. Which properties show is a display setting.
struct ItemCard: View {
    let item: BoardItem
    let module: String?
    let isSelected: Bool
    var isRenaming = false
    var onRename: ((String?) -> Void)?
    @AppStorage(SettingKey.density) private var density: CardDensity = .comfortable
    @AppStorage(SettingKey.cardStyle) private var style: CardStyle = .glass
    @AppStorage(SettingKey.showID) private var showsID = true
    @AppStorage(SettingKey.showStage) private var showsStage = true
    @AppStorage(SettingKey.showAssignee) private var showsAssignee = true
    @AppStorage(SettingKey.showLabels) private var showsLabels = true
    @AppStorage(SettingKey.showModule) private var showsModule = true
    @AppStorage(SettingKey.showPR) private var showsPR = true
    @State private var isHovered = false

    var body: some View {
        VStack(alignment: .leading, spacing: density.spacing) {
            if showsID || showsStage {
                HStack(spacing: 6) {
                    if showsStage { StageBadge(stage: item.stage, ended: item.ended) }
                    if showsID {
                        Text(item.shortID)
                            .font(.system(size: 11, weight: .medium).monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
            }
            if isRenaming, let onRename {
                TitleField(title: item.title, font: .system(size: 13, weight: .medium), commit: onRename)
            } else {
                Text(item.title)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(item.isDone ? .secondary : .primary)
                    .lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            FlowLayout(spacing: 4) {
                if showsAssignee, let assignee = item.assignee {
                    Chip { Image(systemName: "person"); Text(assignee).lineLimit(1) }.foregroundStyle(.secondary)
                }
                if showsLabels {
                    ForEach(item.labels.prefix(3), id: \.self) { LabelChip(label: $0) }
                }
                if showsModule, let module {
                    Chip { Image(systemName: "shippingbox"); Text(module).lineLimit(1) }
                        .foregroundStyle(.secondary)
                        .help("Module: \(module)")
                }
                if showsPR, let pr = item.pr {
                    Chip {
                        Image(systemName: "arrow.triangle.pull")
                        Text("#\(pr.number)")
                        CIDot(state: pr.ci)
                    }
                    .foregroundStyle(.secondary)
                }
            }
        }
        .padding(density.padding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(CardSurface(style: style, isSelected: isSelected, isHovered: isHovered))
        .contentShape(RoundedRectangle(cornerRadius: Board.cardCorner, style: .continuous))
        .onHover { isHovered = $0 }
        .animation(.easeOut(duration: 0.12), value: isHovered)
    }
}

/// A card's background: solid with a hairline, or Liquid Glass (Settings > Board).
struct CardSurface: ViewModifier {
    let style: CardStyle
    let isSelected: Bool
    let isHovered: Bool

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: Board.cardCorner, style: .continuous)
        switch style {
        case .solid:
            content
                .background(
                    shape.fill(Color(nsColor: .controlBackgroundColor))
                        .shadow(color: .black.opacity(isHovered ? 0.10 : 0.04), radius: isHovered ? 4 : 1, y: 1)
                )
                .overlay(
                    shape.strokeBorder(
                        isSelected ? AnyShapeStyle(.tint) : AnyShapeStyle(.separator.opacity(isHovered ? 1 : 0.7)),
                        lineWidth: isSelected ? 1.5 : 1
                    )
                )
        case .glass:
            content
                .liquidGlass(in: shape, interactive: true)
                .overlay { if isSelected { shape.strokeBorder(.tint, lineWidth: 1.5) } }
        }
    }
}

/// The stage from facts, as a small colored dot and its name; an ended item says so instead.
struct StageBadge: View {
    let stage: String
    var ended: String?

    var body: some View {
        HStack(spacing: 4) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text((ended ?? stage).words.capitalized)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
        }
        .help(ended == nil ? "Stage, from PRs, CI, QA and releases" : "Ended: \(ended ?? "")")
    }

    private var color: Color {
        ended != nil ? .gray : Self.color(stage)
    }

    static func color(_ stage: String) -> Color {
        switch stage {
        case "planned": return .gray
        case "building": return .orange
        case "in_pr": return .blue
        case "merged": return .indigo
        case "on_qa": return .purple
        case "qa_verified": return .teal
        case "in_prod": return .green
        default: return .secondary
        }
    }
}

struct CIDot: View {
    let state: String

    var body: some View {
        Circle()
            .fill(state == "success" ? Color.green : state == "failure" ? .red : state == "pending" ? .orange : .gray)
            .frame(width: 6, height: 6)
            .help("CI: \(state.words)")
    }
}

/// A title edited in place. Return saves, Escape cancels, clicking elsewhere saves.
struct TitleField: View {
    let title: String
    let font: Font
    let commit: (String?) -> Void
    @State private var text = ""
    @State private var isDone = false
    @FocusState private var isFocused: Bool

    var body: some View {
        TextField("Title", text: $text, axis: .vertical)
            .textFieldStyle(.plain)
            .font(font)
            .lineLimit(1...4)
            .focused($isFocused)
            .onSubmit { finish(text) }
            .onExitCommand { finish(nil) }
            .onChange(of: isFocused) { _, focused in if !focused { finish(text) } }
            .task {
                text = title
                try? await Task.sleep(for: .milliseconds(40))
                isFocused = true
            }
    }

    private func finish(_ value: String?) {
        guard !isDone else { return }
        isDone = true
        commit(value)
    }
}

/// A card's menu: rename, plan, labels, module, copy, archive.
struct ItemMenu: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        Button("Open") { model.select(item.selection) }
        Button("Rename") {
            model.select(item.selection)
            model.shell.renaming = item.selection
        }
        Divider()
        Menu("Plan for") {
            ForEach(Lane.allCases) { lane in
                Button(lane.title) { Task { await model.move(item, to: lane, before: nil) } }
                    .disabled(lane == item.lane)
            }
        }
        if item.kind == .shared {
            let labels = model.allLabels
            if !labels.isEmpty {
                Menu("Labels") {
                    ForEach(labels, id: \.self) { label in
                        Toggle(label, isOn: Binding(
                            get: { item.labels.contains(label) },
                            set: { _ in Task { await model.toggleLabel(label, on: item) } }
                        ))
                    }
                }
            }
            Menu("Module") {
                Button("None") { Task { await model.editShared(item.id, ["parent": .null]) } }
                ForEach(model.sharedItems.filter { $0.id != item.id && $0.ended == nil && !$0.isArchived }) { other in
                    Button(other.title) { Task { await model.editShared(item.id, ["parent": .string(other.id)]) } }
                }
            }
            Button("Show Its Parts") {
                model.shell.clearFilters()
                model.shell.moduleFilter = item.id
            }
        }
        Divider()
        Button("Copy ID") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(item.id, forType: .string)
        }
        if item.kind == .shared {
            Button("Copy Link") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString("loom://item/\(item.id)", forType: .string)
            }
            Divider()
            Button("Archive") { Task { await model.setArchived(item.id, true) } }
        }
    }
}

/// The list layout: one section per plan lane, one row per item.
private struct BoardList: View {
    let model: TodayModel
    let kind: BoardItem.Kind

    private static let stages = ["planned", "building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod", "cancelled"]

    /// Agent work by its stage (from facts), each stage in the order loom lists the items: newest first.
    private var byStage: [(stage: String, items: [BoardItem])] {
        let items = model.agentItems.filter(model.shell.matches)
        let unknown = Set(items.map(\.stage)).subtracting(Self.stages).sorted()
        return (Self.stages + unknown).compactMap { stage in
            let inStage = items.filter { $0.stage == stage }
            return inStage.isEmpty ? nil : (stage, inStage)
        }
    }

    var body: some View {
        List(selection: Binding(get: { model.selection }, set: { model.select($0) })) {
            if kind == .agent {
                ForEach(byStage, id: \.stage) { group in
                    Section {
                        ForEach(group.items) { item in
                            ItemRow(model: model, item: item)
                                .tag(item.selection)
                                .contextMenu { ItemMenu(model: model, item: item) }
                        }
                    } header: {
                        header(group.stage.words.capitalized, symbol: "circle.dashed", count: group.items.count)
                    }
                }
            } else {
                ForEach(Lane.allCases) { lane in
                    let items = model.items(in: lane)
                    Section {
                        ForEach(items) { item in
                            ItemRow(model: model, item: item)
                                .tag(item.selection)
                                .contextMenu { ItemMenu(model: model, item: item) }
                                .draggable(item.id)
                                .dropDestination(for: String.self) { ids, _ in
                                    guard let id = ids.first, id != item.id,
                                          let moved = model.boardItems.first(where: { $0.id == id }) else { return false }
                                    Task { await model.move(moved, to: lane, before: item.id) }
                                    return true
                                }
                        }
                    } header: {
                        header(lane.title, symbol: lane.symbol, count: items.count)
                    }
                }
            }
        }
        .listStyle(.inset)
    }

    private func header(_ title: String, symbol: String, count: Int) -> some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
            Text(title).font(.system(size: 13, weight: .semibold)).foregroundStyle(.primary)
            Text("\(count)").font(.caption.weight(.semibold).monospacedDigit()).foregroundStyle(.secondary)
        }
        .padding(.vertical, 4)
    }
}

/// One item on a line: stage, id, title (double-click renames), then its chips.
struct ItemRow: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        HStack(spacing: 10) {
            StageBadge(stage: item.stage, ended: item.ended).frame(width: 96, alignment: .leading)
            Text(item.shortID)
                .font(.system(size: 12, weight: .medium).monospacedDigit())
                .foregroundStyle(.secondary)
                .frame(minWidth: 64, alignment: .leading)
            if model.shell.renaming == item.selection {
                TitleField(title: item.title, font: .body) { title in
                    if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
                }
            } else {
                Text(item.title)
                    .lineLimit(1)
                    .foregroundStyle(item.isDone ? .secondary : .primary)
                    .simultaneousGesture(TapGesture(count: 2).onEnded { model.shell.renaming = item.selection })
            }
            Spacer(minLength: 8)
            if let module = model.title(ofShared: item.module) {
                Chip { Image(systemName: "shippingbox"); Text(module).lineLimit(1) }.foregroundStyle(.secondary)
            }
            ForEach(item.labels.prefix(2), id: \.self) { LabelChip(label: $0) }
            if let assignee = item.assignee {
                Text(assignee).font(.caption).foregroundStyle(.secondary)
            }
            if let pr = item.pr {
                Chip { Text("#\(pr.number)"); CIDot(state: pr.ci) }.foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 3)
    }
}

/// The agent board's Done view: the newest finished items, by stage.
private struct FinishedList: View {
    let model: TodayModel

    var body: some View {
        List(selection: Binding(get: { model.selection }, set: { model.select($0) })) {
            ForEach(model.agentItems.filter(model.shell.matches)) { item in
                ItemRow(model: model, item: item).tag(item.selection)
            }
        }
        .listStyle(.inset)
    }
}
