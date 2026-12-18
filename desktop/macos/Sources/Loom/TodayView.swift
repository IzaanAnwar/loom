import AppKit
import SwiftUI

/// Today: one headline, the asks oldest first with one open at a time, then what is being worked on, then what
/// finished today. The eye lands on the open ask; everything under it stays quiet.
struct TodayView: View {
    let model: TodayModel

    var body: some View {
        PageFrame(title: "Today", subtitle: Date().formatted(.dateTime.weekday(.wide).day().month(.wide))) { page }
    }

    @ViewBuilder
    private var page: some View {
        if let board = model.snapshot {
            ScrollViewReader { reader in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        PageHeadline(title: headline(board), lead: lead(board))
                        if board.owner {
                            NeedList(model: model, needs: Need.all(board))
                        } else if let hidden = board.hidden {
                            HiddenCard(hidden: hidden)
                        }
                        ItemSection(model: model, title: "Being worked on", items: model.agents.filter { $0.place == .workedOn }.map(BoardItem.init),
                                    none: "No agent is on an item right now.")
                        ItemSection(model: model, title: "Finished today", items: board.doneToday.map(BoardItem.init),
                                    none: "Nothing has finished yet today.", finished: true)
                    }
                    .pageColumn()
                }
                .pageScroll()
                .onChange(of: model.wantedAsk, initial: true) { _, wanted in
                    guard let wanted else { return }
                    let need = Need.all(board).first { $0.id == wanted || $0.work == wanted }
                    if let need {
                        withMotion(Motion.fold) { model.openNeed = need.id }
                        reader.scrollTo(need.id, anchor: .top)
                    } else {
                        model.notice = "That ask is no longer open"
                    }
                    model.wantedAsk = nil
                }
            }
        } else if let error = model.error {
            ErrorState(title: "Can’t open Loom", reason: error) { await model.refresh() }
        } else {
            LoadingMark()
        }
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
        return board.needsYouCount > 0 ? "The oldest comes first. Open one, pick an answer, send it." : "Agents ask here when they are stuck."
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

/// The asks, one open at a time. One loom accepted leaves in two steps: its content fades in 120 ms, then the gap
/// closes over 240 ms and the page under it moves up with it; the next ask opens as it does. A newer change cancels
/// the steps still to come, and the list then shows what is open now.
struct NeedList: View {
    let model: TodayModel
    let needs: [Need]
    /// What the list draws: the open asks, plus those just answered while they leave.
    @State private var shown: [Need] = []
    @State private var fading: Set<String> = []
    @State private var closing: Set<String> = []
    @State private var leaving: Task<Void, Never>?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(shown) { need in
                NeedRow(model: model, need: need, isFirst: need.id == needs.first?.id)
                    .opacity(fading.contains(need.id) ? 0 : 1)
                    .frame(height: closing.contains(need.id) ? 0 : nil, alignment: .top)
                    .clipped()
                    .allowsHitTesting(!fading.contains(need.id))
                    .id(need.id)
                    .transition(.reducible(.opacity))
            }
        }
        .onChange(of: needs.map(\.id), initial: true) { _, ids in update(ids) }
    }

    private func update(_ ids: [String]) {
        leaving?.cancel()
        let gone = shown.map(\.id).filter { !ids.contains($0) }
        let next = model.openNeed.map(ids.contains) == true ? model.openNeed : ids.first
        guard !shown.isEmpty else {
            // The first look: everything is simply there.
            shown = needs
            model.openNeed = next
            return
        }
        guard !gone.isEmpty else {
            withMotion(Motion.fold) {
                shown = needs
                fading = []
                closing = []
                model.openNeed = next
            }
            return
        }
        // Keep each answered ask where it was while it leaves.
        var merged = needs
        for (index, need) in shown.enumerated() where gone.contains(need.id) { merged.insert(need, at: min(index, merged.count)) }
        shown = merged
        withAnimation(Motion.reduced ? Motion.fade : .easeOut(duration: 0.12)) { fading.formUnion(gone) }
        leaving = Task {
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled else { return }
            withMotion(Motion.close) {
                closing.formUnion(gone)
                model.openNeed = next
            }
            try? await Task.sleep(for: .milliseconds(260))
            guard !Task.isCancelled else { return }
            shown = needs
            fading.subtract(gone)
            closing.subtract(gone)
        }
    }
}

/// One ask: a dot, its short name, who asked and how long ago. Open, it is a raised card with everything to answer
/// it; the card grows and its contents are revealed as it does.
private struct NeedRow: View {
    let model: TodayModel
    let need: Need
    let isFirst: Bool

    private var isOpen: Bool { model.openNeed == need.id }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withMotion(Motion.fold) { model.openNeed = isOpen ? nil : need.id }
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
                .frame(height: 42)
                .contentShape(Rectangle())
            }
            .buttonStyle(.row(selected: false))
            .help(need.short)
            .accessibilityLabel("\(need.short), from \(need.from ?? "loom")")
            .accessibilityValue(isOpen ? "open" : "closed")
            .accessibilityHint(isOpen ? "Closes it" : "Opens it to answer")
            if isOpen {
                content
                    .padding(.leading, 35)
                    .padding(.trailing, 14)
                    .padding(.top, 2)
                    .padding(.bottom, 14)
                    // Closing content is gone in 100 ms, well before the card has closed round it.
                    .transition(.asymmetric(insertion: .reducible(.opacity), removal: .opacity.animation(.easeOut(duration: 0.1))))
            }
        }
        // The fill and the outline belong to the card that clips: as it grows or closes, they follow its edge.
        .background(shape.fill(Ink.card).opacity(isOpen ? 1 : 0))
        .overlay(shape.strokeBorder(Ink.line).opacity(isOpen ? 1 : 0))
        .clipShape(shape)
    }

    @ViewBuilder
    private var content: some View {
        switch need.kind {
        case .ask(let ask): AskCard(ask: ask, model: model, isFirst: isFirst, inList: true)
        case .question(let message): QuestionCard(message: message, model: model, inList: true)
        case .review(let review):
            HStack(spacing: 10) {
                if let number = review.number { Text("#\(String(number))").foregroundStyle(Ink.tertiary) }
                if let ci = review.ci { Text(ci == "failure" ? "Checks failed" : ci == "success" ? "Checks passed" : "Checks running")
                    .foregroundStyle(ci == "failure" ? Ink.bad : Ink.tertiary) }
                Spacer(minLength: 8)
                Link(destination: review.url) { Label("Open the Pull Request", systemImage: "arrow.up.right") }
                    .buttonStyle(.secondary)
            }
            .font(TextStyle.body)
        }
    }
}

/// A section of item lines under a small grey label.
struct ItemSection: View {
    let model: TodayModel
    let title: String
    let items: [BoardItem]
    let none: String
    var finished = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionLabel(title)
            if items.isEmpty {
                Text(none).foregroundStyle(Ink.tertiary).padding(.horizontal, 12).padding(.vertical, 10)
            }
            ForEach(items) { item in ItemLine(model: model, item: item, finished: finished) }
        }
        .motion(Motion.fold, value: items.map(\.id))
    }
}

/// One item as a line that opens it in the panel beside the page; the second click of a double-click opens it in its
/// own window instead, so only one of the two happens.
struct ItemLine: View {
    let model: TodayModel
    let item: BoardItem
    var finished = false

    var body: some View {
        Button(action: open) {
            WorkRow(model: model, item: item, finished: finished)
                .padding(.horizontal, 12)
                .frame(height: 38)
                .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: model.selection == item.selection))
        .contextMenu { ItemMenu(model: model, item: item) }
        .transition(.opacity)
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
