import SwiftUI

/// Today: what needs the owner first, complete and answerable; then what moved and what is in flight.
struct TodayView: View {
    let model: TodayModel

    var body: some View {
        VStack(spacing: 0) {
            PageToolbar(model: model, title: "Today", subtitle: Date().formatted(.dateTime.weekday(.wide).day().month(.wide))) {
                Spacer()
                PanelToggle(model: model)
            }
            Group {
                if let board = model.snapshot {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            TodayHeader(board: board)
                                .padding(.horizontal, Gap.page)
                                .padding(.top, 22)
                                .padding(.bottom, 8)
                            ViewThatFits(in: .horizontal) {
                                HStack(alignment: .top, spacing: 28) {
                                    NeedsYouColumn(board: board, model: model).frame(minWidth: 480, maxWidth: .infinity)
                                    TodaySide(board: board, model: model).frame(minWidth: 320, maxWidth: 400)
                                }
                                VStack(alignment: .leading, spacing: 28) {
                                    NeedsYouColumn(board: board, model: model)
                                    TodaySide(board: board, model: model)
                                }
                            }
                            .padding(.horizontal, Gap.page)
                            .padding(.top, 16)
                            .padding(.bottom, Gap.page)
                        }
                        .frame(maxWidth: 1240, alignment: .leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                } else if let error = model.error {
                    ContentUnavailableView("Can’t open Loom", systemImage: "exclamationmark.triangle", description: Text(error))
                } else {
                    ProgressView("Opening Loom").frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// The page title says the count; one line under it says what makes it up.
private struct TodayHeader: View {
    let board: TodaySnapshot

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).largeTitleStyle().foregroundStyle(Ink.label)
            Text(summary).font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var title: String {
        guard board.owner else { return "Today" }
        switch board.needsYouCount {
        case 0: return "Nothing needs you"
        case 1: return "1 thing needs you"
        case let n: return "\(n) things need you"
        }
    }

    private var summary: String {
        var parts: [String] = []
        if board.owner {
            let asks = board.cards.count + board.asks.count
            if asks > 0 { parts.append(plural(asks, "ask") + " from your sessions") }
            if !board.reviews.isEmpty { parts.append(plural(board.reviews.count, "review")) }
        }
        var line = parts.isEmpty ? "" : parts.joined(separator: " and ") + ". "
        line += "\(plural(board.doneToday.count, "item")) finished today, and \(board.inProgress.count) in flight."
        return line
    }
}

/// Needs you: gates first, then the oldest asks, each in full with its answer; then the session questions, the
/// reviews and anything blocked.
private struct NeedsYouColumn: View {
    let board: TodaySnapshot
    let model: TodayModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHead(title: "Needs you", count: board.owner ? board.needsYouCount : nil) {
                if board.owner && board.needsYouCount > 1 {
                    Text("Gates first, then oldest").font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                }
            }
            if board.owner {
                if board.needsYouCount == 0 && board.blocked.isEmpty {
                    Text("Nothing waits on you. New asks from your sessions show here first.")
                        .font(TextStyle.body).foregroundStyle(Ink.secondary)
                        .padding(.vertical, 6)
                }
                ForEach(Ask.ordered(board.cards)) { ask in
                    AskCard(ask: ask, model: model)
                        .transition(.asymmetric(insertion: .opacity, removal: .opacity.combined(with: .scale(scale: 0.98, anchor: .top))))
                }
                ForEach(board.asks) { message in QuestionCard(message: message, model: model) }
                if !board.reviews.isEmpty { ReviewsGroup(reviews: board.reviews) }
            } else {
                Label("Your decisions are hidden in this window.", systemImage: "lock")
                    .font(TextStyle.body).foregroundStyle(Ink.secondary)
            }
            if !board.blocked.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    MiniHead(title: "Blocked", count: board.blocked.count)
                    ForEach(board.blocked) { card in TodayRow(card: card, model: model) }
                }
                .padding(.horizontal, 6)
                .padding(.bottom, 4)
                .surface(Radius.group)
            }
        }
        .animation(.easeOut(duration: 0.24), value: board.cards.map { $0["id"].text })
    }
}

/// The right column: today's items and what is in progress.
private struct TodaySide: View {
    let board: TodaySnapshot
    let model: TodayModel

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            list("Today’s items", board.today)
            list("In flight", board.inProgress)
            list("Done today", board.doneToday)
            ForEach(board.warnings, id: \.self) { warning in Banner(title: warning, detail: nil) }
        }
    }

    private func list(_ title: String, _ cards: [AgentCard]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            SectionHead(title: title, count: cards.count)
            if !cards.isEmpty {
                VStack(spacing: 0) {
                    ForEach(cards.prefix(8)) { card in TodayRow(card: card, model: model) }
                }
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .surface(Radius.group)
            }
        }
    }
}

/// One item on Today: its health dot, its title and one trailing fact.
struct TodayRow: View {
    let card: AgentCard
    let model: TodayModel

    var body: some View {
        ListRow(isSelected: model.selection == .agent(card.id), action: { model.select(.agent(card.id)) }) {
            HealthDot(word: card.health?.state)
            Text(card.title).foregroundStyle(Ink.label).lineLimit(1).truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            trailing
        }
        .help("\(card.id) · \(card.title)")
    }

    @ViewBuilder
    private var trailing: some View {
        if card.ask != nil {
            ToneChip("Waits on you", tone: .ask)
        } else if let health = card.health {
            Text(health.words).font(TextStyle.caption).foregroundStyle(health.state == "working" ? Ink.tertiary : Ink.ask).lineLimit(1)
        } else if let pr = card.pr {
            Text(pr.words).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
        } else {
            Text(StageTrack.name(card.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
        }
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

/// Shows or hides the item panel (⌥⌘I).
struct PanelToggle: View {
    let model: TodayModel

    var body: some View {
        IconButton("sidebar.right", help: model.selection == nil ? "Show item panel (⌥⌘I)" : "Hide item panel (⌥⌘I)") {
            model.togglePanel()
        }
        .disabled(model.selection == nil && model.lastSelection == nil)
    }
}
