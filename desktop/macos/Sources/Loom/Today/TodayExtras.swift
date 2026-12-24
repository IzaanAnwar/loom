import SwiftUI

/// Whether loom counts the owner away, from Today's `presence`: said so until a time, or no prompt from him lately.
nonisolated struct Presence: Equatable {
    let away: Bool
    let until: Date?

    init(_ json: JSON?) {
        away = json?["away"].bool ?? false
        until = json?["away_until"].date
    }

    /// "Away until 18:00", "Away until 19 Dec, 09:00", or "Away" when loom counts him away by his silence.
    func words(now: Date = .now, calendar: Calendar = .current) -> String {
        guard let until, until > now else { return "Away" }
        return "Away until \(Clock.when(until, now: now, calendar: calendar))"
    }
}

/// The owner says he is away, or back, from Today's bar. While he is away sessions ask the supervisor first.
struct PresenceControl: View {
    let model: TodayModel

    var body: some View {
        if let board = model.snapshot, board.owner {
            let presence = Presence(board.presence)
            if presence.away {
                HStack(spacing: 8) {
                    Label(presence.words(), systemImage: "moon.fill")
                        .font(TextStyle.callout)
                        .foregroundStyle(Ink.secondary)
                        .help(presence.until == nil ? "No prompt from you lately, so sessions ask the supervisor first"
                                                    : "Sessions ask the supervisor first until then")
                    ActionButton("I’m Back", help: "Sessions ask you again") { await model.perform(.back) }
                        .buttonStyle(.secondary)
                }
            } else {
                BarMenu(title: "Away", symbol: "moon", help: "While you are away, sessions ask the supervisor first") {
                    ForEach(AwaySpan.allCases) { span in
                        Button(span.title) { Task { await model.perform(.away(span)) } }
                    }
                }
            }
        }
    }
}

/// Full throttle's line for the owner, with when it ends by this Mac's clock.
nonisolated enum ThrottleWords {
    static func line(_ throttle: JSON, now: Date = .now, calendar: Calendar = .current) -> String? {
        guard let line = throttle["line"].string else { return nil }
        let until = throttle["until"].date.map { "Full throttle until \(Clock.when($0, now: now, calendar: calendar))." }
        return "\(until ?? "Full throttle is on.") \(line)"
    }
}

/// The rest of the owner's daily digest, under what finished today: what reached prod, what waits for a release,
/// what is blocked, asks Today doesn't list that have waited a day, and his own items nobody touched for a week.
struct TodayDigest: View {
    let model: TodayModel
    /// The asks Today lists already.
    let shownAsks: Set<String>
    @State private var data: PageData

    init(model: TodayModel, shownAsks: Set<String>) {
        self.model = model
        self.shownAsks = shownAsks
        _data = State(initialValue: PageData(PageRead.digest, answered: model))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(DigestSections.make(data.value, shownAsks: shownAsks), id: \.title) { section in
                DigestSection(model: model, section: section)
            }
        }
        // The day's digest moves slowly: a minute apart is fresh enough.
        .keepsFresh(data, model, every: 60)
    }
}

/// The digest's sections in the order the owner reads them, each with its lines; an empty one is left out.
nonisolated struct DigestSections {
    nonisolated struct Section: Equatable {
        let title: String
        let lines: [JSON]
        /// Its lines are asks: one opens on Today, not in the item panel.
        let isAsks: Bool
    }

    static let order: [(key: String, title: String)] = [
        ("reached_prod", "Reached prod today"),
        ("verified_waiting", "Verified, waiting for a release"),
        ("blocked", "Blocked"),
        ("aging_decisions", "Asks waiting over a day"),
        ("stale_owned", "Yours, untouched for a week"),
    ]

    static func make(_ digest: JSON?, shownAsks: Set<String>) -> [Section] {
        guard let digest else { return [] }
        return order.compactMap { key, title in
            let isAsks = key == "aging_decisions"
            let lines = digest[key].array.filter { !isAsks || !shownAsks.contains($0["id"].text) }
            return lines.isEmpty ? nil : Section(title: title, lines: lines, isAsks: isAsks)
        }
    }

    /// A line's note as the owner reads it: loom's words for him, else its general note without code marks.
    static func note(_ line: JSON) -> String {
        line["owner_note"].string ?? line["note"].text.replacingOccurrences(of: "`", with: "")
    }
}

/// One digest section: its label and count, five lines, and the rest behind Show All.
private struct DigestSection: View {
    let model: TodayModel
    let section: DigestSections.Section
    @State private var showsAll = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionLabel(section.title, count: section.lines.count)
            ForEach(showsAll ? section.lines : Array(section.lines.prefix(5)), id: \.["id"].text) { line in
                DigestLine(line: line) {
                    if section.isAsks { model.showAsk(line["id"].text) } else { model.select(.agent(line["id"].text)) }
                }
            }
            if section.lines.count > 5 {
                Button(showsAll ? "Show Fewer" : "Show All \(section.lines.count)") {
                    withMotion(showsAll ? Motion.shut : Motion.fold) { showsAll.toggle() }
                }
                .buttonStyle(.quietLink)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
            }
        }
        .motion(Motion.fold, value: section.lines.map(\.["id"].text))
    }
}

/// One digest line: what, then loom's note on it, with its age; a click opens it.
struct DigestLine: View {
    let line: JSON
    var open: (() -> Void)?

    var body: some View {
        ListRow(inset: 12, action: open) {
            VStack(alignment: .leading, spacing: 2) {
                Text(line["title"].text).foregroundStyle(Ink.label).lineLimit(1)
                Text(DigestSections.note(line)).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
            }
            .padding(.vertical, 6)
            Spacer(minLength: 8)
            if let at = line["at"].date {
                Text(age(at)).font(TextStyle.caption).foregroundStyle(Ink.tertiary).monospacedDigit()
            }
        }
        .help("\(line["id"].text): \(line["title"].text)\n\(DigestSections.note(line))")
        .contextMenu { Button("Copy ID") { Pasteboard.copy(line["id"].text) } }
        .accessibilityElement(children: .combine)
    }
}

/// The owner's earlier answers, folded under the asks: the latest answered, done or dropped, read only once opened.
struct AnswerHistory: View {
    let model: TodayModel
    @State private var isOpen = false
    @State private var state = AnswerState.answered
    @State private var data = PageData(.decisionList, args: PageRead.decisions(AnswerState.answered.rawValue).args)

    var body: some View {
        FoldRow(isOpen: isOpen) {
            // A full page is only the latest ones, so it gives no count.
            let count = data.value?.array.count
            FoldHead(title: "Earlier answers", count: isOpen && (count ?? 0) < PageRead.answersShown ? count : nil, isOpen: isOpen) {
                withMotion(isOpen ? Motion.shut : Motion.fold) { isOpen.toggle() }
            }
            .padding(.top, 18)
        } content: {
            VStack(alignment: .leading, spacing: 4) {
                Segments(selection: Binding(get: { state }, set: { state = $0; data.args = PageRead.decisions($0.rawValue).args }),
                         options: AnswerState.allCases.map { ($0, $0.title) })
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                if let list = data.value?.array {
                    if list.isEmpty {
                        Text(state.none).font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 12).padding(.bottom, 8)
                    }
                    ForEach(list, id: \.["id"].text) { decision in
                        AnswerLine(decision: decision) {
                            if let work = decision["work_id"].string { model.select(.agent(work)) }
                        }
                    }
                    if list.count >= PageRead.answersShown {
                        Text("The latest \(PageRead.answersShown)").font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                            .padding(.horizontal, 12).padding(.vertical, 6)
                    }
                } else if let error = data.loadError {
                    InlineError(reason: "loom can’t read your answers: \(error)") { await data.load(model) }
                } else {
                    Spinner(size: 12).padding(12)
                }
            }
            .keepsFresh(data, model, every: 60, key: state.rawValue)
        }
    }
}

/// Which earlier answers the history shows, by loom's decision states.
enum AnswerState: String, CaseIterable {
    case answered, done, dropped

    var title: String { rawValue.capitalized }

    var none: String {
        switch self {
        case .answered: "No answer is waiting for its asker to act."
        case .done: "Nothing closed yet."
        case .dropped: "Nothing dropped."
        }
    }
}

/// Who gave an earlier answer, from loom's record of it: "You said" only for the owner's own.
enum AnswerCredit {
    static func words(_ decision: JSON) -> String {
        guard let answer = decision["answer"].string else { return "Closed without an answer" }
        let quoted = "“\(PlainWords.clipped(answer))”"
        let from = decision["answer_from"]
        let actor = from["actor"].string ?? decision["answered_by"].text
        let via = from["via"].string
        if via == "rule" || actor == "service:rules" {
            let rule = from["context"].string?.split(separator: ":").first.flatMap { $0.hasPrefix("R-") ? String($0) : nil }
            return "Answered by \(rule.map { "rule \($0)" } ?? "a rule") \(quoted)"
        }
        if actor == "service:loom" { return "loom answered (full throttle) \(quoted)" }
        if via == "council" || actor == "service:council" { return "loom’s checks answered \(quoted)" }
        if via == "import" { return "Imported answer \(quoted)" }
        if via == "session" || actor.hasPrefix("agent:") {
            let agent = from["handle"].string.map { PlainWords.session($0) } ?? capitalized(PlainWords.actor(actor))
            if decision["answered_grant"].string != nil { return "\(agent) answered under your grant \(quoted)" }
            if from["relayed"].bool { return "\(agent) passed on your answer \(quoted)" }
            return "\(agent) answered \(quoted)"
        }
        if actor.hasPrefix("service:") { return "loom answered \(quoted)" }
        return "You said \(quoted)"
    }

    private static func capitalized(_ words: String) -> String { words.prefix(1).uppercased() + words.dropFirst() }
}

/// One earlier answer: what was asked, who answered it and how, and when.
private struct AnswerLine: View {
    let decision: JSON
    let open: () -> Void

    var body: some View {
        let said = AnswerCredit.words(decision)
        let at = decision["closed_at"].date ?? decision["answered_at"].date ?? decision["opened_at"].date
        ListRow(inset: 12, action: decision["work_id"].isNull ? nil : open) {
            VStack(alignment: .leading, spacing: 2) {
                Text(decision["what"].text).foregroundStyle(Ink.label).lineLimit(1)
                Text(said).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
            }
            .padding(.vertical, 6)
            Spacer(minLength: 8)
            if let at { Text(age(at)).font(TextStyle.caption).foregroundStyle(Ink.tertiary).monospacedDigit() }
        }
        .help("\(decision["id"].text): \(decision["what"].text)")
        .contextMenu { Button("Copy ID") { Pasteboard.copy(decision["id"].text) } }
        .accessibilityElement(children: .combine)
    }
}
