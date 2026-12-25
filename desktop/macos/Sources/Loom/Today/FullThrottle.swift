import AppKit
import SwiftUI

/// How long the owner turns full throttle on for, as loom's durations; 7 days is the longest loom allows.
nonisolated enum ThrottleSpan: String, CaseIterable, Identifiable, Sendable {
    case fourHours = "4h", twelveHours = "12h", day = "24h", week = "7d"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .fourHours: "For 4 Hours"
        case .twelveHours: "For 12 Hours"
        case .day: "For 24 Hours"
        case .week: "For 7 Days (Longest)"
        }
    }
}

/// What full throttle would cover if turned on now (`throttle.reach`): the logins in force and the repos under them.
nonisolated struct ThrottleReach: Equatable, Sendable {
    let logins: [String]
    /// The logins come from `[self]` in loom.toml because the setting is empty.
    let fromSelf: Bool
    let covers: [String]
    let misses: [String]

    init(_ json: JSON) {
        logins = json["logins"].array.compactMap(\.string)
        fromSelf = json["from"].string == "self"
        covers = json["covers"].array.compactMap(\.string)
        misses = json["misses"].array.compactMap(\.string)
    }

    /// Whether loom knows the reach; an older core sends none, and then the app warns about nothing.
    var isKnown: Bool { !(logins.isEmpty && covers.isEmpty && misses.isEmpty && !fromSelf) }

    /// Turning it on would change nothing: no repo loom follows is under the logins in force.
    var coversNothing: Bool { isKnown && covers.isEmpty }

    /// The owners of the repos loom follows that it would miss: "sam and acme".
    var missedOwners: [String] {
        var owners: [String] = []
        for repo in misses {
            let owner = String(repo.split(separator: "/").first ?? "")
            if !owner.isEmpty, !owners.contains(owner) { owners.append(owner) }
        }
        return owners
    }

    /// Why it would do nothing, in the owner's words; nil when it covers a repo.
    var warning: String? {
        guard coversNothing else { return nil }
        if misses.isEmpty { return "Full throttle has no effect until loom follows a repo. Add one in GitHub and Repos." }
        let under = logins.isEmpty ? "no login loom knows" : Self.listed(logins)
        return "Full throttle has no effect until you add your GitHub logins: none of your repos are under \(under)."
    }

    /// Where the repos it would miss live, to help pick the logins.
    var hint: String? {
        let owners = missedOwners
        guard coversNothing, !owners.isEmpty else { return nil }
        return "Your repos are under \(Self.listed(owners))."
    }

    /// What the logins row says it uses while the setting is empty.
    var inForce: String? {
        guard fromSelf, !logins.isEmpty else { return nil }
        return "Empty, so loom uses \(Self.listed(logins)) from [self] in loom.toml"
    }

    static func listed(_ items: [String]) -> String {
        switch items.count {
        case 0: ""
        case 1: items[0]
        default: items.dropLast().joined(separator: ", ") + " and " + items[items.count - 1]
        }
    }
}

/// Full throttle as Today's read says it (`throttle {on, reach, line?, until?}`), in the owner's words.
nonisolated struct ThrottleState: Equatable {
    let isOn: Bool
    let until: Date?
    /// loom's line for the owner: what agents do without him and what still waits.
    let line: String?
    let reach: ThrottleReach

    init(_ json: JSON?) {
        let json = json ?? .null
        let line = json["line"].string
        // An older core sent the line only while on, and null while off.
        let on: Bool = if case .bool(let flag) = json["on"] { flag } else { line != nil }
        isOn = on
        until = on ? json["until"].date : nil
        self.line = on ? line : nil
        reach = ThrottleReach(json["reach"])
    }

    /// What agents may do while it is on.
    static let promise = "Agents merge their own ready PRs and deploy to QA without asking you."

    /// The line under the title while it is off.
    static let offLine = "Off. Turn it on to let agents merge their own ready PRs and deploy to QA without asking you."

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
        let state: String
        if isOn {
            let ends = until.map { "until \(Clock.when($0, now: now, calendar: calendar))" } ?? ""
            state = ["On", ends, left(now: now) ?? ""].filter { !$0.isEmpty }.joined(separator: ", ") + "."
        } else {
            state = "Off. Agents ask you before merging."
        }
        return [state, reach.warning].compactMap { $0 }.joined(separator: " ")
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
/// Turn Off. When it would cover none of the owner's repos it says so, with the logins field right there. Today and
/// Settings show the same one.
struct FullThrottleSwitch: View {
    let model: TodayModel
    /// Today's compact bar links to the Autonomy settings; Settings shows loom's full line instead.
    var compact = false
    @State private var busy = false

    var body: some View {
        // The time left moves by the minute; nothing animates, so Reduce Motion has nothing to stop.
        TimelineView(.everyMinute) { context in
            let state = ThrottleState(model.snapshot?.throttle)
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .center, spacing: 12) {
                    Image(systemName: state.isOn ? "bolt.fill" : "bolt")
                        .font(Glyph.pane)
                        .foregroundStyle(state.isOn ? Ink.ask : Ink.secondary)
                        .frame(width: 22)
                        .accessibilityHidden(true)
                    words(state, now: context.date)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    control(state)
                    if compact {
                        Button("Options") { model.openSettings(.autonomy) }
                            .buttonStyle(.quietLink)
                            .help("Full throttle and the rest of what agents may do on their own, in Settings")
                            .accessibilityLabel("Full throttle options")
                    }
                }
                if let warning = state.reach.warning {
                    ThrottleWarning(model: model, reach: state.reach, warning: warning, showsField: compact)
                        .padding(.leading, 34)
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
        guard state.isOn else { return ThrottleState.offLine }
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
            } label: {
                Label("Turn On", systemImage: "bolt").labelStyle(.titleAndIcon)
            }
            .menuStyle(.button)
            .buttonStyle(.primary)
            .menuIndicator(.hidden)
            .fixedSize()
            .disabled(busy || state.reach.coversNothing)
            .help(state.reach.coversNothing ? "Add your GitHub logins first: it would cover none of your repos"
                                            : "Choose how long; loom asks for your Touch ID first")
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

/// Why full throttle would do nothing, with where the owner's repos live and, on Today, the logins field itself.
private struct ThrottleWarning: View {
    let model: TodayModel
    let reach: ThrottleReach
    let warning: String
    let showsField: Bool
    @State private var logins = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label {
                Text([warning, reach.hint].compactMap { $0 }.joined(separator: " "))
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "exclamationmark.triangle").accessibilityHidden(true)
            }
            .font(TextStyle.callout)
            .foregroundStyle(Ink.ask)
            if showsField && !reach.misses.isEmpty {
                HStack(spacing: 8) {
                    TextField("Your GitHub logins", text: $logins, prompt: Text("Your GitHub logins, comma-separated"))
                        .textFieldStyle(.roundedBorder)
                        .frame(maxWidth: 320)
                        .onSubmit { save() }
                        .accessibilityLabel("Your GitHub logins")
                    ActionButton("Save", help: "Saving them asks for your Touch ID") { await saveNow() }
                        .buttonStyle(.secondary)
                        .disabled(SettingList.entries(logins).isEmpty)
                }
            }
        }
    }

    private func save() { Task { await saveNow() } }

    private func saveNow() async {
        let value = SettingList.joined(SettingList.entries(logins))
        guard !value.isEmpty else { return }
        if await model.act(.settingsSet, ["key": "self.github_logins", "value": .string(value)], done: "Your GitHub logins are saved") {
            logins = ""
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
