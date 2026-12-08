// Overview, Modules and Labels adapted from OpenBoard's PlanningViews.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Each space's progress: how many shared and agent items are open, in progress, blocked by none of us, and done,
/// then the modules and labels with how much of each is done. In one space, only that space.
struct OverviewView: View {
    let model: TodayModel

    private var shared: [BoardItem] { model.sharedItems.filter { !$0.isArchived && $0.ended != "cancelled" } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                let inSpace = shared.filter(model.shell.inSpace)
                HStack(spacing: 12) {
                    StatTile(title: "Open", value: inSpace.filter { !$0.isDone }.count, symbol: "circle", tint: .secondary)
                    StatTile(title: "In progress", value: inSpace.filter { ["building", "in_pr", "merged", "on_qa"].contains($0.stage) && !$0.isDone }.count,
                             symbol: "circle.lefthalf.filled", tint: .orange)
                    StatTile(title: "Agent items", value: model.agentItems.filter(model.shell.inSpace).count, symbol: "cpu", tint: .blue)
                    StatTile(title: "Done", value: inSpace.filter(\.isDone).count, symbol: "checkmark.circle.fill", tint: .green)
                }
                StageBreakdown(items: inSpace)
                Card(title: "Spaces", symbol: "square.stack.3d.up") {
                    if model.shell.spaces.isEmpty {
                        Text("Add repos under Settings › GitHub; each one is a space.").foregroundStyle(.secondary)
                    } else {
                        VStack(alignment: .leading, spacing: 14) {
                            ForEach(model.shell.spaces) { space in
                                SpaceProgress(model: model, space: space, items: shared.filter { space.holds($0.repo) })
                            }
                            let loose = shared.filter { item in !model.shell.spaces.contains { $0.holds(item.repo) } }
                            if !loose.isEmpty {
                                ProgressLine(title: "No space", symbol: "tray", count: DoneCount(loose)) {}
                            }
                        }
                    }
                }
                HStack(alignment: .top, spacing: 16) {
                    Card(title: "Modules", symbol: "shippingbox") {
                        GroupList(model: model, kind: .modules, limit: 6)
                    }
                    Card(title: "Labels", symbol: "tag") {
                        GroupList(model: model, kind: .labels, limit: 6)
                    }
                }
            }
            .padding(24)
            .frame(maxWidth: 1100, alignment: .leading)
        }
    }
}

private struct SpaceProgress: View {
    let model: TodayModel
    let space: Space
    let items: [BoardItem]

    var body: some View {
        let style = model.shell.style(of: space.key)
        let tint = style.flatMap { $0.colors.first }.flatMap(HSB.init(hex:))?.color ?? .accentColor
        ProgressLine(title: space.name, symbol: style?.icon.nilIfEmpty ?? "folder", count: DoneCount(items), tint: tint) {
            model.shell.spaceKey = space.key
            model.page = .shared
        }
    }
}

/// A title with done of total and a bar; a click opens what it counts.
private struct ProgressLine: View {
    let title: String
    let symbol: String
    let count: DoneCount
    var tint: Color = .accentColor
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    Label(title, systemImage: symbol).font(.callout.weight(.medium))
                    Spacer()
                    Text("\(count.done)/\(count.total) · \(count.percent)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                ProgressBar(fraction: count.fraction, tint: tint)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// How the items spread over the stages, as one bar.
private struct StageBreakdown: View {
    let items: [BoardItem]

    var body: some View {
        Card(title: "Progress", symbol: "chart.bar") {
            let total = max(items.count, 1)
            let stages = stageOrder.filter { stage in items.contains { $0.stage == stage } }
            VStack(alignment: .leading, spacing: 10) {
                GeometryReader { geometry in
                    HStack(spacing: 2) {
                        ForEach(stages, id: \.self) { stage in
                            let count = items.filter { $0.stage == stage }.count
                            Rectangle()
                                .fill(StageBadge.color(stage).gradient)
                                .frame(width: geometry.size.width * CGFloat(count) / CGFloat(total))
                        }
                    }
                    .clipShape(Capsule())
                }
                .frame(height: 10)
                FlowLayout(spacing: 14) {
                    ForEach(stages, id: \.self) { stage in
                        HStack(spacing: 6) {
                            Circle().fill(StageBadge.color(stage)).frame(width: 8, height: 8)
                            Text("\(stage.words.capitalized) \(items.filter { $0.stage == stage }.count)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                if items.isEmpty { Text("Nothing on the board yet.").foregroundStyle(.secondary) }
            }
        }
    }
}

/// Modules (items with parts) or labels, each with how much of it is done.
private struct GroupList: View {
    let model: TodayModel
    let kind: GroupProgressView.Kind
    var limit = Int.max

    var body: some View {
        let groups = GroupProgressView.groups(model: model, kind: kind)
        if groups.isEmpty {
            Text(kind == .modules ? "No modules yet: give an item parts by setting their Module." : "No labels yet.")
                .foregroundStyle(.secondary)
        } else {
            VStack(alignment: .leading, spacing: 12) {
                ForEach(groups.prefix(limit)) { group in
                    ProgressLine(title: group.title, symbol: kind == .modules ? "shippingbox" : "circle.fill",
                                 count: DoneCount(group.items), tint: group.tint) {
                        GroupProgressView.open(group, kind: kind, model: model)
                    }
                }
            }
        }
    }
}

/// The Modules or the Labels page: one card per module or label, with its progress and its items.
struct GroupProgressView: View {
    enum Kind { case modules, labels }

    struct Bucket: Identifiable {
        let id: String
        let title: String
        let items: [BoardItem]
        let tint: Color
    }

    let model: TodayModel
    let kind: Kind

    /// A module is an item with parts (children); a label groups the items that carry it.
    @MainActor
    static func groups(model: TodayModel, kind: Kind) -> [Bucket] {
        let items = model.sharedItems.filter { !$0.isArchived && $0.ended != "cancelled" && model.shell.inSpace($0) }
        switch kind {
        case .modules:
            let parents = Set(items.compactMap(\.module))
            return items.filter { parents.contains($0.id) }.map { parent in
                Bucket(id: parent.id, title: parent.title, items: items.filter { $0.module == parent.id }, tint: .accentColor)
            }
        case .labels:
            return Set(items.flatMap(\.labels)).sorted().map { label in
                Bucket(id: label, title: label, items: items.filter { $0.labels.contains(label) }, tint: Palette.color(named: label))
            }
        }
    }

    @MainActor
    static func open(_ group: Bucket, kind: Kind, model: TodayModel) {
        model.shell.clearFilters()
        if kind == .modules { model.shell.moduleFilter = group.id } else { model.shell.labelFilter = [group.id] }
        model.page = .shared
    }

    var body: some View {
        let groups = Self.groups(model: model, kind: kind)
        if groups.isEmpty {
            ContentUnavailableView {
                Label(kind == .modules ? "No modules yet" : "No labels yet", systemImage: kind == .modules ? "shippingbox" : "tag")
            } description: {
                Text(kind == .modules
                     ? "A module groups related items, like a feature and its parts. Set an item's Module in its panel."
                     : "Labels sort items across modules, like docs or release. Add them in an item's panel.")
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollView {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 280, maximum: 420), spacing: 16)], spacing: 16) {
                    ForEach(groups) { group in GroupCard(model: model, kind: kind, group: group) }
                }
                .padding(24)
            }
        }
    }
}

private struct GroupCard: View {
    let model: TodayModel
    let kind: GroupProgressView.Kind
    let group: GroupProgressView.Bucket

    var body: some View {
        let count = DoneCount(group.items)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                if kind == .modules {
                    Image(systemName: "shippingbox.fill").foregroundStyle(.tint)
                } else {
                    Circle().fill(group.tint).frame(width: 10, height: 10)
                }
                Text(group.title).font(.headline).lineLimit(1)
                Spacer()
                Text("\(group.items.count) \(group.items.count == 1 ? "item" : "items")").font(.caption).foregroundStyle(.secondary)
            }
            ProgressBar(fraction: count.fraction, tint: group.tint)
            HStack {
                Text("\(count.done) of \(count.total) done")
                Spacer()
                Text(count.percent).fontWeight(.semibold)
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 4) {
                ForEach(group.items.prefix(5)) { item in
                    Button {
                        model.page = .shared
                        model.select(item.selection)
                    } label: {
                        HStack(spacing: 6) {
                            StageBadge(stage: item.stage, ended: item.ended)
                            Text(item.title).lineLimit(1)
                            Spacer()
                        }
                        .font(.callout)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            Button("View on Board") { GroupProgressView.open(group, kind: kind, model: model) }
                .glassButton()
                .controlSize(.small)
                .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .padding(16)
        .liquidGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}
