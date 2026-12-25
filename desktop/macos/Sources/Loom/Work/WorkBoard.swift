import AppKit
import SwiftUI

/// The same groups as columns of cards; Not moving stays on the list. The columns share the width, centred once each
/// is as wide as it gets; a column shows as many cards as the window is tall and unfolds the rest in place. On the
/// plan, a card dropped on a column or before another card is planned there, and the column under the pointer lights
/// up. Arrows move the open card within and across columns, Return opens it in its own window, Esc closes the panel.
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

    var body: some View {
        let shown = self.shown
        let room = (size.width - 44 - Self.gap * CGFloat(max(shown.count - 1, 0))) / CGFloat(max(shown.count, 1))
        let column = min(max(Metrics.boardColumn.lowerBound, room), Metrics.boardColumn.upperBound)
        // Both ways always: a board that only scrolled down would be as wide as its columns, so when the panel took
        // room the page would push the sidebar out of the window instead of the columns scrolling.
        ScrollViewReader { reader in
        ScrollView([.horizontal, .vertical]) {
            // A row of stacks, not a lazy grid: a lazy grid gives each cell the height it guessed, which cut titles
            // that had room for another line.
            HStack(alignment: .top, spacing: Self.gap) {
                ForEach(shown) { group in
                    BoardColumn(model: model, group: group, limit: Self.fits(height: size.height), isOpen: opened.contains(group.id)) {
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
        .focusable()
        .focusEffectDisabled()
        .environment(\.holdsListFocus, true)
        .focused($focused)
        .onKeyPress(.downArrow) { move(.down) }
        .onKeyPress(.upArrow) { move(.up) }
        .onKeyPress(.rightArrow) { move(.right) }
        .onKeyPress(.leftArrow) { move(.left) }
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
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
        // An arrow to a card off screen brings it into view.
        .onChange(of: model.selection) { _, selection in
            if let selection { reader.scrollTo(selection) }
        }
        }
    }

    private var shown: [WorkGroup] { groups.filter { !$0.items.isEmpty || $0.lane != nil } }

    /// Opens the card an arrow points to among the cards each column shows.
    private func move(_ step: BoardStep) -> KeyPress.Result {
        let limit = Self.fits(height: size.height)
        let columns = shown.map { group in (opened.contains(group.id) ? group.items : Array(group.items.prefix(limit))).map(\.selection) }
        guard let next = step.next(from: model.selection, in: columns) else { return .ignored }
        model.select(next)
        return .handled
    }
}

/// An arrow on the board: up and down within a column, left and right to the same row of the next column with cards.
nonisolated enum BoardStep {
    case up, down, left, right

    /// The card to open next, from `current` in `columns`; the first card when none is open.
    func next<ID: Equatable>(from current: ID?, in columns: [[ID]]) -> ID? {
        guard let current, let column = columns.firstIndex(where: { $0.contains(current) }),
              let row = columns[column].firstIndex(of: current) else {
            return columns.first { !$0.isEmpty }?.first
        }
        switch self {
        case .up: return columns[column][max(row - 1, 0)]
        case .down: return columns[column][min(row + 1, columns[column].count - 1)]
        case .left, .right:
            let ahead = self == .right ? Array(columns[(column + 1)...]) : Array(columns[..<column].reversed())
            guard let target = ahead.first(where: { !$0.isEmpty }) else { return current }
            return target[min(row, target.count - 1)]
        }
    }
}

private struct BoardColumn: View {
    let model: TodayModel
    let group: WorkGroup
    /// How many cards it shows folded.
    let limit: Int
    let isOpen: Bool
    let open: () -> Void
    @State private var isTargeted = false

    private var empty: String {
        if model.shell.hasFilters { return "No matching items" }
        if group.lane != nil { return "Drag an item here to plan it" }
        return "Nothing here"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                if let place = group.place { StatusMark(place: place) }
                Text(group.title).fontWeight(.medium).foregroundStyle(Ink.secondary)
                Text("\(group.items.count)").foregroundStyle(Ink.quiet).monospacedDigit()
            }
            .frame(height: 34)
            .padding(.horizontal, 4)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(group.title), \(group.items.count) items")
            .accessibilityAddTraits(.isHeader)
            ForEach(isOpen ? group.items : Array(group.items.prefix(limit))) { item in
                WorkCard(model: model, item: item, finished: group.isFinished,
                         selected: model.selection == item.selection)
                    .id(item.selection)
                    .plansDrop(model, on: group.lane, before: item.id)
                    .transition(.opacity.animation(Motion.swap))
            }
            if !isOpen && group.items.count > limit {
                ListRow(action: open) {
                    Image(systemName: "chevron.down").font(Glyph.disclosure).foregroundStyle(Ink.quiet)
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
        // A drop target's wash lies under its words, so quiet words step up as on a hovered row.
        .environment(\.rowLifted, isTargeted)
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

    /// When it finished, or how long it has been in its step; an open ask says its own age in its chip instead.
    private var time: String {
        if item.ask != nil && !finished { return "" }
        return finished ? item.finishedAt.map { FinishedDay.when($0, now: .now, calendar: .current) } ?? "" : item.since.map { age($0) } ?? ""
    }

    var body: some View {
        Button { model.click(item.selection) } label: {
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
                        Text(model.repoNames[repo] ?? repo).foregroundStyle(Ink.quiet).lineLimit(1).layoutPriority(-1)
                    }
                    Spacer(minLength: 4)
                    if let pr = item.pr {
                        ViewThatFits(in: .horizontal) { PullRequestMark(pr: pr); PullRequestMark(pr: pr, showsNumber: false) }
                    }
                    if item.ask != nil { AskChip(since: model.oldestAskByItem[item.id]?.at).layoutPriority(1) }
                    if !time.isEmpty { Text(time).foregroundStyle(Ink.quiet).monospacedDigit() }
                }
                .font(TextStyle.callout)
            }
        }
        .buttonStyle(.card(selected: selected))
        .environment(\.selectionIsFocus, true)
        .accessibilityLabel(item.spoken(finished: finished, showsAgent: true, now: .now))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: "Open in New Window") { model.openWindow(item.selection) }
        .overlay(alignment: .leading) {
            if let hue = item.exceptionHue {
                Capsule().fill(hue).frame(width: 3).padding(.vertical, 10).padding(.leading, 4).allowsHitTesting(false)
            }
        }
        .help(item.tooltip)
        .draggable(item.id) { DragCard(title: item.short) }
        .contextMenu { ItemMenu(model: model, item: item) }
    }
}
