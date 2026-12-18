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
                WorkCard(model: model, item: item, showsAsk: group.place != .needsYou)
                    .plansDrop(model, on: group, before: item.id)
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
        .plansDrop(model, on: group, before: nil) { isTargeted = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(group.title), \(group.items.count)")
    }
}

/// A card: the short name on two lines, then what it waits for or its PR, and how long it has been where it is. The
/// same parts in the same places on every card.
private struct WorkCard: View {
    let model: TodayModel
    let item: BoardItem
    /// False in the column named for what it waits on.
    var showsAsk = true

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
                        ItemFact(item: item, showsAsk: showsAsk)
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
