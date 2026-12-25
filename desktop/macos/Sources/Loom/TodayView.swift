import SwiftUI

/// Today: this Mac's health strip, then one headline, the asks oldest first with one open at a time, then what is being worked on, then what
/// finished today. The eye lands on the open ask; everything under it stays quiet.
struct TodayView: View {
    let model: TodayModel
    @State private var wide = false
    /// Whether the last ask is still leaving the list: the asks column stays until it has, so the work column never
    /// jumps under an ask still fading out. Arriving needs no wait: the data says it in the same frame.
    @State private var asksLeaving = false

    /// The asks and the work side by side, and the page width from which they fit with the column's margins.
    private static let sideBySideWidth = Metrics.column + Metrics.sideGap + Metrics.sideColumn
    private static let wideFrom = sideBySideWidth + Metrics.pageColumnMargins

    var body: some View {
        PageFrame(title: "Today", subtitle: Date().formatted(.dateTime.weekday(.wide).day().month(.wide))) {
            PresenceControl(model: model)
        } content: {
            VStack(alignment: .leading, spacing: 0) {
                ThrottleNote(model: model)
                page
            }
        }
    }

    @ViewBuilder
    private var page: some View {
        if let board = model.snapshot {
            ScrollViewReader { reader in
                ScrollView {
                    // Wide, what agents are on and what finished stand beside the asks, all in view at once; narrower,
                    // or with nothing to answer, they follow the headline in one column. One tree either way, so a
                    // width change keeps a half-typed reply and a picked answer.
                    let sideBySide = wide && (board.needsYouCount > 0 || asksLeaving)
                    let layout = sideBySide ? AnyLayout(HStackLayout(alignment: .top, spacing: Metrics.sideGap))
                                            : AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
                    VStack(alignment: .leading, spacing: 0) {
                        HealthStrip(model: model).padding(.bottom, 18)
                        layout {
                            asks(board).frame(width: sideBySide ? Metrics.column : nil)
                            work(board, narrow: sideBySide).frame(width: sideBySide ? Metrics.sideColumn : nil)
                                .padding(.top, sideBySide ? Metrics.sideColumnTop : 0)
                        }
                    }
                    .pageColumn(sideBySide ? Self.sideBySideWidth : Metrics.column)
                }
                .pageScroll()
                .onGeometryChange(for: Bool.self) { [wideFrom = Self.wideFrom] in $0.size.width >= wideFrom } action: { wide = $0 }
                .onChange(of: board.needsYouCount > 0) { had, has in asksLeaving = had && !has }
                // With no list of asks in this window, none is left to say it has gone.
                .onChange(of: board.owner) { _, owner in if !owner { asksLeaving = false } }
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
            ErrorState(title: "loom can’t read its data", reason: error) { await model.refresh() }
        } else {
            LoadingMark()
        }
    }

    private func asks(_ board: TodaySnapshot) -> some View {
        let needs = Need.all(board)
        return VStack(alignment: .leading, spacing: 0) {
            PageHeadline(title: headline(board), lead: lead(board, needs), stakes: board.owner ? held(needs) : nil)
            if board.owner {
                NeedList(model: model, needs: needs) { withMotion(Motion.close) { asksLeaving = false } }
                AnswerHistory(model: model)
            } else if let hidden = board.hidden {
                HiddenCard(hidden: hidden)
            }
        }
    }

    private func work(_ board: TodaySnapshot, narrow: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ItemSection(model: model, title: "Being worked on", items: model.agentItems.filter { $0.place == .workedOn },
                        none: "No agent is on an item right now.", narrow: narrow)
            // Nothing finished yet is no news: the heading comes with the first item that finishes.
            if !model.finishedToday.isEmpty {
                ItemSection(model: model, title: "Finished today", items: model.finishedToday,
                            none: "", finished: true, narrow: narrow)
            }
            if board.owner { TodayDigest(model: model, shownAsks: Set(needs(board))) }
            if let decided = board.decidedForYou, !decided.isEmpty { DecidedSection(lines: decided) }
        }
    }

    /// The asks Today already lists, so the digest never lists one twice.
    private func needs(_ board: TodaySnapshot) -> [String] { Need.all(board).map(\.id) }

    private func headline(_ board: TodaySnapshot) -> String {
        guard board.owner else { return "Today" }
        switch board.needsYouCount {
        case 0: return "Nothing needs you"
        case 1: return "1 thing needs you"
        case let n: return "\(n) things need you"
        }
    }

    /// What is at stake, not how to use the page: how long the oldest has waited; `held` says how many hold work back.
    private func lead(_ board: TodaySnapshot, _ needs: [Need]) -> String? {
        if !board.owner { return "Your asks show only in the window you open yourself." }
        guard !needs.isEmpty else { return "Agents ask here when they are stuck." }
        if let oldest = needs.compactMap(\.at).min() { return "Oldest \(age(oldest))" }
        return held(needs) == nil ? "The oldest comes first." : nil
    }

    /// How many asks are gates that hold work back, in the waits orange after the lead.
    private func held(_ needs: [Need]) -> String? {
        let gates = needs.filter { if case .ask(let ask) = $0.kind { ask.gate != nil } else { false } }.count
        return gates > 0 ? "\(gates) hold\(gates == 1 ? "s" : "") work back" : nil
    }
}

/// Full throttle's line while it is on, from Today's own read: agents settle what they can and the owner reads
/// their choices under Decided for you.
private struct ThrottleNote: View {
    let model: TodayModel

    var body: some View {
        if let line = model.snapshot?.throttleLine {
            Label(line, systemImage: "bolt.fill")
                .font(TextStyle.caption)
                .foregroundStyle(Ink.secondary)
                .help("To turn it off, run “loom throttle off” in Terminal.")
                .padding(.horizontal, 20)
                .padding(.bottom, 8)
        }
    }
}
