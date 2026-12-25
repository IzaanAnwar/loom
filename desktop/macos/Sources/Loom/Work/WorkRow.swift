import SwiftUI

/// One item on a line: its status, its short name, its PR or what it waits for, its agent, its repo and how long it
/// has been where it is. A list can hold hundreds, so a line is a few texts and two drawn marks, with one tooltip
/// that says everything its marks stand for.
struct WorkRow: View {
    let model: TodayModel
    let item: BoardItem
    var renaming = false
    var finished = false
    /// False where every line is the same agent's.
    var showsAgent = true
    /// What loom says moved on it, or why it is stuck: said in place of how long it has been where it is.
    var note: WorkSince.Note?
    /// On Since You Looked, every line keeps a column wide enough for what moved, whether it has a note or not.
    var notesColumn = false
    /// Picked in the list, so its quiet words step up to stay readable on the picked fill.
    var selected = false
    @State private var compact: Bool

    /// One grid on every line, from the trailing edge: its age, its repo, then its PR or checks; the name gives way first.
    private static let gap: CGFloat = 16, fact: CGFloat = 140, repo: CGFloat = 120, noteWidth: CGFloat = 150, ageWidth: CGFloat = 44

    init(model: TodayModel, item: BoardItem, renaming: Bool = false, finished: Bool = false, showsAgent: Bool = true,
         narrow: Bool = false, note: WorkSince.Note? = nil, notesColumn: Bool = false, selected: Bool = false) {
        self.model = model
        self.item = item
        self.renaming = renaming
        self.finished = finished
        self.showsAgent = showsAgent
        self.note = note
        self.notesColumn = notesColumn
        self.selected = selected
        _compact = State(initialValue: narrow)
    }

    var body: some View {
        HStack(spacing: 11) {
            StatusMark(place: finished ? .readyToShip : item.place, stage: item.stage, ended: item.ended)
            if renaming {
                TitleField(title: item.title, font: .body) { title in
                    if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
                }
            } else {
                // One line at every width, so rows keep one height; the tooltip has the whole name. An open ask follows
                // the name and never gives way.
                HStack(spacing: 8) {
                    Text(item.short).foregroundStyle(Ink.label).lineLimit(1).truncationMode(.tail)
                    if item.ask != nil { AskChip(since: model.oldestAskByItem[item.id]?.at).layoutPriority(1) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            // From the right, fixed columns, so a PR or a repo sits in the same place on every line of a list; a narrow
            // line gives the room to the name instead.
            HStack(spacing: Self.gap) {
                // Once finished, its PR is history: the tooltip keeps it, the line gives the room to when it finished.
                if !finished, let pr = item.pr { PullRequestMark(pr: pr).frame(width: compact ? nil : Self.fact, alignment: .trailing) }
                else if !compact && !finished { Color.clear.frame(width: Self.fact, height: 1) }
                if showsAgent && (item.health != nil || !compact) {
                    ZStack {
                        if let health = item.health { AgentMark(name: health.session, state: health.state, minutes: health.minutes, size: 16) }
                    }
                    .frame(width: 16)
                }
                if !compact && !finished {
                    Text(model.repoNames[item.repo ?? ""] ?? item.repo ?? "")
                        .font(TextStyle.callout).foregroundStyle(Ink.quiet(selected: selected)).lineLimit(1)
                        .frame(width: Self.repo, alignment: .trailing)
                }
                trailing
            }
        }
        .font(TextStyle.body)
        .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { compact = $0 }
        .help(item.tooltip)
    }

    /// What moved or why it is stuck, else how long it has been where it is, or when it finished.
    @ViewBuilder private var trailing: some View {
        let text = note?.line ?? (finished ? item.finishedAt.map { FinishedDay.when($0, now: .now, calendar: .current) } : item.since.map { age($0) }) ?? ""
        let words = Text(text).font(TextStyle.callout).foregroundStyle(note.map { AnyShapeStyle($0.isBad ? Ink.bad : Ink.secondary) } ?? AnyShapeStyle(Ink.quiet(selected: selected)))
            .monospacedDigit().lineLimit(1)
        if notesColumn && !compact {
            words.truncationMode(.tail).frame(width: Self.noteWidth, alignment: .trailing)
        } else if note != nil {
            // A note never takes a narrow line's name: it gives way first, cut at the end.
            words.truncationMode(.tail).frame(maxWidth: Self.noteWidth, alignment: .trailing)
        } else {
            words.fixedSize().frame(minWidth: Self.ageWidth, alignment: .trailing)
        }
    }
}

/// An item's open ask: "Asks you · 3d", aged by its oldest ask as Today and the sidebar age it, in the ask colour.
struct AskChip: View {
    let since: Date?

    var body: some View {
        Text(since.map { "Asks you · \(age($0))" } ?? "Asks you")
            .font(TextStyle.label)
            .foregroundStyle(Ink.ask)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(RoundedRectangle(cornerRadius: Radius.chip, style: .continuous).fill(Ink.askFill))
    }
}

extension BoardItem {
    /// The colour of a card's edge: only for what waits on you or is wrong.
    var exceptionHue: Color? {
        if ask != nil { return Ink.ask }
        if pr?.isFailing == true { return Ink.bad }
        return nil
    }

    /// A line's or card's one tooltip: the full title, then what its marks and short words stand for, and when it
    /// finished or since when it has been in this step.
    var tooltipWords: String {
        var lines = [title]
        if ask != nil { lines.append(askName ?? "It waits on your answer") }
        if let pr { lines.append(["Pull request #\(pr.number), \(pr.status.lowercased())", pr.title].compactMap { $0 }.joined(separator: ": ")) }
        if let health { lines.append(health.words) }
        if let repo { lines.append("Repo: \(repo)") }
        if let finishedAt {
            lines.append("Finished \(Clock.dayAndTime(finishedAt))")
        } else if let since {
            lines.append("In this step since \(Clock.dayAndTime(since))")
        }
        return lines.joined(separator: "\n")
    }

    /// What VoiceOver reads for its line or card, in words rather than marks: the name, where it sits, what it waits
    /// on or its PR, its repo, who is on it where the line shows it, and when it finished or for how long it has been
    /// in this step ("for 3 days", not "3d").
    func spoken(finished: Bool, showsAgent: Bool, now: Date) -> String {
        var parts = [short]
        if let place { parts.append(place.title) }
        if ask != nil { parts.append(askName ?? "waits on your answer") } else if let pr { parts.append(pr.words) }
        if let repo { parts.append(repo) }
        if showsAgent, let health { parts.append(health.words) }
        if finished, let finishedAt {
            parts.append("finished \(Clock.dayAndTime(finishedAt))")
        } else if !finished, let since {
            parts.append("in this step for \(spokenAge(minutes: Int(now.timeIntervalSince(since) / 60)))")
        }
        return parts.joined(separator: ", ")
    }
}

/// The day a finished item sits under, and how its line says when: "Today", "Yesterday" and the weekdays of the last
/// week head their groups, so their lines say the time; older ones sit under "Earlier" and say the date. A date ahead
/// of the clock, as a skewed clock can give, counts as today.
nonisolated enum FinishedDay {
    static let earlier = "Earlier"

    static func name(_ date: Date?, now: Date, calendar: Calendar) -> String {
        guard let date else { return earlier }
        switch daysAgo(date, now: now, calendar: calendar) {
        case ...0: return "Today"
        case 1: return "Yesterday"
        case 2..<7: return date.formatted(style(.dateTime.weekday(.wide), calendar))
        default: return earlier
        }
    }

    /// Whether it finished since midnight here; a time ahead of the clock counts as today.
    static func isToday(_ date: Date?, now: Date, calendar: Calendar) -> Bool {
        date.map { daysAgo($0, now: now, calendar: calendar) <= 0 } ?? false
    }

    static func when(_ date: Date, now: Date, calendar: Calendar) -> String {
        daysAgo(date, now: now, calendar: calendar) >= 7 ? Clock.day(date, calendar: calendar) : Clock.time(date, calendar: calendar)
    }

    private static func daysAgo(_ date: Date, now: Date, calendar: Calendar) -> Int {
        calendar.dateComponents([.day], from: calendar.startOfDay(for: date), to: calendar.startOfDay(for: now)).day ?? .max
    }

    private static func style(_ format: Date.FormatStyle, _ calendar: Calendar) -> Date.FormatStyle {
        var format = format
        format.calendar = calendar
        format.timeZone = calendar.timeZone
        format.locale = calendar.locale ?? .current
        return format
    }
}

/// Times as the owner reads them, day first and on a 24-hour clock whatever the region's default: "14:32", "17 Dec",
/// "17 Dec, 14:32". Every time of day the app shows is written this way.
nonisolated enum Clock {
    static func time(_ date: Date, calendar: Calendar = .current) -> String {
        date.formatted(Date.VerbatimFormatStyle(format: "\(hour: .twoDigits(clock: .twentyFourHour, hourCycle: .zeroBased)):\(minute: .twoDigits)",
                                                timeZone: calendar.timeZone, calendar: calendar))
    }

    static func day(_ date: Date, calendar: Calendar = .current) -> String {
        date.formatted(Date.VerbatimFormatStyle(format: "\(day: .defaultDigits) \(month: .abbreviated)", locale: calendar.locale ?? .current,
                                                timeZone: calendar.timeZone, calendar: calendar))
    }

    static func dayAndTime(_ date: Date, calendar: Calendar = .current) -> String {
        "\(day(date, calendar: calendar)), \(time(date, calendar: calendar))"
    }

    /// The time alone today, else the day and the time.
    static func when(_ date: Date, now: Date = .now, calendar: Calendar = .current) -> String {
        calendar.isDate(date, inSameDayAs: now) ? time(date, calendar: calendar) : dayAndTime(date, calendar: calendar)
    }
}

/// How long ago, in one short word: "7h", "30h", "37d". Every age the app shows is written this way, by loom's rule
/// (`clock::span`): at least a minute, and hours up to two days, so the app's ages and loom's lines agree.
nonisolated func age(_ date: Date, now: Date = Date()) -> String {
    age(minutes: Int(now.timeIntervalSince(date) / 60))
}

nonisolated func age(minutes: Int) -> String {
    let span = Age(minutes: minutes)
    return "\(span.count)\(span.unit.letter)"
}

/// An age as VoiceOver says it, by the same rule: "47 hours", where a sum in days would say "2 days".
nonisolated func spokenAge(minutes: Int) -> String {
    let span = Age(minutes: minutes)
    return plural(span.count, span.unit.rawValue)
}

/// loom's span rule (`clock::span`), once: at least a minute, minutes under an hour, hours under two days, then days.
nonisolated struct Age {
    enum Unit: String {
        case minute, hour, day

        var letter: String { String(rawValue.prefix(1)) }
    }

    let count: Int
    let unit: Unit

    init(minutes: Int) {
        let minutes = max(1, minutes)
        switch minutes {
        case ..<60: (count, unit) = (minutes, .minute)
        case ..<2880: (count, unit) = (minutes / 60, .hour)
        default: (count, unit) = (minutes / 1440, .day)
        }
    }
}

/// "3h ago", for a sentence.
nonisolated func ago(_ date: Date, now: Date = Date()) -> String { "\(age(date, now: now)) ago" }

/// Where an item sits, as a small ring: needs you, a quarter full while it is worked on, half in review, a check
/// once ready to ship, paused while nothing moves. Drawn in one pass, so a long list pays for it once a line.
struct StatusMark: View {
    let place: Place?
    var stage = "planned"
    var ended: String?

    var body: some View {
        Canvas { context, box in
            let rect = CGRect(origin: .zero, size: box)
            let ring = Circle().path(in: rect.insetBy(dx: 2.15, dy: 2.15))
            func symbol(_ name: String, _ color: Color) {
                var image = context.resolve(Image(systemName: name))
                image.shading = .color(color)
                context.draw(image, in: rect)
            }
            func slice(_ color: Color, to end: Double) {
                let inner = rect.insetBy(dx: 5, dy: 5)
                var pie = Path()
                pie.move(to: CGPoint(x: inner.midX, y: inner.midY))
                pie.addArc(center: CGPoint(x: inner.midX, y: inner.midY), radius: inner.width / 2,
                           startAngle: .degrees(-90), endAngle: .degrees(end), clockwise: false)
                pie.closeSubpath()
                context.stroke(ring, with: .color(color), lineWidth: 1.3)
                context.fill(pie, with: .color(color))
            }
            // Each place in its own colour (`Place.hue`); grey for what does not move or has no place.
            let hue = place?.hue ?? Ink.tertiary
            switch place {
            case .workedOn?: slice(hue, to: 90)
            case .inReview?: slice(hue, to: 180)
            case .readyToShip?: symbol("checkmark.circle", hue)
            case .notMoving?: symbol("pause.circle", hue)
            case nil where ended != nil || stage == "in_prod": symbol("checkmark.circle", hue)
            case nil: context.stroke(ring, with: .color(Ink.tertiary), lineWidth: 1.3)
            }
        }
        .frame(width: 16, height: 16)
        .accessibilityElement()
        .accessibilityLabel(place?.title ?? StageTrack.name(stage))
    }
}



