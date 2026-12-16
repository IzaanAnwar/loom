// Board, lanes, cards and filters adapted from OpenBoard's BoardView, TaskParts and ProjectView (MIT).
// See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

enum Board {
    static let laneWidth: CGFloat = 320
    static let minLaneWidth: CGFloat = 250
    static let laneSpacing: CGFloat = 14
    static let cardCorner: CGFloat = Radius.card
    static let motion = Animation.spring(duration: 0.28, bounce: 0)
}

/// The shared board: plan lanes (Now, Next, Later), or the same items as a list grouped by module. Dragging a card
/// reorders it or moves it to another lane; that changes its plan only. Its stage comes from facts.
struct BoardView: View {
    let model: TodayModel
    let kind: BoardItem.Kind
    @AppStorage(SettingKey.workLayout) private var layout: WorkLayout = .kanban
    @State private var viewportWidth: CGFloat = 0

    private var laneWidth: CGFloat {
        let count = CGFloat(Lane.allCases.count)
        let room = viewportWidth - 40 - Board.laneSpacing * (count - 1)
        return (room / count).clamped(to: Board.minLaneWidth...Board.laneWidth)
    }

    var body: some View {
        VStack(spacing: 0) {
            BoardToolbar(model: model, layout: $layout)
            if let error = model.sharedError {
                Label(error, systemImage: "wifi.exclamationmark")
                    .font(TextStyle.callout)
                    .foregroundStyle(Ink.secondary)
                    .padding(.horizontal, Gap.xl)
                    .padding(.top, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if model.boardItems.isEmpty {
                empty
            } else {
                Label("Drag to plan or reorder. Stages come from PRs, CI, QA and releases, never from a drag.", systemImage: "info.circle")
                    .font(TextStyle.callout)
                    .foregroundStyle(Ink.tertiary)
                    .padding(.horizontal, Gap.xl)
                    .padding(.top, 12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if layout == .list {
                    BoardList(model: model)
                } else {
                    ScrollView(.horizontal) {
                        HStack(alignment: .top, spacing: Board.laneSpacing) {
                            ForEach(Lane.allCases) { lane in
                                LaneColumn(model: model, lane: lane).frame(width: laneWidth)
                            }
                        }
                        .padding(.horizontal, Gap.xl)
                        .padding(.top, 14)
                        .frame(maxHeight: .infinity, alignment: .top)
                    }
                    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { viewportWidth = $0 }
                    .contentShape(Rectangle())
                    .onTapGesture { model.select(nil) }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Ink.window)
        .onExitCommand { model.select(nil) }
    }

    private var empty: some View {
        ContentUnavailableView {
            Label("No shared items yet", systemImage: "rectangle.split.3x1")
        } description: {
            Text("Items the team plans together show here, in Now, Next and Later.")
        } actions: {
            Button("New item") { model.create = true }.buttonStyle(.loomPrimary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// Board or List, the filters as labelled pills, the open count and New item.
private struct BoardToolbar: View {
    let model: TodayModel
    @Binding var layout: WorkLayout

    var body: some View {
        let open = model.boardItems.filter { model.shell.matches($0) && $0.ended == nil && !$0.isDone }.count
        PageToolbar(model: model, title: "Board") {
            Segments(selection: $layout, options: WorkLayout.allCases.map { ($0, $0.title) })
                .help("Board or list (⇧⌘L)")
            FilterPills(model: model)
            Spacer(minLength: 8)
            Text("\(open) open").font(TextStyle.caption).monospacedDigit().foregroundStyle(Ink.tertiary)
            Button { model.create = true } label: { Label("New item", systemImage: "plus") }
                .buttonStyle(.loomPrimary)
                .help("New shared item (⌘N)")
            PanelToggle(model: model)
        }
    }
}

/// Assignee, label, module and the archived items, each a labelled pill that shows what it filters by.
struct FilterPills: View {
    let model: TodayModel

    var body: some View {
        let shell = model.shell
        HStack(spacing: 6) {
            pill("Assignee", value: shell.assigneeFilter.sorted().map { $0.isEmpty ? "No one" : $0 }) {
                Toggle("No one", isOn: member(\.assigneeFilter, ""))
                ForEach(model.allAssignees, id: \.self) { Toggle($0, isOn: member(\.assigneeFilter, $0)) }
                Divider()
                Button("Clear") { shell.assigneeFilter = [] }.disabled(shell.assigneeFilter.isEmpty)
            }
            pill("Label", value: shell.labelFilter.sorted()) {
                ForEach(model.allLabels, id: \.self) { Toggle($0, isOn: member(\.labelFilter, $0)) }
                Divider()
                Button("Clear") { shell.labelFilter = [] }.disabled(shell.labelFilter.isEmpty)
            }
            .disabled(model.allLabels.isEmpty)
            pill("Module", value: shell.moduleFilter.map { [model.title(ofShared: $0) ?? $0] } ?? []) {
                Picker("Module", selection: Binding(get: { shell.moduleFilter }, set: { shell.moduleFilter = $0 })) {
                    Text("Any").tag(String?.none)
                    ForEach(model.modules) { Text($0.title).tag(Optional($0.id)) }
                }
                .pickerStyle(.inline)
            }
            .disabled(model.modules.isEmpty)
            if shell.showsArchived || model.sharedItems.contains(where: \.isArchived) {
                Button {
                    shell.showsArchived.toggle()
                } label: {
                    PillLabel(title: shell.showsArchived ? "Archived" : "Archived", symbol: shell.showsArchived ? "xmark" : nil,
                              isOn: shell.showsArchived)
                }
                .buttonStyle(PressStyle())
                .help(shell.showsArchived ? "Show the open items again" : "Show archived items only")
            }
        }
    }

    private func pill<Options: View>(_ title: String, value: [String], @ViewBuilder options: () -> Options) -> some View {
        Menu {
            options()
        } label: {
            PillLabel(title: value.isEmpty ? title : "\(title): \(value.joined(separator: ", "))", symbol: "chevron.down",
                      isOn: !value.isEmpty)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .help("Filter by \(title.lowercased())")
        .accessibilityLabel("\(title) filter")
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

/// One plan lane. Dropping a card on another card puts it before that card; dropping it on the lane's empty part
/// puts it at the end. Shipped work folds into one line at the bottom.
private struct LaneColumn: View {
    let model: TodayModel
    let lane: Lane
    @State private var isTargeted = false
    @State private var showsShipped = false

    var body: some View {
        let items = model.items(in: lane)
        let open = items.filter { !$0.isDone }
        let shipped = items.filter(\.isDone)
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(lane.title).font(TextStyle.headline).foregroundStyle(Ink.label)
                Text("\(open.count)").font(.system(size: 13, weight: .medium)).monospacedDigit().foregroundStyle(Ink.tertiary)
                Spacer(minLength: 4)
            }
            .padding(.horizontal, 4)
            .padding(.bottom, 2)
            .accessibilityAddTraits(.isHeader)
            ScrollView(.vertical) {
                LazyVStack(spacing: 8) {
                    ForEach(open) { item in BoardCard(model: model, item: item) }
                    if open.isEmpty {
                        Text(model.shell.hasFilters ? "No matching items" : "Drop items here to plan them for \(lane.title)")
                            .font(TextStyle.callout)
                            .foregroundStyle(Ink.tertiary)
                            .frame(maxWidth: .infinity, minHeight: 64)
                            .background(RoundedRectangle(cornerRadius: Board.cardCorner, style: .continuous)
                                .strokeBorder(Ink.strongLine, style: StrokeStyle(lineWidth: 1, dash: [4, 4])))
                    }
                    if !shipped.isEmpty {
                        Button {
                            withAnimation(.easeOut(duration: 0.2)) { showsShipped.toggle() }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "checkmark.seal").foregroundStyle(Ink.ok)
                                Text(lane == .now ? "Shipped this week" : "Shipped").foregroundStyle(Ink.secondary)
                                Spacer(minLength: 4)
                                Text("\(shipped.count)").monospacedDigit().foregroundStyle(Ink.tertiary)
                                Image(systemName: showsShipped ? "chevron.up" : "chevron.down").font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(Ink.tertiary)
                            }
                            .font(.system(size: 12, weight: .medium))
                            .padding(.horizontal, 10)
                            .frame(height: 32)
                            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Ink.line))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(PressStyle())
                        if showsShipped {
                            ForEach(shipped) { item in BoardCard(model: model, item: item) }
                        }
                    }
                    if lane == .later && !open.isEmpty {
                        Text("Later items show no stage until work starts.")
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 4)
                    }
                    Color.clear.frame(height: 40)
                }
                .padding(.horizontal, 1)
                .padding(.vertical, 2)
            }
            .scrollIndicators(.never)
        }
        .padding(6)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(isTargeted ? Ink.accentFill : .clear))
        .dropDestination(for: String.self) { ids, _ in
            guard let id = ids.first, let item = model.boardItems.first(where: { $0.id == id }) else { return false }
            Task { await model.move(item, to: lane, before: nil) }
            return true
        } isTargeted: { isTargeted = $0 }
        .animation(Board.motion, value: items.map(\.id))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(lane.title), \(open.count) items")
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
            if isTargeted { Capsule().fill(Ink.accent).frame(height: 3).offset(y: -5) }
        }
        .onTapGesture { model.select(item.selection) }
        .simultaneousGesture(TapGesture(count: 2).onEnded {
            model.select(item.selection)
            model.openWindow(item.selection)
        })
        .draggable(item.id) {
            ItemCard(item: item, module: nil, isSelected: false).frame(width: 260).opacity(0.9)
        }
        .dropDestination(for: String.self) { ids, _ in
            guard let id = ids.first, id != item.id, let moved = model.boardItems.first(where: { $0.id == id }) else { return false }
            Task { await model.move(moved, to: item.lane, before: item.id) }
            return true
        } isTargeted: { isTargeted = $0 }
        .contextMenu { ItemMenu(model: model, item: item) }
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { model.select(item.selection) }
    }
}

/// A board card: its id, module and assignee; its title; the stage track with its word, the PR and its CI, and what
/// waits on it or the session working on it.
struct ItemCard: View {
    let item: BoardItem
    let module: String?
    let isSelected: Bool
    var isRenaming = false
    var onRename: ((String?) -> Void)?
    @AppStorage(SettingKey.density) private var density: CardDensity = .comfortable
    @AppStorage(SettingKey.cardStyle) private var style: CardStyle = .solid
    @State private var isHovered = false

    var body: some View {
        VStack(alignment: .leading, spacing: density == .compact ? 5 : 7) {
            HStack(spacing: 6) {
                Text(item.shortID).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                if let meta = [module, item.labels.first].compactMap({ $0 }).first {
                    Text(meta).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
                }
                Spacer(minLength: 4)
                if item.kind == .shared {
                    if let assignee = item.assignee { Avatar(name: assignee) } else {
                        Text("–").font(TextStyle.caption).foregroundStyle(Ink.tertiary).frame(width: 20, height: 20)
                            .background(Circle().strokeBorder(Ink.line)).help("No one yet")
                    }
                }
            }
            if isRenaming, let onRename {
                TitleField(title: item.title, font: TextStyle.headline, commit: onRename)
            } else {
                Text(item.title)
                    .font(TextStyle.headline)
                    .foregroundStyle(item.isDone ? Ink.secondary : Ink.label)
                    .lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if item.lane != .later || item.stage != "planned" || item.ask != nil {
                CardFoot(item: item)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, density == .compact ? 8 : 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(CardSurface(style: style, isSelected: isSelected, isHovered: isHovered))
        .contentShape(RoundedRectangle(cornerRadius: Board.cardCorner, style: .continuous))
        .onHover { isHovered = $0 }
        .animation(.easeOut(duration: 0.12), value: isHovered)
        .accessibilityElement(children: .combine)
    }
}

/// A card's last line: the stage track and word, the PR's fact, then what waits on it or who is on it.
struct CardFoot: View {
    let item: BoardItem

    var body: some View {
        FlowLayout(spacing: 6) {
            HStack(spacing: 6) {
                if let ended = item.ended {
                    Text(ended.words.capitalized).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                } else {
                    StageTrack(stage: item.stage)
                    Text(StageTrack.name(item.stage)).font(TextStyle.caption).foregroundStyle(Ink.secondary)
                }
            }
            if let pr = item.pr { ToneChip(pr.words, tone: pr.tone) }
            if let ask = item.ask {
                ToneChip(Self.askWords(ask), tone: .ask)
            } else if let health = item.health {
                HStack(spacing: 5) {
                    HealthDot(word: health.state)
                    Text(health.words).lineLimit(1)
                }
                .font(TextStyle.caption)
                .foregroundStyle(health.state == "working" ? Ink.secondary : Ink.ask)
            }
        }
    }

    static func askWords(_ ask: String) -> String {
        switch ask {
        case "merge_gate", "gate", "approval": "Waits on you"
        case "review": "Review waits"
        default: "Decision open"
        }
    }
}

/// A card's background: solid with a hairline (the default), or Liquid Glass (Settings, Advanced).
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
                    shape.fill(Ink.card)
                        .shadow(color: .black.opacity(isHovered ? 0.09 : 0.05), radius: isHovered ? 4 : 1, y: 1)
                )
                .overlay(shape.strokeBorder(isSelected ? Ink.accent : Ink.line, lineWidth: isSelected ? 2 : 1))
        case .glass:
            content
                .liquidGlass(in: shape, interactive: true)
                .overlay { if isSelected { shape.strokeBorder(Ink.accent, lineWidth: 2) } }
        }
    }
}

/// The stage as its word beside a small track; an ended item says so instead.
struct StageBadge: View {
    let stage: String
    var ended: String?

    var body: some View {
        HStack(spacing: 6) {
            if let ended {
                Text(ended.words.capitalized)
            } else {
                StageTrack(stage: stage, width: 56)
                Text(StageTrack.name(stage))
            }
        }
        .font(TextStyle.caption)
        .foregroundStyle(Ink.secondary)
        .help(ended == nil ? "Stage, from PRs, CI, QA and releases" : "Ended: \(ended ?? "")")
    }

    /// A stage's colour in charts: done steps neutral, shipped green.
    static func color(_ stage: String) -> Color {
        switch stage {
        case "in_prod", "qa_verified": return Ink.ok
        case "merged", "on_qa": return Ink.merged
        case "in_pr", "building": return Ink.accent
        default: return Ink.tertiary
        }
    }
}

struct CIDot: View {
    let state: String

    var body: some View {
        Circle()
            .fill(state == "success" ? Ink.ok : state == "failure" ? Ink.bad : Ink.tertiary)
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

/// A card's menu: open, rename, plan, labels, module, copy, archive.
struct ItemMenu: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        Button("Open") { model.select(item.selection) }
        Button("Open in Window") { model.openWindow(item.selection) }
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
        Button("Copy ID") { copy(item.id) }
        Button("Copy Link") { copy(item.link) }
        Button("Copy for an Agent") { copy(model.agentBrief(for: item)) }
        if item.kind == .shared {
            Divider()
            Button(item.isArchived ? "Restore" : "Archive") { Task { await model.setArchived(item.id, !item.isArchived) } }
        }
    }

    private func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

/// The list layout: grouped by module, each group with how much of it shipped, sorted by closest to shipping.
private struct BoardList: View {
    let model: TodayModel

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 22) {
                ForEach(model.listGroups) { group in
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 10) {
                            Text(group.title).font(TextStyle.title).foregroundStyle(Ink.label)
                            Text("\(group.shipped) of \(group.items.count) shipped")
                                .font(TextStyle.callout).monospacedDigit().foregroundStyle(Ink.tertiary)
                            ProgressBar(fraction: group.items.isEmpty ? 0 : Double(group.shipped) / Double(group.items.count), tint: Ink.ok)
                                .frame(width: 80)
                            Spacer()
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(.isHeader)
                        VStack(spacing: 0) {
                            ListHeader()
                            ForEach(group.items) { item in
                                ItemRow(model: model, item: item)
                                    .contextMenu { ItemMenu(model: model, item: item) }
                                    .draggable(item.id)
                            }
                        }
                        .surface(Radius.group)
                    }
                }
            }
            .padding(.horizontal, Gap.xl)
            .padding(.vertical, 16)
            .frame(maxWidth: 1180, alignment: .leading)
        }
    }
}

private struct ListHeader: View {
    var body: some View {
        HStack(spacing: 10) {
            Text("Item").frame(maxWidth: .infinity, alignment: .leading)
            Text("Stage").frame(width: 150, alignment: .leading)
            Text("Assignee").frame(width: 110, alignment: .leading)
            Text("Pull request").frame(width: 120, alignment: .leading)
            Text("Plan").frame(width: 50, alignment: .leading)
        }
        .font(.system(size: 11, weight: .semibold))
        .foregroundStyle(Ink.tertiary)
        .padding(.horizontal, 12)
        .frame(height: 32)
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
    }
}

/// One item on a line: id, title and its ask; stage track and word; assignee; PR; plan.
struct ItemRow: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        ListRow(isSelected: model.selection == item.selection, action: { model.select(item.selection) }) {
            HStack(spacing: 8) {
                Text(item.shortID).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                if model.shell.renaming == item.selection {
                    TitleField(title: item.title, font: TextStyle.body) { title in
                        if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
                    }
                } else {
                    Text(item.title).foregroundStyle(item.isDone ? Ink.secondary : Ink.label).lineLimit(1)
                }
                if let ask = item.ask { ToneChip(CardFoot.askWords(ask), tone: .ask) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            StageBadge(stage: item.stage, ended: item.ended).frame(width: 150, alignment: .leading)
            Group {
                if let assignee = item.assignee {
                    HStack(spacing: 6) { Avatar(name: assignee); Text(assignee).lineLimit(1) }
                } else if let health = item.health {
                    HStack(spacing: 6) { HealthDot(word: health.state); Text(health.session).lineLimit(1) }
                } else {
                    Text("No one").foregroundStyle(Ink.tertiary)
                }
            }
            .font(TextStyle.callout)
            .frame(width: 110, alignment: .leading)
            Group {
                if let pr = item.pr { ToneChip(pr.words, tone: pr.tone) } else { Text("None yet").foregroundStyle(Ink.tertiary) }
            }
            .font(TextStyle.callout)
            .frame(width: 120, alignment: .leading)
            Text(item.lane.title).font(TextStyle.callout).foregroundStyle(Ink.secondary).frame(width: 50, alignment: .leading)
        }
        .padding(.horizontal, 2)
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
    }
}
