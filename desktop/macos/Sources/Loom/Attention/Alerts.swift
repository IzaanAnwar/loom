import Foundation

/// The kinds of news loom tells the owner without his looking. Each can be switched off in Settings.
nonisolated enum AlertKind: String, CaseIterable, Identifiable, Sendable {
    case security, prod, gate, agent

    var id: Self { self }

    /// Its switch in Settings.
    var title: String {
        switch self {
        case .security: "Security asks"
        case .prod: "Prod and release asks"
        case .gate: "Other gates"
        case .agent: "Agents stuck on you"
        }
    }

    var detail: String {
        switch self {
        case .security: "An ask about a leak, a secret, a password or access."
        case .prod: "A release or prod gate, or an ask about prod."
        case .gate: "Any other gate that holds work until you approve it."
        case .agent: "An agent that has waited on you for a while, or stopped with its question open."
        }
    }

    /// The line over a notification's words.
    var label: String {
        switch self {
        case .security: "Security"
        case .prod: "Prod"
        case .gate: "Gate"
        case .agent: "Agent waiting"
        }
    }

    /// Which goes first when several arrive at once.
    var rank: Int { Self.allCases.firstIndex(of: self) ?? 0 }
}

/// What a notification's Approve does: send it at once, or open loom for Touch ID first.
nonisolated enum AlertApproval: Equatable, Sendable {
    case none
    case direct
    case withProof
}

/// One thing worth a notification: a new ask of a kind above, or an agent stuck or stopped on the owner.
nonisolated struct Alert: Equatable, Sendable {
    /// What it is known by between reads and launches: an ask's id, so an ask and the agent waiting on it are one
    /// notice, never two.
    let key: String
    let kind: AlertKind
    /// Notifications about one item or one agent stack together.
    let thread: String
    let title: String
    let subtitle: String
    let body: String
    let ask: String?
    let session: String?
    let approval: AlertApproval
}

enum Alerts {
    /// An agent waiting on the owner this many minutes counts as stuck.
    static let stuckAfterMinutes = 10

    /// Everything open now that is worth a notification, one per key, most urgent first. Only the owner's own window
    /// tells him anything.
    static func make(_ board: TodaySnapshot?, sessions: [AgentBoard.LiveSession]) -> [Alert] {
        guard let board, board.owner, board.hidden == nil else { return [] }
        // Only the asks Needs you lists: one a merge row stands for notifies as that row never does.
        let shown = board.shownCards.map(Ask.init(card:))
        let found = shown.compactMap(alert(for:)) + sessions.compactMap { agent($0, asks: shown) }
        var keys = Set<String>()
        let unique = found.filter { keys.insert($0.key).inserted }
        return unique.enumerated().sorted { ($0.element.kind.rank, $0.offset) < ($1.element.kind.rank, $1.offset) }.map(\.element)
    }

    static func key(ask id: String) -> String { "ask:\(id)" }

    /// A prod, security or gate ask, else nothing: the rest wait quietly on Needs you.
    static func alert(for ask: Ask) -> Alert? {
        guard let kind = kind(of: ask) else { return nil }
        let from = ask.asker.map { " from \($0)" } ?? ""
        let approval: AlertApproval = ask.gate == nil || ask.plan != nil || ask.isReadyToMerge ? .none : ask.needsProof ? .withProof : .direct
        return Alert(key: key(ask: ask.id), kind: kind, thread: thread(work: ask.workID, asker: ask.asker, fallback: ask.id),
                     title: ask.headline, subtitle: "\(ask.gate != nil ? ask.kind : kind.label)\(from)",
                     body: kind == .security ? "Open loom to read it." : clipped(ask.situation ?? ask.lead),
                     ask: ask.id, session: nil, approval: approval)
    }

    /// An agent stopped with an ask open, or waiting on the owner past `stuckAfterMinutes`.
    static func agent(_ session: AgentBoard.LiveSession, asks: [Ask]) -> Alert? {
        let stopped = session.endedAt != nil
        guard stopped ? session.askID != nil : session.state == .waits && session.minutes >= stuckAfterMinutes else { return nil }
        // An ask Needs you doesn't list (a merge row stands for it) opens the agent's page instead.
        let ask = session.askID.flatMap { id in asks.first { $0.id == id } }
        let title = stopped ? "\(session.name) stopped, waiting on you" : "\(session.name) has waited on you for \(age(minutes: session.minutes))"
        return Alert(key: session.askID.map { key(ask: $0) } ?? "\(AlertLedger.sessionPrefix)\(session.id)", kind: .agent,
                     thread: thread(work: session.work?.id, asker: session.name, fallback: session.id),
                     title: title, subtitle: session.work?.short ?? AlertKind.agent.label,
                     body: clipped(ask?.headline ?? session.line), ask: ask?.id, session: session.id, approval: .none)
    }

    /// What kind of news an ask is: its stakes as loom says them, else its gate, else its own words.
    static func kind(of ask: Ask) -> AlertKind? {
        switch ask.card["stakes"].string {
        case "security": return .security
        case "prod": return .prod
        default: break
        }
        if ask.gate == "release" || ask.gate == "prod" { return .prod }
        let words = Set((ask.headline + " " + ask.ask).lowercased().split { !$0.isLetter }.map(String.init))
        if !words.isDisjoint(with: securityWords) { return .security }
        if ask.gate != nil { return .gate }
        if !words.isDisjoint(with: prodWords) { return .prod }
        return nil
    }

    private static let securityWords: Set<String> = [
        "security", "secret", "secrets", "password", "passwords", "credential", "credentials", "leak", "leaks", "leaked",
        "vulnerability", "vulnerable", "exposed", "breach",
    ]
    private static let prodWords: Set<String> = ["prod", "production"]

    private static func thread(work: String?, asker: String?, fallback: String) -> String {
        if let work { return "item:\(work)" }
        if let asker { return "agent:\(Need.asker(asker))" }
        return "ask:\(fallback)"
    }

    private static func clipped(_ text: String, to limit: Int = 180) -> String {
        let flat = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return flat.count > limit ? String(flat.prefix(limit)).trimmed + "…" : flat
    }
}

/// The keys already told about, kept across launches so no ask is told twice. On its first read it only learns what
/// is open, so a new install never floods the owner with every old ask.
nonisolated struct AlertLedger: Equatable, Sendable {
    /// The most keys kept; the oldest go first. Ask ids never come back, so forgetting old ones costs nothing.
    static let limit = 500
    /// The most notifications one read posts on its own; the rest go in one "more" notification.
    static let burst = 3

    /// A stuck agent with no ask is known by its session: the key is let go once it stops waiting, so its next wait
    /// notifies again.
    static let sessionPrefix = "session:"

    private(set) var seen: [String]
    private(set) var primed: Bool

    init(stored: [String]?) {
        seen = stored ?? []
        primed = stored != nil
    }

    /// The alerts not told before, of the kinds not switched off. Every new key counts as told, switched off or not,
    /// so switching a kind on later never posts what it missed.
    mutating func take(_ alerts: [Alert], off: Set<AlertKind> = []) -> [Alert] {
        let known = Set(seen)
        let fresh = alerts.filter { !known.contains($0.key) }
        seen += fresh.map(\.key)
        if seen.count > Self.limit { seen.removeFirst(seen.count - Self.limit) }
        defer { primed = true }
        guard primed else { return [] }
        return fresh.filter { !off.contains($0.kind) }
    }

    /// Lets go of stuck agents' keys that are no longer open, so each new wait notifies. Ask ids never come back, so
    /// theirs stay.
    mutating func release(keeping open: Set<String>) {
        seen.removeAll { $0.hasPrefix(Self.sessionPrefix) && !open.contains($0) }
    }

    /// The fresh alerts posted each on its own, and how many more go in one summary.
    static func split(_ fresh: [Alert]) -> (each: [Alert], more: Int) {
        (Array(fresh.prefix(burst)), max(fresh.count - burst, 0))
    }
}

/// The one Needs you count, as the Dock badge and the menu bar show it: only in the owner's own window.
nonisolated enum NeedsYouCount {
    static func of(_ board: TodaySnapshot?) -> Int {
        guard let board, board.owner, board.hidden == nil else { return 0 }
        return board.needsYouCount
    }

    /// The Dock badge's words; none at zero.
    static func badge(_ board: TodaySnapshot?) -> String? {
        let count = of(board)
        return count == 0 ? nil : count > 99 ? "99+" : "\(count)"
    }
}
