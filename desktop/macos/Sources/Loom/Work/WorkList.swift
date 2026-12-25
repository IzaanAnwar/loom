import AppKit
import SwiftUI

extension WorkList where Footer == EmptyView {
    init(model: TodayModel, groups: [WorkGroup]) {
        self.init(model: model, groups: groups) { EmptyView() }
    }
}

/// The list: one line per item in groups whose heads stay at the top while their group scrolls, and fold with a
/// click. A click opens the item beside the list; a double-click opens it in its own window instead. Up and down move
/// the open item, Return opens it in its own window, Esc closes the panel.
struct WorkList<Footer: View>: View {
    let model: TodayModel
    let groups: [WorkGroup]
    /// What follows the groups in the same scroll: the Plan's untriaged GitHub issues.
    @ViewBuilder var footer: () -> Footer
    @FocusState private var focused: Bool

    private var shown: [WorkGroup] { groups.filter { !$0.items.isEmpty || $0.lane != nil } }
    /// The lines in the order shown, for ⇧-click.
    private var order: [String] { shown.filter(isOpen).flatMap(\.items).map(\.id) }

    var body: some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0, pinnedViews: .sectionHeaders) {
                    ForEach(shown) { group in
                        Section {
                            if isOpen(group) {
                                ForEach(group.items) { item in
                                    // Rows leave quickly, so the group below never slides under them while they fade.
                                    ItemLine(model: model, item: item, selected: model.selection == item.selection,
                                             renaming: model.shell.renaming == item.selection, finished: group.isFinished,
                                             note: group.notes[item.id],
                                             notesColumn: model.shell.grouping == .changes, order: order)
                                        .draggable(item.id) { DragCard(title: item.short) }
                                        .plansDrop(model, on: group.lane, before: item.id)
                                        .id(item.selection)
                                        .transition(.asymmetric(insertion: .opacity, removal: .opacity.animation(Motion.leave)))
                                }
                                if group.items.isEmpty {
                                    Text(model.shell.hasFilters ? "No matching items" : "Nothing planned. Drag an item here.")
                                        .foregroundStyle(Ink.tertiary)
                                        .padding(.horizontal, 12)
                                        .frame(height: 38)
                                        .plansDrop(model, on: group.lane, before: nil)
                                }
                            }
                        } header: {
                            head(group)
                        }
                        Color.clear.frame(height: 10)
                    }
                    footer()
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
            .onKeyPress(.space) {
                guard let selection = model.selection else { return .ignored }
                model.shell.picks.toggle(selection.itemID)
                return .handled
            }
            .onKeyPress(.escape) {
                if !model.shell.picks.isEmpty {
                    model.shell.picks.clear()
                    return .handled
                }
                guard model.selection != nil else { return .ignored }
                model.select(nil)
                return .handled
            }
            // Opened from the sidebar by keyboard, the keys stay there until Return or → moves them here.
            .onAppear { if !model.shell.keysInSidebar { focused = true } }
            .onChange(of: model.shell.pageKeys) { _, _ in focused = true }
        }
    }

    private func head(_ group: WorkGroup) -> some View {
        Group {
            if group.folds {
                FoldHead(title: group.title, count: group.items.count, isOpen: isOpen(group)) {
                    let folding = !model.shell.folded.contains(group.id)
                    withMotion(folding ? Motion.shut : Motion.fold) {
                        if folding { model.shell.folded.insert(group.id) } else { model.shell.folded.remove(group.id) }
                    }
                }
            } else {
                HStack(spacing: 8) {
                    Text(group.title).foregroundStyle(Ink.secondary)
                    Text("\(group.items.count)").fontWeight(.regular).foregroundStyle(Ink.tertiary).monospacedDigit()
                    Spacer(minLength: 0)
                }
                .font(TextStyle.rowTitle)
                .padding(.horizontal, 12)
                .frame(height: 36)
                .accessibilityAddTraits(.isHeader)
            }
        }
        .background(Ink.window)
        .plansDrop(model, on: group.lane, before: nil)
    }

    /// The Stale list is for triage, so none of its groups starts folded.
    private func isOpen(_ group: WorkGroup) -> Bool {
        !group.folds || model.shell.staleOnly || !model.shell.folded.contains(group.id)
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
            .background(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).fill(Ink.card).elevation(.lifted))
    }
}

extension View {
    /// Takes a dragged item on a plan lane and plans it there, before `target`. Other groups take no drops, so they
    /// register no drop target at all.
    @ViewBuilder
    func plansDrop(_ model: TodayModel, on lane: Lane?, before target: String?, isTargeted: @escaping (Bool) -> Void = { _ in }) -> some View {
        if let lane {
            dropDestination(for: String.self) { ids, _ in model.drop(ids, on: lane, before: target) } isTargeted: { isTargeted($0) }
        } else {
            self
        }
    }
}

extension TodayModel {
    /// A drop on a plan lane plans the item there, before the line it fell on.
    func drop(_ ids: [String], on lane: Lane, before target: String?) -> Bool {
        guard let id = ids.first, id != target, let item = boardItems.first(where: { $0.id == id }) else { return false }
        Task { await move(item, to: lane, before: target) }
        return true
    }
}

extension TodayModel {
    /// A click on Work: ⌘ picks or unpicks the item, ⇧ picks every item from the last one picked to it, and a plain
    /// click drops the picks and opens it as `click` does.
    func click(_ item: BoardItem, order: [String]) {
        switch PickClick(NSApp.currentEvent?.modifierFlags ?? []) {
        case .toggle: shell.picks.toggle(item.id)
        case .extend: shell.picks.extend(to: item.id, in: order)
        case .open:
            shell.picks.restart(at: item.id)
            shell.focus = item.id
            click(item.selection)
        }
    }

    /// A click on an item opens it beside the page, or closes it when it is open; the second click of a double-click
    /// opens it in its own window instead, so only one of the two shows.
    func click(_ item: Selection) {
        if NSApp.currentEvent?.clickCount == 2 {
            select(nil)
            openWindow(item)
        } else {
            select(selection == item ? nil : item)
        }
    }
}
