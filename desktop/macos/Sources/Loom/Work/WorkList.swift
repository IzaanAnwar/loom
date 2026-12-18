import AppKit
import SwiftUI

/// The list: one line per item in groups whose heads stay at the top while their group scrolls, and fold with a
/// click. A click opens the item beside the list; a double-click opens it in its own window instead. Up and down move
/// the open item, Return opens it in its own window, Esc closes the panel.
struct WorkList: View {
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
                                        .plansDrop(model, on: group, before: nil)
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
                .frame(maxWidth: Metrics.wideColumn)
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
        .plansDrop(model, on: group, before: nil)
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
        .plansDrop(model, on: group, before: item.id)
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
struct DragCard: View {
    let title: String

    var body: some View {
        Text(title)
            .font(TextStyle.body)
            .foregroundStyle(Ink.label)
            .lineLimit(2)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(width: 240, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).fill(Ink.card).shadow(color: .black.opacity(0.18), radius: 10, y: 5))
    }
}

extension View {
    /// Takes a dragged item on a plan lane and plans it there, before `target`. Other groups take no drops, so they
    /// register no drop target at all.
    @ViewBuilder
    func plansDrop(_ model: TodayModel, on group: WorkGroup, before target: String?, isTargeted: @escaping (Bool) -> Void = { _ in }) -> some View {
        if group.lane == nil {
            self
        } else {
            dropDestination(for: String.self) { ids, _ in model.drop(ids, on: group, before: target) } isTargeted: { isTargeted($0) }
        }
    }
}

extension TodayModel {
    /// A drop on a plan lane plans the item there, before the line it fell on.
    func drop(_ ids: [String], on group: WorkGroup, before target: String?) -> Bool {
        guard let lane = group.lane, let id = ids.first, id != target, let item = boardItems.first(where: { $0.id == id }) else { return false }
        Task { await move(item, to: lane, before: target) }
        return true
    }
}
