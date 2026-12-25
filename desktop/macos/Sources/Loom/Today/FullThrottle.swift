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

/// One organisation a login belongs to, and whether full throttle covers it.
nonisolated struct ThrottleOrg: Equatable, Sendable, Identifiable {
    let name: String
    let on: Bool
    var id: String { name }
}

/// A login with the organisations GitHub last said it belongs to.
nonisolated struct ThrottleLogin: Equatable, Sendable, Identifiable {
    let login: String
    let orgs: [ThrottleOrg]
    /// GitHub was never asked yet.
    let unchecked: Bool
    /// Why the last read failed; the organisations are the ones read before.
    let error: String?
    var id: String { login }

    init(_ json: JSON) {
        login = json["login"].string ?? ""
        orgs = json["orgs"].array.map { ThrottleOrg(name: $0["name"].string ?? "", on: $0["on"].bool) }
        unchecked = json["checked_at"].isNull
        error = json["error"].string
    }
}

/// What full throttle covers (`throttle.reach`): while off, the repos under the logins turning it on would use and
/// their organisations; while on, those under the logins and organisations it was turned on for, which are what it
/// merges by.
nonisolated struct ThrottleReach: Equatable, Sendable {
    /// The logins `covers` and `misses` are counted against.
    let logins: [String]
    /// The logins in force come from `[self]` in loom.toml because the setting is empty.
    let fromSelf: Bool
    /// The organisations counted with `logins`.
    let orgs: [String]
    let covers: [String]
    let misses: [String]
    /// While on: the logins in force now, when they differ from the ones it was turned on for.
    let pendingLogins: [String]?
    /// While on: the organisations turning it on again would cover, when they differ from `orgs`.
    let pendingOrgs: [String]?
    /// Each login in force with its organisations, for Settings' switches.
    let memberships: [ThrottleLogin]

    init(_ json: JSON) {
        logins = json["logins"].array.compactMap(\.string)
        fromSelf = json["from"].string == "self"
        orgs = json["orgs"].array.compactMap(\.string)
        covers = json["covers"].array.compactMap(\.string)
        misses = json["misses"].array.compactMap(\.string)
        pendingLogins = json["pending_logins"].isNull ? nil : json["pending_logins"].array.compactMap(\.string)
        pendingOrgs = json["pending_orgs"].isNull ? nil : json["pending_orgs"].array.compactMap(\.string)
        memberships = json["memberships"].array.map(ThrottleLogin.init)
    }

    /// "3 repos in sam, sam-work and acme". Nil when loom sent no reach or it covers nothing.
    var reposCovered: String? {
        guard isKnown, !covers.isEmpty else { return nil }
        let repos = covers.count == 1 ? "1 repo" : "\(covers.count) repos"
        return "\(repos) in \(Self.listed(logins + orgs))"
    }

    /// Whether loom knows the reach; an older core sends none, and then the app warns about nothing.
    var isKnown: Bool { !(logins.isEmpty && covers.isEmpty && misses.isEmpty && !fromSelf) }

    /// It covers no repo loom follows.
    var coversNothing: Bool { isKnown && covers.isEmpty }

    /// loom follows no repo at all.
    var followsNothing: Bool { isKnown && covers.isEmpty && misses.isEmpty }

    /// The logins in force now.
    var current: [String] { pendingLogins ?? logins }

    /// Why turning it on would do nothing, in the owner's words; nil when it would cover a repo.
    var warning: String? {
        guard coversNothing else { return nil }
        if followsNothing { return "Full throttle has no effect until loom follows a repo. Add one in GitHub and Repos." }
        let under = logins.isEmpty ? "no login loom knows" : Self.listed(logins)
        return "Full throttle has no effect until you add your GitHub logins: none of your repos are under \(under)."
    }

    /// What to add: the logins, whose organisations then count too.
    var hint: String? {
        guard coversNothing, !followsNothing else { return nil }
        return "Add your GitHub logins; the organisations they belong to count too."
    }

    /// What the logins row says it uses while the setting is empty.
    var inForce: String? {
        guard fromSelf, !current.isEmpty else { return nil }
        return "Empty, so loom uses \(Self.listed(current)) from [self] in loom.toml"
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
    /// The end as loom wrote it, sent back to keep it when turning it on again with new logins.
    let untilText: String?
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
        untilText = on ? json["until"].string : nil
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

    /// What the owner must know before relying on it: on for logins other than his current ones, on while covering
    /// nothing, or that turning it on would do nothing.
    var notice: String? {
        guard isOn else { return reach.warning }
        let turnedOnFor = reach.logins.isEmpty ? "no login" : ThrottleReach.listed(reach.logins)
        let nothing = reach.isKnown && reach.coversNothing ? ", which covers none of your repos" : ""
        if let now = reach.pendingLogins {
            let yours = now.isEmpty ? "Your logins are now empty." : "Your logins are now \(ThrottleReach.listed(now))."
            return "Full throttle is on for \(turnedOnFor)\(nothing). \(yours)"
        }
        if let now = reach.pendingOrgs {
            let theirs = now.isEmpty ? "none" : ThrottleReach.listed(now)
            return "Full throttle is on for \(ThrottleReach.listed(reach.logins + reach.orgs)). Your logins’ organisations are now \(theirs)."
        }
        guard reach.coversNothing, !reach.followsNothing else { return nil }
        return "Full throttle is on for \(turnedOnFor), which covers none of your repos. Add your logins, then use them."
    }

    /// Turning it on again with the logins and organisations in force, for the same end, is what the notice asks for.
    var offersNewLogins: Bool {
        guard isOn else { return false }
        if let logins = reach.pendingLogins { return !logins.isEmpty }
        return reach.pendingOrgs != nil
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
        return [state, notice].compactMap { $0 }.joined(separator: " ")
    }
}

@MainActor extension OwnerAct {
    /// Full throttle on for `span`: loom asks for Touch ID with its own words first.
    static func fullThrottle(_ span: ThrottleSpan) -> OwnerAct {
        OwnerAct(operation: .throttleOn, args: ["for": .string(span.rawValue)], done: "Full throttle is on")
    }

    /// Full throttle on again with the logins in force, ending when it ends now: one Touch ID naming both.
    static func fullThrottleAgain(until: String) -> OwnerAct {
        OwnerAct(operation: .throttleOn, args: ["until": .string(until)], done: "Full throttle now uses your new logins")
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
                if let notice = state.notice {
                    ThrottleWarning(model: model, state: state, warning: notice, showsField: compact)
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
        guard state.isOn else {
            return [ThrottleState.offLine, state.reach.reposCovered.map { "It would cover \($0)." }]
                .compactMap { $0 }.joined(separator: " ")
        }
        let left = state.left(now: now).map { "\($0). " } ?? ""
        // Today's bar names what it covers; Settings shows loom's line, which already does.
        let covers = state.reach.reposCovered.map { "Covers \($0). " } ?? ""
        return compact ? "\(left)\(covers)\(ThrottleState.promise)" : "\(left)\(state.line ?? ThrottleState.promise)"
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
            .menuIndicator(.hidden)
            .fixedSize()
            .modifier(TurnOnLook(unavailable: state.reach.coversNothing))
            .disabled(busy || state.reach.coversNothing)
            .help(Self.turnOnHelp(state.reach))
            .accessibilityLabel("Turn on full throttle")
            .accessibilityHint("Opens a menu of how long it lasts")
        }
    }

    static func turnOnHelp(_ reach: ThrottleReach) -> String {
        if reach.followsNothing { return "loom follows no repo yet: add one in GitHub and Repos first" }
        if reach.coversNothing { return "Add your GitHub logins first: it would cover none of your repos" }
        return "Choose how long; loom asks for your Touch ID first"
    }

    private func turnOn(_ span: ThrottleSpan) {
        busy = true
        Task {
            await model.perform(.fullThrottle(span))
            busy = false
        }
    }
}

/// Turn On's look: the accent while it can be used, the quiet style while it can't, so it reads as unavailable in
/// dark mode too.
private struct TurnOnLook: ViewModifier {
    let unavailable: Bool

    func body(content: Content) -> some View {
        if unavailable { content.buttonStyle(.secondary).opacity(0.6) } else { content.buttonStyle(.primary) }
    }
}

/// What the owner must know about full throttle, with what fixes it: the logins field, or turning it on again with
/// his new logins for the same end.
private struct ThrottleWarning: View {
    let model: TodayModel
    let state: ThrottleState
    let warning: String
    let showsField: Bool
    @State private var logins = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label {
                Text([warning, state.isOn ? nil : state.reach.hint].compactMap { $0 }.joined(separator: " "))
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "exclamationmark.triangle").accessibilityHidden(true)
            }
            .font(TextStyle.callout)
            .foregroundStyle(Ink.ask)
            if state.offersNewLogins, let until = state.untilText {
                ActionButton("Use My New Logins", help: "Turns it on again with your new logins and their organisations, ending as now; asks for your Touch ID") {
                    await model.perform(.fullThrottleAgain(until: until))
                }
                .buttonStyle(.primary)
                .accessibilityLabel("Use my new logins for full throttle")
            } else if showsField && !state.reach.followsNothing {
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
