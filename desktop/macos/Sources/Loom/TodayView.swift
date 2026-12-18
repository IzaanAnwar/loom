import SwiftUI

/// Today: one headline, the asks oldest first with one open at a time, then what is being worked on, then what
/// finished today. The eye lands on the open ask; everything under it stays quiet.
struct TodayView: View {
    let model: TodayModel
    @State private var wide = false

    /// The page width from which the asks and the work stand side by side.
    private static let wideFrom = Metrics.column + Metrics.sideGap + Metrics.sideColumn + 44

    var body: some View {
        PageFrame(title: "Today", subtitle: Date().formatted(.dateTime.weekday(.wide).day().month(.wide))) { page }
    }

    @ViewBuilder
    private var page: some View {
        if let board = model.snapshot {
            ScrollViewReader { reader in
                ScrollView {
                    // Wide, what agents are on and what finished stand beside the asks, all in view at once; narrower,
                    // they follow them.
                    if wide {
                        HStack(alignment: .top, spacing: Metrics.sideGap) {
                            asks(board).frame(width: Metrics.column)
                            work(board).frame(width: Metrics.sideColumn).padding(.top, 58)
                        }
                        .padding(.top, 22)
                        .padding(.bottom, 60)
                        .padding(.horizontal, 22)
                        .frame(maxWidth: .infinity)
                    } else {
                        VStack(alignment: .leading, spacing: 0) {
                            asks(board)
                            work(board)
                        }
                        .pageColumn()
                    }
                }
                .pageScroll()
                .onGeometryChange(for: Bool.self) { $0.size.width >= Self.wideFrom } action: { wide = $0 }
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

    private func asks(_ board: TodaySnapshot) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            PageHeadline(title: headline(board), lead: lead(board))
            if board.owner {
                NeedList(model: model, needs: Need.all(board))
            } else if let hidden = board.hidden {
                HiddenCard(hidden: hidden)
            }
        }
    }

    private func work(_ board: TodaySnapshot) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ItemSection(model: model, title: "Being worked on", items: model.agentItems.filter { $0.place == .workedOn },
                        none: "No agent is on an item right now.")
            ItemSection(model: model, title: "Finished today", items: board.doneToday.map(BoardItem.init),
                        none: "Nothing has finished yet today.", finished: true)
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
