import AppKit
import SwiftUI

/// The same groups as columns of cards; Not moving stays on the list. A column shows six and unfolds the rest in
/// place. On the plan, a card dropped on a column or before another card is planned there, and the column under the
/// pointer lights up.
struct WorkBoard: View {
    let model: TodayModel
    let groups: [WorkGroup]
    @State private var width: CGFloat = 0
    @State private var opened: Set<String> = []

    private static let gap: CGFloat = 18

    var body: some View {
        // What waits on you keeps its column when it is empty: an empty column there is the good news.
        let shown = groups.filter { !$0.items.isEmpty || $0.lane != nil || $0.place == .needsYou }
        let room = (width - 44 - Self.gap * CGFloat(max(shown.count - 1, 0))) / CGFloat(max(shown.count, 1))
        let column = min(max(Metrics.boardColumn.lowerBound, room), Metrics.boardColumn.upperBound)
        ScrollView(room < Metrics.boardColumn.lowerBound ? [.horizontal, .vertical] : .vertical) {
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
            .frame(maxWidth: .infinity, alignment: .leading)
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

    private var empty: String {
        if model.shell.hasFilters { return "No matching items" }
        if group.lane != nil { return "Drag an item here to plan it" }
        return group.place == .needsYou ? "Nothing waits on you" : "Nothing here"
    }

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
                WorkCard(model: model, item: item, showsAsk: group.place != .needsYou)
                    .plansDrop(model, on: group, before: item.id)
                    .transition(.opacity)
            }
            if !isOpen && group.items.count > Self.shown {
                ListRow(action: open) {
                    Image(systemName: "chevron.down").font(Glyph.disclosure).foregroundStyle(Ink.tertiary)
                    Text("Show \(group.items.count - Self.shown) More").foregroundStyle(Ink.secondary)
                    Spacer(minLength: 0)
                }
            }
            if group.items.isEmpty {
                EmptyState.line(empty).padding(.horizontal, 6).padding(.top, 2)
            }
        }
        .padding(4)
        .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(isTargeted ? Ink.hover : .clear))
        .motion(Motion.hover, value: isTargeted)
        .plansDrop(model, on: group, before: nil) { isTargeted = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(group.title), \(group.items.count)")
    }
}

/// A card: a thin edge in its status's colour, the short name, then who is on it, its repo, its PR with its checks,
/// and how long it has been where it is. The same parts in the same places on every card, none taking room it
/// doesn't use.
private struct WorkCard: View {
    let model: TodayModel
    let item: BoardItem
    /// False in the column named for what it waits on.
    var showsAsk = true

    var body: some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: 8) {
                Text(item.short)
                    .foregroundStyle(Ink.label)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 6) {
                    if let health = item.health { AgentMark(name: health.session, state: health.state, size: 16) }
                    if let repo = item.repo {
                        RepoMark(repo: repo)
                        Text(model.repoNames[repo] ?? repo).foregroundStyle(Ink.tertiary).lineLimit(1).help(repo)
                    }
                    Spacer(minLength: 4)
                    if item.ask != nil || item.pr != nil { ItemFact(item: item, showsAsk: showsAsk) }
                    Text(item.since.map(age) ?? "").foregroundStyle(Ink.tertiary).monospacedDigit()
                        .help(item.since.map { "In this step since \($0.formatted(date: .abbreviated, time: .shortened))" } ?? "")
                }
                .font(TextStyle.callout)
            }
        }
        .buttonStyle(.card(selected: model.selection == item.selection))
        .overlay(alignment: .leading) {
            if let hue = item.place?.hue {
                Capsule().fill(hue).frame(width: 3).padding(.vertical, 9).padding(.leading, 3).allowsHitTesting(false)
            }
        }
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
