import SwiftUI

/// Today: one headline, the asks oldest first with one open at a time, then what is being worked on, then what
/// finished today.
struct TodayView: View {
    let model: TodayModel

    var body: some View {
        PageFrame(title: "Today", subtitle: Date().formatted(.dateTime.weekday(.wide).day().month(.wide))) { page }
    }

    private var page: some View {
        Group {
            if let board = model.snapshot {
                ScrollViewReader { reader in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            Text(headline(board)).font(.system(size: 22, weight: .semibold)).tracking(-0.33).foregroundStyle(Ink.label)
                                .padding(.bottom, 3)
                            Text(lead(board)).foregroundStyle(Ink.secondary).padding(.bottom, 22)
                            if board.owner {
                                NeedList(model: model, needs: Need.all(board))
                            } else if let hidden = board.hidden {
                                HiddenCard(hidden: hidden)
                            }
                            ItemSection(model: model, title: "Being worked on", items: model.agentItems.filter { $0.place == .workedOn },
                                        none: "No agent is on an item right now.")
                            ItemSection(model: model, title: "Finished today", items: board.doneToday.map(BoardItem.init),
                                        none: "Nothing finished yet today.", finished: true)
                        }
                        .padding(.horizontal, 20)
                        .padding(.vertical, 22)
                        .frame(maxWidth: 760, alignment: .leading)
                        .frame(maxWidth: .infinity)
                    }
                    .onChange(of: model.wantedAsk, initial: true) { _, wanted in
                        guard let wanted else { return }
                        let need = Need.all(board).first { $0.id == wanted || $0.work == wanted }
                        if let need {
                            model.openNeed = need.id
                            reader.scrollTo(need.id, anchor: .top)
                        } else {
                            model.notice = "That ask is no longer open"
                        }
                        model.wantedAsk = nil
                    }
                }
            } else if let error = model.error {
                ContentUnavailableView("Can’t open Loom", systemImage: "exclamationmark.triangle", description: Text(error))
            } else {
                LoadingMark()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func headline(_ board: TodaySnapshot) -> String {
        guard board.owner else { return "Today" }
        switch board.needsYouCount {
        case 0: return "Nothing needs you"
        case 1: return "1 thing needs you"
        case let n: return "\(n) things need you"
        }
    }

    private func lead(_ board: TodaySnapshot) -> String {
        if !board.owner { return "Your asks show only in the window you open yourself." }
        return board.needsYouCount > 0 ? "The oldest comes first. Open one, pick an answer, send it." : "Agents will ask here when they are stuck."
    }
}

/// Something waiting on the owner: an ask, a session's question, or a review.
struct Need: Identifiable {
    enum Kind {
        case ask(Ask)
        case question(RoomAsk)
        case review(ReviewLink)
    }

    let kind: Kind

    var id: String {
        switch kind {
        case .ask(let ask): ask.id
        case .question(let message): message.id
        case .review(let review): review.url.absoluteString
        }
    }

    var short: String {
        switch kind {
        case .ask(let ask): ask.short
        case .question(let message): message.short ?? message.text
        case .review(let review): "Review \(review.title ?? review.url.lastPathComponent)"
        }
    }

    var from: String? {
        switch kind {
        case .ask(let ask): ask.asker
        case .question(let message): message.fromName
        case .review: nil
        }
    }

    var at: Date? {
        switch kind {
        case .ask(let ask): ask.openedAt
        case .question(let message): message.at.loomDate
        case .review(let review): review.openedAt?.loomDate
        }
    }

    /// The item it is about.
    var work: String? {
        switch kind {
        case .ask(let ask): ask.workID
        case .question(let message): message.work
        case .review: nil
        }
    }

    /// Everything waiting on the owner, the oldest first.
    static func all(_ board: TodaySnapshot) -> [Need] {
        let needs = board.cards.map { Need(kind: .ask(Ask(card: $0))) } + board.asks.map { Need(kind: .question($0)) }
            + board.reviews.map { Need(kind: .review($0)) }
        return needs.sorted { ($0.at ?? .distantFuture) < ($1.at ?? .distantFuture) }
    }
}

/// The asks, one open at a time. One loom accepted fades and the rest close up; the next one opens.
struct NeedList: View {
    let model: TodayModel
    let needs: [Need]

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(needs) { need in
                NeedRow(model: model, need: need, isFirst: need.id == needs.first?.id)
                    .id(need.id)
                    .transition(.opacity)
            }
        }
        .animation(Motion.fold, value: needs.map(\.id))
        .onChange(of: needs.map(\.id), initial: true) { _, ids in
            if model.openNeed.map(ids.contains) != true { model.openNeed = ids.first }
        }
    }
}

/// One ask: its short name, who asked and how long ago; open, everything to answer it.
private struct NeedRow: View {
    let model: TodayModel
    let need: Need
    let isFirst: Bool
    @State private var isHovered = false

    private var isOpen: Bool { model.openNeed == need.id }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(Motion.fold) { model.openNeed = isOpen ? nil : need.id }
            } label: {
                HStack(spacing: 11) {
                    Circle().fill(Ink.ask).frame(width: 7, height: 7).padding(.horizontal, 4.5)
                    Text(need.short).fontWeight(.medium).foregroundStyle(Ink.label).fadesOut()
                    Text([need.from, need.at.map(age)].compactMap { $0 }.joined(separator: ", "))
                        .font(.system(size: 12)).foregroundStyle(Ink.tertiary).fixedSize()
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Ink.tertiary)
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                }
                .padding(.horizontal, 12)
                .frame(minHeight: 42)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(need.short)
            .accessibilityLabel("\(need.short), from \(need.from ?? "loom")")
            .accessibilityValue(isOpen ? "open" : "closed")
            if isOpen {
                content
                    .padding(.leading, 35)
                    .padding(.trailing, 14)
                    .padding(.bottom, 14)
                    .transition(.opacity)
            }
        }
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(isOpen ? Ink.card : isHovered ? Ink.fill.opacity(0.5) : .clear))
        .overlay { if isOpen { RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Ink.line) } }
        .onHover { isHovered = $0 }
        .animation(Motion.hover, value: isHovered)
    }

    @ViewBuilder
    private var content: some View {
        switch need.kind {
        case .ask(let ask): AskCard(ask: ask, model: model, isFirst: isFirst, inList: true)
        case .question(let message): QuestionCard(message: message, model: model, inList: true)
        case .review(let review):
            HStack(spacing: 10) {
                if let number = review.number { Text("#\(String(number))").foregroundStyle(Ink.tertiary) }
                ToneChip(ci: review.ci)
                Link("Open the Pull Request", destination: review.url)
            }
        }
    }
}

/// A section of item lines under a small heading.
struct ItemSection: View {
    let model: TodayModel
    let title: String
    let items: [BoardItem]
    let none: String
    var finished = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.tertiary)
                .padding(.horizontal, 10).padding(.top, 24).padding(.bottom, 6)
                .accessibilityAddTraits(.isHeader)
            if items.isEmpty {
                Text(none).foregroundStyle(Ink.tertiary).padding(.horizontal, 12).padding(.vertical, 10)
            }
            ForEach(items) { item in ItemLine(model: model, item: item, finished: finished) }
        }
    }
}

/// One item as a line that opens it beside the page.
struct ItemLine: View {
    let model: TodayModel
    let item: BoardItem
    var finished = false

    var body: some View {
        Button {
            model.select(model.selection == item.selection ? nil : item.selection)
        } label: {
            WorkRow(model: model, item: item, finished: finished)
        }
        .buttonStyle(RowPress(isSelected: model.selection == item.selection))
        .contextMenu { ItemMenu(model: model, item: item) }
    }
}

/// A line's surface: a fill while hovered, a deeper one while pressed or open.
struct RowPress: ButtonStyle {
    let isSelected: Bool
    @State private var isHovered = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, 10)
            .frame(minHeight: 38)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(isSelected || configuration.isPressed ? Ink.fill : isHovered ? Ink.fill.opacity(0.5) : .clear))
            .contentShape(Rectangle())
            .onHover { isHovered = $0 }
            .animation(Motion.hover, value: isHovered)
            .animation(Motion.press, value: configuration.isPressed)
    }
}

/// A timeline's mark: a small circle whose icon and colour say what kind of fact it was.
struct TimelineMark: View {
    let tone: String

    var body: some View {
        let (symbol, fg, bg): (String, Color, Color) = switch tone {
        case "ok": ("checkmark", Ink.ok, Ink.okFill)
        case "bad": ("xmark", Ink.bad, Ink.badFill)
        case "merged": ("arrow.triangle.merge", Ink.merged, Ink.mergedFill)
        case "ask": ("exclamationmark", Ink.ask, Ink.askFill)
        case "stage": ("arrow.right", Ink.accent, Ink.accentFill)
        default: ("circle.fill", Ink.secondary, Ink.fill)
        }
        Image(systemName: symbol)
            .font(.system(size: symbol == "circle.fill" ? 4 : 8, weight: .bold))
            .foregroundStyle(fg)
            .frame(width: 18, height: 18)
            .background(Circle().fill(bg))
            .accessibilityHidden(true)
    }
}

extension AgentCard.PullRequest {
    /// "#418 CI passed", "#415 merged".
    var words: String {
        if state == "merged" { return "#\(number) merged" }
        switch ci {
        case "success": return "#\(number) CI passed"
        case "failure": return "#\(number) CI failed"
        case "pending": return "#\(number) CI running"
        default: return "#\(number)"
        }
    }

    var tone: Tone {
        if state == "merged" { return .merged }
        switch ci {
        case "success": return .ok
        case "failure": return .bad
        default: return .neutral
        }
    }
}
