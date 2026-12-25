import AppKit
import SwiftUI

/// The same groups as columns of cards; Not moving stays on the list. The columns share the width, centred once each
/// is as wide as it gets; a column shows as many cards as the window is tall and unfolds the rest in place. On the
/// plan, a card dropped on a column or before another card is planned there, and the column under the pointer lights
/// up.
struct WorkBoard: View {
    let model: TodayModel
    let groups: [WorkGroup]
    @State private var size: CGSize = .zero
    @State private var opened: Set<String> = []
    @FocusState private var focused: Bool

    private static let gap: CGFloat = 18
    /// A one-line card and the gap under it, the most a column is sure to hold; never fewer than six.
    private static let card: CGFloat = 82
    private static let top: CGFloat = 12
    private static let bottom: CGFloat = 40
    /// A column's heading and the gap under it.
    private static let heading: CGFloat = 52

    /// How many cards a column shows before Show More: as many as fit under its heading in the window.
    static func fits(height: CGFloat) -> Int { max(6, Int((height - top - bottom - heading) / card)) }

    /// The cards each column shows, left to right: what the arrow keys move over and ⇧-click runs across.
    private func columns(_ shown: [WorkGroup]) -> [[String]] {
        let limit = Self.fits(height: size.height)
        return shown.map { group in (opened.contains(group.id) ? group.items : Array(group.items.prefix(limit))).map(\.id) }
    }

    var body: some View {
        let shown = groups.filter { !$0.items.isEmpty || $0.lane != nil }
        let columns = columns(shown)
        let room = (size.width - 44 - Self.gap * CGFloat(max(shown.count - 1, 0))) / CGFloat(max(shown.count, 1))
        let column = min(max(Metrics.boardColumn.lowerBound, room), Metrics.boardColumn.upperBound)
        // Both ways always: a board that only scrolled down would be as wide as its columns, so when the panel took
        // room the page would push the sidebar out of the window instead of the columns scrolling.
        ScrollView([.horizontal, .vertical]) {
            // A row of stacks, not a lazy grid: a lazy grid gives each cell the height it guessed, which cut titles
            // that had room for another line.
            HStack(alignment: .top, spacing: Self.gap) {
                ForEach(shown) { group in
                    BoardColumn(model: model, group: group, limit: Self.fits(height: size.height), isOpen: opened.contains(group.id),
                                order: columns.flatMap { $0 }, showsFocus: focused) {
                        withMotion(Motion.fold) { _ = opened.insert(group.id) }
                    }
                    .frame(width: column)
                }
            }
            .padding(.horizontal, 22)
            .padding(.top, Self.top)
            .padding(.bottom, Self.bottom)
            // As wide as the page at least, so a row narrower than the page sits in its middle.
            .frame(minWidth: size.width)
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        .pageScroll()
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
        .focusable()
        .focusEffectDisabled()
        .focused($focused)
        .onKeyPress(.upArrow) { step(.up, columns) }
        .onKeyPress(.downArrow) { step(.down, columns) }
        .onKeyPress(.leftArrow) { step(.left, columns) }
        .onKeyPress(.rightArrow) { step(.right, columns) }
        .onKeyPress(.return) {
            guard let id = model.shell.focus, let item = model.boardItems.first(where: { $0.id == id }) else { return .ignored }
            model.select(item.selection)
            return .handled
        }
        .onKeyPress(.space) {
            guard let id = model.shell.focus else { return .ignored }
            model.shell.picks.toggle(id)
            return .handled
        }
        .onKeyPress(.escape) {
            if !model.shell.picks.isEmpty { model.shell.picks.clear() } else if model.selection != nil { model.select(nil) } else { return .ignored }
            return .handled
        }
        // The board takes the keyboard when clicked or tabbed to, never on its own: the sidebar or search keeps it.
        .accessibilityHint("Arrow keys move between cards, Return opens one, Space picks it")
    }

    private func step(_ direction: BoardKeys.Direction, _ columns: [[String]]) -> KeyPress.Result {
        guard let next = BoardKeys.move(from: model.shell.focus, direction, columns: columns) else { return .ignored }
        model.shell.focus = next
        return .handled
    }
}

private struct BoardColumn: View {
    let model: TodayModel
    let group: WorkGroup
    /// How many cards it shows folded.
    let limit: Int
    let isOpen: Bool
    /// Every card the board shows, in order, for ⇧-click.
    let order: [String]
    /// The board has the keyboard: the focused card shows its ring.
    let showsFocus: Bool
    let open: () -> Void
    @State private var isTargeted = false

    private var empty: String {
        if model.shell.hasFilters { return "No matching items" }
        if group.lane != nil { return "Drag an item here to plan it" }
        return "Nothing here"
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
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(group.title), \(group.items.count) items")
            .accessibilityAddTraits(.isHeader)
            ForEach(isOpen ? group.items : Array(group.items.prefix(limit))) { item in
                WorkCard(model: model, item: item, finished: group.isFinished,
                         selected: model.selection == item.selection, order: order,
                         focused: showsFocus && model.shell.focus == item.id)
                    .plansDrop(model, on: group.lane, before: item.id)
                    .transition(.opacity.animation(Motion.swap))
            }
            if !isOpen && group.items.count > limit {
                ListRow(action: open) {
                    Image(systemName: "chevron.down").font(Glyph.disclosure).foregroundStyle(Ink.tertiary)
                    Text("Show \(group.items.count - limit) More").foregroundStyle(Ink.secondary)
                    Spacer(minLength: 0)
                }
                // Gone in the click's frame: the cards that take its place never fade in under it.
                .transition(.identity)
            }
            if group.items.isEmpty {
                EmptyState.line(empty).padding(.horizontal, 6).padding(.top, 2)
            }
        }
        .padding(6)
        // A lane under the cards, so white cards never sit straight on a white page.
        .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(Ink.lane))
        .overlay(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(isTargeted ? Ink.hover : .clear).allowsHitTesting(false))
        .motion(Motion.hover, value: isTargeted)
        .plansDrop(model, on: group.lane, before: nil) { isTargeted = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(group.title), \(group.items.count)")
    }
}

/// A card: the short name, then who is on it, its repo, its PR with its checks, and how long it has been where it is;
/// a thin edge only when it waits on you or its checks failed. The same parts in the same places on every card, and
/// one tooltip for all of them.
private struct WorkCard: View {
    let model: TodayModel
    let item: BoardItem
    /// On the Finished grouping: the card says when it finished, not how long it was in its last step.
    let finished: Bool
    let selected: Bool
    let order: [String]
    /// The arrow keys are on it.
    let focused: Bool

    private var picked: Bool { model.shell.picks.contains(item.id) }

    /// When it finished, or how long it has been in its step; an open ask says its own age in its chip instead.
    private var time: String {
        if item.ask != nil && !finished { return "" }
        return finished ? item.finishedAt.map { FinishedDay.when($0, now: .now, calendar: .current) } ?? "" : item.since.map { age($0) } ?? ""
    }

    var body: some View {
        Button { model.click(item, order: order) } label: {
            VStack(alignment: .leading, spacing: 8) {
                Text(item.short)
                    .foregroundStyle(Ink.label)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 6) {
                    if let health = item.health { AgentMark(name: health.session, state: health.state, minutes: health.minutes, size: 16) }
                    // Short of room the repo gives way first, then the PR; a failed check and the ask stay whole.
                    if let repo = item.repo {
                        Text(model.repoNames[repo] ?? repo).foregroundStyle(Ink.tertiary).lineLimit(1).layoutPriority(-1)
                    }
                    Spacer(minLength: 4)
                    if let pr = item.pr {
                        ViewThatFits(in: .horizontal) { PullRequestMark(pr: pr); PullRequestMark(pr: pr, showsNumber: false) }
                    }
                    if item.ask != nil { AskChip(since: model.oldestAskByItem[item.id]?.at).layoutPriority(1) }
                    if !time.isEmpty { Text(time).foregroundStyle(Ink.tertiary).monospacedDigit() }
                }
                .font(TextStyle.callout)
            }
        }
        // Open is the accent edge, a pick is a fill with a check, and the keyboard's place is the system focus ring
        // outside the card: each reads apart from the others, and together.
        .buttonStyle(.card(selected: selected))
        .overlay {
            if picked {
                RoundedRectangle(cornerRadius: Radius.card, style: .continuous).fill(Ink.selected).allowsHitTesting(false)
            }
        }
        .overlay(alignment: .topTrailing) { if picked { PickMark().padding(6) } }
        .overlay {
            if focused {
                RoundedRectangle(cornerRadius: Radius.card + 3, style: .continuous)
                    .strokeBorder(Color(nsColor: .keyboardFocusIndicatorColor), lineWidth: 3)
                    .padding(-4)
                    .allowsHitTesting(false)
            }
        }
        .accessibilityLabel([picked ? "Picked" : nil, item.spoken(finished: finished, showsAgent: true, now: .now)].compactMap { $0 }
            .joined(separator: ", "))
        .accessibilityAddTraits(selected || picked ? .isSelected : [])
        .accessibilityAction(named: "Open in New Window") { model.openWindow(item.selection) }
        .accessibilityAction(named: picked ? "Unpick" : "Pick") { model.shell.picks.toggle(item.id) }
        .overlay(alignment: .leading) {
            if let hue = item.exceptionHue {
                Capsule().fill(hue).frame(width: 3).padding(.vertical, 9).padding(.leading, 3).allowsHitTesting(false)
            }
        }
        .help(item.tooltip)
        .draggable(item.id) { DragCard(title: item.short) }
        .contextMenu { ItemMenu(model: model, item: item) }
    }
}
