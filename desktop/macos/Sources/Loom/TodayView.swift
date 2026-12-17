import SwiftUI

/// Today: what needs the owner first, complete and answerable; then what moved and what is in flight.
struct TodayView: View {
    let model: TodayModel
    @State private var width: CGFloat = 0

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
                            // By width, not ViewThatFits: that measures unwrapped text, so one long ask would stack the columns.
                            let columns = width >= 900
                                ? AnyLayout(HStackLayout(alignment: .top, spacing: 28))
                                : AnyLayout(VStackLayout(alignment: .leading, spacing: 28))
                            columns {
                                NeedsYouColumn(board: board, model: model).frame(maxWidth: .infinity)
                                TodaySide(board: board, model: model).frame(maxWidth: width >= 900 ? 360 : .infinity)
                            }
                            .padding(.horizontal, Gap.page)
                            .padding(.top, 16)
                            .padding(.bottom, Gap.page)
                        }
                        .frame(maxWidth: 1440, alignment: .leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                } else if let error = model.error {
                    ContentUnavailableView("Can’t open Loom", systemImage: "exclamationmark.triangle", description: Text(error))
                } else {
                    ProgressView("Opening Loom").frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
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
        let moved = board.movedToday.count
        line += moved == 0 ? "Nothing moved yet today" : "\(plural(moved, "item")) moved today"
        let flying = board.inFlight.count
        line += ", and \(flying) \(flying == 1 ? "is" : "are") in flight"
        if board.flight.warnings.contains(where: { $0.kind == "over_limit" }) {
            line += ", over your limit of \(board.flight.limit) building and in review"
        }
        return line + "."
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
            } else if let hidden = board.hidden {
                HiddenCard(hidden: hidden)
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

/// The right column: the day's moves, then what is in flight grouped by what it waits on, with the limit on top.
private struct TodaySide: View {
    let board: TodaySnapshot
    let model: TodayModel

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            MovedToday(moves: board.movedToday, model: model)
            InFlightSection(board: board, model: model)
            if !board.today.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    SectionHead(title: "Planned today", count: board.today.count)
                    VStack(spacing: 0) {
                        ForEach(board.today.prefix(6)) { card in TodayRow(card: card, model: model) }
                    }
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .surface(Radius.group)
                }
            }
        }
    }
}

/// What moved today, as a short timeline of facts: a stage reached, a merge, a failed CI.
private struct MovedToday: View {
    let moves: [TodaySnapshot.Moved]
    let model: TodayModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            SectionHead(title: "Moved today", count: moves.isEmpty ? nil : moves.count)
            if moves.isEmpty {
                Text("Nothing moved yet. Merges, QA deploys, releases and failed CI show here as they happen.")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
            }
            VStack(alignment: .leading, spacing: 0) {
                ForEach(moves) { move in
                    Button { model.select(.agent(move.work)) } label: { line(move) }
                        .buttonStyle(.plain)
                        .help("\(move.work) · \(move.title)")
                }
            }
        }
    }

    private func line(_ move: TodaySnapshot.Moved) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Text(move.at.loomDate?.formatted(date: .omitted, time: .shortened) ?? "")
                .font(TextStyle.caption).monospacedDigit().foregroundStyle(Ink.tertiary)
                .frame(width: 44, alignment: .trailing)
                .padding(.top, 2)
            TimelineMark(tone: move.tone)
            VStack(alignment: .leading, spacing: 1) {
                Text(move.title).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                Text([move.what, move.detail].compactMap { $0 }.joined(separator: " · "))
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .contentShape(Rectangle())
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

/// In flight: the limit's warning first, then Building, In review, and the merged work waiting to ship folded into
/// one line.
private struct InFlightSection: View {
    let board: TodaySnapshot
    let model: TodayModel
    @State private var showsMerged = false

    private static let shown = 8

    var body: some View {
        let flight = board.inFlight
        VStack(alignment: .leading, spacing: 10) {
            SectionHead(title: "In flight", count: flight.count)
            ForEach(board.flight.warnings, id: \.self) { warning in
                Banner(title: warning.title, detail: warning.detail) {
                    if warning.kind == "over_limit" {
                        Button("Open Agents") { model.page = .agents }.buttonStyle(.loomPlain).padding(.leading, -6)
                    }
                }
            }
            ForEach(board.warnings, id: \.self) { warning in
                Label(warning, systemImage: "gauge.with.dots.needle.67percent")
                    .font(TextStyle.callout).foregroundStyle(Ink.secondary)
            }
            if flight.count == 0 {
                Text("Nothing is building or in review.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    let building = Array(flight.building.prefix(Self.shown))
                    let review = Array(flight.inReview.prefix(max(0, Self.shown - building.count)))
                    if !flight.building.isEmpty {
                        MiniHead(title: "Building", count: flight.building.count)
                        ForEach(building) { card in TodayRow(card: card, model: model) }
                    }
                    if !flight.inReview.isEmpty {
                        MiniHead(title: "In review", count: flight.inReview.count)
                        ForEach(review) { card in TodayRow(card: card, model: model) }
                    }
                    let hidden = flight.building.count - building.count + flight.inReview.count - review.count
                    if hidden > 0 {
                        moreLine("\(hidden) more building or in review", symbol: "arrow.right") { model.page = .agents }
                    }
                    if !flight.merged.isEmpty {
                        MiniHead(title: "Merged, waiting to ship", count: flight.merged.count)
                        if showsMerged {
                            ForEach(flight.merged.prefix(12)) { card in TodayRow(card: card, model: model) }
                        }
                        moreLine(showsMerged ? "Show less" : mergedSummary(flight.merged),
                                 symbol: showsMerged ? "chevron.up" : "chevron.down") {
                            withAnimation(.easeOut(duration: 0.2)) { showsMerged.toggle() }
                        }
                    }
                }
                .padding(.horizontal, 6)
                .padding(.bottom, 6)
                .surface(Radius.group)
            }
        }
    }

    /// "Webhook retries, CSV import and 7 more".
    private func mergedSummary(_ cards: [AgentCard]) -> String {
        let named = cards.prefix(2).map(\.title)
        let rest = cards.count - named.count
        return rest > 0 ? named.joined(separator: ", ") + " and \(rest) more" : named.joined(separator: " and ")
    }

    private func moreLine(_ title: String, symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Text(title).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 4)
                Image(systemName: symbol).font(.system(size: 10, weight: .semibold))
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(Ink.secondary)
            .padding(.horizontal, 10)
            .frame(height: 32)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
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
