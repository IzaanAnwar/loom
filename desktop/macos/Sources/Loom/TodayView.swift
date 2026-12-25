import SwiftUI

/// Today: this Mac's health strip, then one headline, the asks oldest first with one open at a time, then what is being worked on, then what
/// finished today. The eye lands on the open ask; everything under it stays quiet.
struct TodayView: View {
    let model: TodayModel
    /// The page's width, to set the asks beside the work when both fit.
    @State private var width: CGFloat = 0
    /// Whether the last ask is still leaving the list: the asks column stays until it has, so the work column never
    /// jumps under an ask still fading out. Arriving needs no wait: the data says it in the same frame.
    @State private var asksLeaving = false
    /// An answer sent from the keyboard, waiting 10 seconds for Undo.
    /// The row H is holding, while its reason is asked.
    @State private var holding: Need?
    @State private var holdReason = ""

    /// Side by side from about 1000 pt, so the default window (1280 less the sidebar) shows the work beside the
    /// asks: the asks column gives up width down to what is left beside a narrower work column.
    private static let sideColumn: CGFloat = 300
    private static let wideFrom: CGFloat = 1000

    /// The asks column's width beside the work at this page width.
    private var asksWidth: CGFloat {
        min(Metrics.column, width - Metrics.pageColumnMargins - Metrics.sideGap - Self.sideColumn)
    }

    var body: some View {
        PageFrame(title: "Today", subtitle: Date().formatted(.dateTime.weekday(.wide).day().month(.wide))) {
            PresenceControl(model: model)
        } content: {
            VStack(alignment: .leading, spacing: 0) {
                ThrottleBar(model: model)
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
                    let sideBySide = width >= Self.wideFrom && (board.needsYouCount + board.fromSessions > 0 || asksLeaving)
                    let layout = sideBySide ? AnyLayout(HStackLayout(alignment: .top, spacing: Metrics.sideGap))
                                            : AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
                    VStack(alignment: .leading, spacing: 0) {
                        HealthStrip(model: model).padding(.bottom, 18)
                        layout {
                            asks(board).frame(width: sideBySide ? asksWidth : nil)
                            work(board, narrow: sideBySide).frame(width: sideBySide ? Self.sideColumn : nil)
                                .padding(.top, sideBySide ? Metrics.sideColumnTop : 0)
                        }
                    }
                    .pageColumn(sideBySide ? asksWidth + Metrics.sideGap + Self.sideColumn : Metrics.column)
                }
                .pageScroll()
                .modifier(NeedKeys(model: model, needs: board.owner ? Need.all(board) : [], holding: $holding))
                // An ordinary setting's Apply asks here, whether a click, a key or VoiceOver pressed it. The button acts
                // on the request it was shown for, so the sheet closing first can't lose it.
                .confirmationDialog(model.drafts.confirming?.choice.confirm?.title ?? "Apply?",
                                    isPresented: Binding(get: { model.drafts.confirming != nil },
                                                         set: { if !$0 { model.drafts.confirming = nil } }),
                                    presenting: model.drafts.confirming) { pending in
                    Button("Apply") { model.drafts.confirmed(pending) }
                    Button("Cancel", role: .cancel) {}
                } message: { pending in
                    Text(pending.choice.confirm?.message ?? "")
                }
                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
                .alert("Hold \(holding?.id ?? "it")", isPresented: Binding(get: { holding != nil }, set: { if !$0 { holding = nil } })) {
                    TextField("Why it must wait", text: $holdReason)
                    Button("Hold") { hold() }
                    Button("Cancel", role: .cancel) { holding = nil }
                } message: {
                    Text("Needs you shows it on hold with your reason, and no button, until you take it off.")
                }
                .onChange(of: board.needsYouCount + board.fromSessions > 0) { had, has in asksLeaving = had && !has }
                // With no list of asks in this window, none is left to say it has gone.
                .onChange(of: board.owner) { _, owner in if !owner { asksLeaving = false } }
                .onChange(of: model.wantedAsk, initial: true) { _, wanted in
                    guard let wanted else { return }
                    let need = Need.all(board).first { $0.id == wanted || $0.work == wanted }
                    if let need {
                        withMotion(Motion.fold) { model.openNeed = need.id }
                        model.drafts.choose(need.id)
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
                SendLaterBar(drafts: model.drafts)
                NeedsBulkBar(model: model, bulk: board.bulk)
                RanScripts(runs: board.ranScripts)
                NeedList(model: model, needs: needs) { withMotion(Motion.close) { asksLeaving = false } }
                if !needs.isEmpty { NeedKeysHint() }
                StaleFold(rows: board.staleRows)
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
        case 0 where board.fromSessions > 0: return "Nothing waits on your answer"
        case 0: return "Nothing needs you"
        case 1: return "1 thing needs you"
        case let n: return "\(n) things need you"
        }
    }

    /// What is at stake, not how to use the page: how much there is of each kind, and how long the oldest has
    /// waited; `held` says how many hold work back.
    private func lead(_ board: TodaySnapshot, _ needs: [Need]) -> String? {
        if !board.owner { return "Your asks show only in the window you open yourself." }
        guard !needs.isEmpty else { return "Agents ask here when they are stuck." }
        // loom's own section counts, so the lead adds up to the headline; sessions' questions and reviews after.
        let core = board.sections
        var parts = [(Need.Section.decide, core.decide), (.chores, core.chores), (.approve, core.approve)]
            .filter { $0.1 > 0 }
            .map { $0.0.heading($0.1) }
        if board.fromSessions > 0 { parts.append(Need.Section.room.heading(board.fromSessions)) }
        if let oldest = needs.compactMap(\.at).min() { parts.append("oldest \(age(oldest))") }
        if board.later > 0 { parts.append("\(board.later) put off") }
        return parts.joined(separator: " · ")
    }

    /// Puts the row H picked on hold with the reason typed.
    private func hold() {
        guard let need = holding, let board = model.snapshot else { return }
        let reason = holdReason.trimmingCharacters(in: .whitespacesAndNewlines)
        holding = nil
        holdReason = ""
        guard !reason.isEmpty else { model.notice = "A hold needs its reason"; return }
        let subject = need.row(in: board)?["kind"].string == "merge" ? need.row(in: board)?["pr_url"].string ?? need.id : need.id
        let args: JSON = ["subject": .string(subject), "on": .bool(true), "reason": .string(reason)]
        Task { await model.act(.needsYouHold, args, done: "\(need.id) is on hold") }
    }

    /// How many asks are gates that hold work back, in the waits orange after the lead.
    private func held(_ needs: [Need]) -> String? {
        let gates = needs.filter { if case .ask(let ask) = $0.kind { ask.gate != nil } else { false } }.count
        return gates > 0 ? "\(gates) hold\(gates == 1 ? "s" : "") work back" : nil
    }
}
/// Asks their askers didn't confirm are still needed: folded and quiet, out of the count, there if wanted.
private struct StaleFold: View {
    let rows: [JSON]

    var body: some View {
        if !rows.isEmpty {
            DisclosureGroup("Stale · \(rows.count)") {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(rows.map { "\($0["id"].text): \($0["what"].text)" }, id: \.self) { line in
                        Text(line).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(1)
                    }
                }
                .padding(.top, 4)
            }
            .font(TextStyle.callout)
            .foregroundStyle(Ink.secondary)
            .padding(.horizontal, 12)
            .padding(.top, 10)
            .help("Their askers didn't say they are still needed; they count nowhere")
        }
    }
}

/// Scripts the owner ran from Needs you that ended lately: the answer each gave its ask and its last lines.
private struct RanScripts: View {
    let runs: [JSON]

    var body: some View {
        if !runs.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(runs.enumerated()), id: \.offset) { _, run in
                    let failed = run["answer"].text != "Ran"
                    VStack(alignment: .leading, spacing: 4) {
                        Label("\(run["id"].text): \(run["answer"].text) · \(run["what"].text)",
                              systemImage: failed ? "xmark.octagon" : "checkmark.circle")
                            .font(TextStyle.callout)
                            .foregroundStyle(failed ? Ink.bad : Ink.secondary)
                        if let tail = run["tail"].string, !tail.isEmpty {
                            Text(tail)
                                .font(TextStyle.code)
                                .foregroundStyle(Ink.secondary)
                                .textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 10)
        }
    }
}
