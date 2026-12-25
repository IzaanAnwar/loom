import SwiftUI

/// How long the owner turns full throttle on for, as loom's durations. loom ends it after 7 days at most, so
/// "until I turn it off" asks for that longest span.
nonisolated enum ThrottleSpan: String, CaseIterable, Identifiable, Sendable {
    case fourHours = "4h", twelveHours = "12h", day = "24h", untilOff = "7d"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .fourHours: "For 4 Hours"
        case .twelveHours: "For 12 Hours"
        case .day: "For 24 Hours"
        case .untilOff: "Until I Turn It Off"
        }
    }
}

/// Full throttle as Today's read says it (`throttle {line, until}`, null while off), in the owner's words.
nonisolated struct ThrottleState: Equatable {
    let isOn: Bool
    let until: Date?
    /// loom's line for the owner: what agents do without him and what still waits.
    let line: String?

    init(_ json: JSON?) {
        let on = json.map { !$0.isNull } ?? false
        isOn = on
        until = on ? json?["until"].date : nil
        line = on ? json?["line"].string : nil
    }

    /// What agents may do while it is on.
    static let promise = "Agents merge their own ready PRs and deploy to QA without asking you."

    /// "Full throttle until 21:30" while on, else "Full throttle".
    func title(now: Date = .now, calendar: Calendar = .current) -> String {
        guard isOn else { return "Full throttle" }
        guard let until else { return "Full throttle is on" }
        return "Full throttle until \(Clock.when(until, now: now, calendar: calendar))"
    }

    /// "3 h 20 min left", "12 min left", or nil when off or with no end.
    func left(now: Date = .now) -> String? {
        guard isOn, let until else { return nil }
        let minutes = max(Int(until.timeIntervalSince(now) / 60), 0)
        let (days, hours, rest) = (minutes / 1440, minutes % 1440 / 60, minutes % 60)
        if days > 0 { return hours > 0 ? "\(days) d \(hours) h left" : "\(days) d left" }
        if hours > 0 { return rest > 0 ? "\(hours) h \(rest) min left" : "\(hours) h left" }
        return minutes > 0 ? "\(minutes) min left" : "Ending now"
    }

    /// What VoiceOver says after "Full throttle": its state in words, never only a colour.
    func spoken(now: Date = .now, calendar: Calendar = .current) -> String {
        guard isOn else { return "Off. Agents ask you before merging." }
        let ends = until.map { "until \(Clock.when($0, now: now, calendar: calendar))" } ?? ""
        return ["On", ends, left(now: now).map { "\($0)." } ?? ""].filter { !$0.isEmpty }.joined(separator: ", ")
    }
}

@MainActor extension OwnerAct {
    /// Full throttle on for `span`: loom asks for Touch ID with its own words first.
    static func fullThrottle(_ span: ThrottleSpan) -> OwnerAct {
        OwnerAct(operation: .throttleOn, args: ["for": .string(span.rawValue)], done: "Full throttle is on")
    }

    static let fullThrottleOff = OwnerAct(operation: .throttleOff, args: [:], done: "Full throttle is off: agents ask you again")
}

/// The Full throttle switch: off, a menu of how long (each asks for Touch ID); on, until when, the time left and
/// Turn Off. Today and Settings show the same one.
struct FullThrottleSwitch: View {
    let model: TodayModel
    /// Today's compact bar links to the Autonomy settings; Settings shows loom's full line instead.
    var compact = false
    @State private var busy = false

    var body: some View {
        // The time left moves by the minute; nothing animates, so Reduce Motion has nothing to stop.
        TimelineView(.everyMinute) { context in
            let state = ThrottleState(model.snapshot?.throttle)
            HStack(alignment: .center, spacing: 12) {
                Image(systemName: state.isOn ? "bolt.fill" : "bolt")
                    .font(Glyph.pane)
                    .foregroundStyle(state.isOn ? Ink.ask : Ink.secondary)
                    .frame(width: 22)
                    .accessibilityHidden(true)
                words(state, now: context.date)
                Spacer(minLength: 12)
                control(state)
                if compact {
                    Button("Options") { model.openSettings(.autonomy) }
                        .buttonStyle(.quietLink)
                        .help("Full throttle and the rest of what agents may do on their own, in Settings")
                        .accessibilityLabel("Full throttle options")
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, compact ? 8 : 10)
            .background(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).fill(state.isOn ? Ink.askFill : .clear))
        }
    }

    private func words(_ state: ThrottleState, now: Date) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(state.title(now: now))
                .font(TextStyle.headline)
                .foregroundStyle(state.isOn ? Ink.ask : Ink.label)
            Text(detail(state, now: now))
                .font(TextStyle.callout)
                .foregroundStyle(Ink.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Full throttle")
        .accessibilityValue(state.spoken(now: now))
        .accessibilityAddTraits(.isHeader)
    }

    private func detail(_ state: ThrottleState, now: Date) -> String {
        guard state.isOn else { return "Off. \(ThrottleState.promise)" }
        let left = state.left(now: now).map { "\($0). " } ?? ""
        return compact ? "\(left)\(ThrottleState.promise)" : "\(left)\(state.line ?? ThrottleState.promise)"
    }

    @ViewBuilder
    private func control(_ state: ThrottleState) -> some View {
        if state.isOn {
            ActionButton("Turn Off", help: "Agents ask you again before merging") { await model.perform(.fullThrottleOff) }
                .buttonStyle(.secondary)
                .accessibilityLabel("Turn off full throttle")
        } else {
            Menu {
                Section("Asks for Touch ID") {
                    ForEach(ThrottleSpan.allCases) { span in
                        Button(span.title) { turnOn(span) }
                    }
                }
                Text("loom ends it after 7 days at most")
            } label: {
                Label("Turn On", systemImage: "bolt").labelStyle(.titleAndIcon)
            }
            .menuStyle(.button)
            .buttonStyle(.primary)
            .menuIndicator(.hidden)
            .fixedSize()
            .disabled(busy)
            .help("Choose how long; loom asks for your Touch ID first")
            .accessibilityLabel("Turn on full throttle")
            .accessibilityHint("Opens a menu of how long it lasts")
        }
    }

    private func turnOn(_ span: ThrottleSpan) {
        busy = true
        Task {
            await model.perform(.fullThrottle(span))
            busy = false
        }
    }
}

/// Today's Full throttle bar: the switch for the owner; in another person's window, only loom's line while it is on.
struct ThrottleBar: View {
    let model: TodayModel

    var body: some View {
        if let board = model.snapshot {
            Group {
                if board.owner {
                    FullThrottleSwitch(model: model, compact: true)
                } else if let line = board.throttleLine {
                    Label(line, systemImage: "bolt.fill").font(TextStyle.caption).foregroundStyle(Ink.secondary)
                }
            }
            .padding(.horizontal, 20)
            .padding(.bottom, 8)
        }
    }
}
