import Foundation
import Testing
@testable import Loom

/// The Dock badge's count, which asks notify and how often, and the menu bar's rows, from stand-in Today answers.
@MainActor @Suite struct AttentionTests {
    private static func board(cards: [JSON] = [], asks: Int = 0, reviews: Int = 0, owner: Bool = true, hidden: JSON = .null) throws -> TodaySnapshot {
        let questions: [JSON] = (0..<asks).map { ["id": .string("M-\($0)"), "text": "Which name?", "at": "2026-12-20T10:00:00Z"] }
        let prs: [JSON] = (0..<reviews).map { ["url": .string("https://github.com/acme/app/pull/\($0)")] }
        let json: JSON = [
            "date": "2026-12-24", "owner": .bool(owner), "decisions": [], "asks": .array(questions), "reviews": .array(prs),
            "blocked": [], "today": [], "in_progress": [], "done_today": [], "warnings": [], "hidden": hidden,
            "me": ["id": "owner", "name": "Sam"], "cards": .array(cards),
        ]
        return try JSONDecoder().decode(TodaySnapshot.self, from: JSONEncoder().encode(json))
    }

    private static func ask(_ id: String, _ what: String, gate: String? = nil, proof: Bool = false, at: String = "2026-12-20T10:00:00Z",
                            options: [String] = ["Approve", "Reject"], kind: String = "approval", work: String? = nil) -> JSON {
        JSON.args([
            "id": .string(id), "kind": .string(kind), "what": .string(what), "headline": .string(what), "ask": .string(what),
            "gate_for": gate.map(JSON.string), "options": .array(options.map(JSON.string)), "session_name": "Kai",
            "opened_at": .string(at), "needs_proof": ["approve": .bool(proof), "drop": .bool(proof)],
            "work": work.map { ["id": .string($0)] },
        ])
    }

    private static func session(_ id: String, state: String, minutes: Int, ask: String? = nil, ended: Bool = false) throws -> AgentBoard.LiveSession {
        let json = JSON.args([
            "id": .string(id), "name": "Kai", "state": .string(state), "minutes": .number(Double(minutes)), "line": "Waits on the release",
            "ask_id": ask.map(JSON.string), "ended_at": ended ? "2026-12-24T09:00:00Z" : nil,
        ])
        return try JSONDecoder().decode(AgentBoard.LiveSession.self, from: JSONEncoder().encode(json))
    }

    // MARK: Dock badge

    @Test func badgeIsTheNeedsYouCount() throws {
        let board = try Self.board(cards: [Self.ask("D-1", "Rename the module?")], asks: 2, reviews: 1)
        #expect(NeedsYouCount.of(board) == board.needsYouCount)
        #expect(NeedsYouCount.badge(board) == "4")
    }

    @Test func badgeIsEmptyAtZeroAndOutsideTheOwnersWindow() throws {
        #expect(NeedsYouCount.badge(try Self.board()) == nil)
        #expect(NeedsYouCount.badge(nil) == nil)
        #expect(NeedsYouCount.badge(try Self.board(asks: 3, owner: false)) == nil)
        #expect(NeedsYouCount.badge(try Self.board(asks: 3, hidden: ["reason": "agent_session"])) == nil)
    }

    @Test func badgeCapsAtNinetyNine() throws {
        #expect(NeedsYouCount.badge(try Self.board(asks: 120)) == "99+")
    }

    @Test func badgeFollowsTheModelLive() async throws {
        let model = TodayModel()
        let outlet = RecordingOutlet()
        let attention = Attention(model: model, outlet: outlet, defaults: try Self.defaults())
        attention.start()
        #expect(outlet.badges.last == .some(nil))
        model.snapshot = try Self.board(asks: 2)
        await Self.settle()
        #expect(outlet.badges.last == "2")
        attention.showsBadge = false
        #expect(outlet.badges.last == .some(nil))
    }

    // MARK: Which asks notify

    @Test func prodSecurityAndGatesNotifyAndTheRestWaitQuietly() throws {
        let board = try Self.board(cards: [
            Self.ask("D-1", "Rename the settings module?", options: ["A", "B"], kind: "decision"),
            Self.ask("D-2", "Release acme 2.14", gate: "release", proof: true),
            Self.ask("D-3", "The QA password can be read in the run logs", options: ["Rotate it", "Leave it"], kind: "decision"),
            Self.ask("D-4", "Approve the done gate for ITEM-3", gate: "done"),
        ])
        let alerts = Alerts.make(board, sessions: [])
        #expect(alerts.map(\.key) == ["ask:D-3", "ask:D-2", "ask:D-4"])
        #expect(alerts.map(\.kind) == [.security, .prod, .gate])
        #expect(alerts.map(\.approval) == [.none, .withProof, .direct])
    }

    @Test func loomsOwnStakesWin() throws {
        var card = Self.ask("D-5", "Turn on the new pricing page", options: ["Yes", "No"], kind: "decision")
        card = .object(card.object.merging(["stakes": "security"]) { _, new in new })
        #expect(Alerts.make(try Self.board(cards: [card]), sessions: []).first?.kind == .security)
    }

    @Test func aStuckOrStoppedAgentNotifiesOnceWithItsAsk() throws {
        let board = try Self.board(cards: [Self.ask("D-6", "Which colour?", options: ["Blue", "Green"], kind: "decision"),
                                           Self.ask("D-7", "Release acme 2.15", gate: "release", proof: true)])
        let sessions = [
            try Self.session("s1", state: "waits", minutes: 25, ask: "D-6"),
            try Self.session("s2", state: "waits", minutes: 3, ask: "D-8"),
            try Self.session("s3", state: "quiet", minutes: 90, ask: "D-7", ended: true),
            try Self.session("s4", state: "working", minutes: 40),
        ]
        let alerts = Alerts.make(board, sessions: sessions)
        // s3's ask is D-7, already a prod alert: one notice for the ask, not two.
        #expect(alerts.map(\.key) == ["ask:D-7", "ask:D-6"])
        #expect(alerts.last?.kind == .agent)
        #expect(alerts.last?.session == "s1")
    }

    @Test func nothingNotifiesOutsideTheOwnersWindow() throws {
        let card = Self.ask("D-9", "Release acme 2.16", gate: "release")
        #expect(Alerts.make(try Self.board(cards: [card], owner: false), sessions: []).isEmpty)
    }

    // MARK: De-duplication

    @Test func aFirstReadOnlyLearnsWhatIsOpen() throws {
        var ledger = AlertLedger(stored: nil)
        let alerts = Alerts.make(try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release")]), sessions: [])
        #expect(ledger.take(alerts).isEmpty)
        #expect(ledger.seen == ["ask:D-1"])
    }

    @Test func anAskNotifiesOnceAcrossReadsAndLaunches() throws {
        var ledger = AlertLedger(stored: [])
        let first = Alerts.make(try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release")]), sessions: [])
        #expect(ledger.take(first).map(\.key) == ["ask:D-1"])
        #expect(ledger.take(first).isEmpty)
        let both = Alerts.make(try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release"),
                                                      Self.ask("D-2", "Release 2", gate: "prod")]), sessions: [])
        #expect(ledger.take(both).map(\.key) == ["ask:D-2"])
        var relaunched = AlertLedger(stored: ledger.seen)
        #expect(relaunched.take(both).isEmpty)
    }

    @Test func aKindSwitchedOffNeverPostsItsBacklogLater() throws {
        var ledger = AlertLedger(stored: [])
        let alerts = Alerts.make(try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release")]), sessions: [])
        #expect(ledger.take(alerts, off: [.prod]).isEmpty)
        #expect(ledger.take(alerts).isEmpty)
    }

    @Test func theLedgerForgetsOnlyItsOldest() {
        var ledger = AlertLedger(stored: (0..<AlertLedger.limit).map { "ask:D-\($0)" })
        let alert = Alert(key: "ask:D-new", kind: .gate, thread: "t", title: "", subtitle: "", body: "", ask: nil, session: nil, approval: .none)
        _ = ledger.take([alert])
        #expect(ledger.seen.count == AlertLedger.limit)
        #expect(ledger.seen.first == "ask:D-1")
        #expect(ledger.seen.last == "ask:D-new")
    }

    @Test func aFloodPostsThreeAndOneSummary() {
        let alerts = (0..<7).map { Alert(key: "ask:D-\($0)", kind: .prod, thread: "t", title: "", subtitle: "", body: "", ask: nil, session: nil, approval: .none) }
        let (each, more) = AlertLedger.split(alerts)
        #expect(each.count == 3)
        #expect(more == 4)
    }

    @Test func attentionPostsEachNewAskOnceAndWithdrawsClosedOnes() async throws {
        let model = TodayModel()
        let outlet = RecordingOutlet()
        let defaults = try Self.defaults()
        defaults.set([String](), forKey: Preference.alertsSeen.rawValue)
        let attention = Attention(model: model, outlet: outlet, defaults: defaults)
        attention.start()
        model.snapshot = try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release", proof: true, work: "ITEM-1")])
        await Self.settle()
        model.snapshot = try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release", proof: true, work: "ITEM-1"),
                                                Self.ask("D-2", "Rename it?", options: ["A", "B"], kind: "decision")])
        await Self.settle()
        #expect(outlet.posted.map(\.key) == ["ask:D-1"])
        #expect(outlet.posted.first?.thread == "item:ITEM-1")
        model.snapshot = try Self.board()
        await Self.settle()
        #expect(outlet.withdrawn == ["ask:D-1"])
        #expect(defaults.stringArray(forKey: Preference.alertsSeen.rawValue) == ["ask:D-1"])
    }

    @Test func notNowAnswersNothing() async throws {
        let model = TodayModel(client: RefusingLoom())
        let attention = Attention(model: model, outlet: RecordingOutlet(), defaults: try Self.defaults())
        model.snapshot = try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release")])
        await attention.handle(AlertResponse(choice: .notNow, ask: "D-1", session: nil))
        #expect(model.snapshot?.cards.count == 1)
        #expect(model.failure == nil)
    }

    // MARK: Menu bar rows

    @Test func theMenuBarShowsStakesFirstThenTheOldest() throws {
        let board = try Self.board(cards: [
            Self.ask("D-1", "Rename it?", at: "2026-12-01T10:00:00Z", options: ["A", "B"], kind: "decision"),
            Self.ask("D-2", "Pick a colour", at: "2026-12-02T10:00:00Z", options: ["A", "B"], kind: "decision"),
            Self.ask("D-3", "Release 3", gate: "release", proof: true, at: "2026-12-20T10:00:00Z"),
            Self.ask("D-4", "Ship the docs", at: "2026-12-21T10:00:00Z", options: ["Done"], kind: "task"),
        ])
        #expect(PanelNeeds.top(board).map(\.id) == ["D-3", "D-1", "D-2"])
    }

    @Test func eachRowHasOneFittingAnswer() throws {
        let board = try Self.board(cards: [
            Self.ask("D-1", "Release 1", gate: "release", proof: true),
            Self.ask("D-2", "Approve the done gate", gate: "done"),
            Self.ask("D-3", "Ship the docs", options: ["Done"], kind: "task"),
            Self.ask("D-4", "Go ahead with the plan?", options: ["Go ahead"], kind: "decision"),
            Self.ask("D-5", "Which?", options: ["A", "B"], kind: "decision"),
        ], reviews: 1)
        let actions = Dictionary(uniqueKeysWithValues: Need.all(board).map { ($0.id, PanelNeeds.Action($0)) })
        #expect(actions["D-1"] == .approve(proof: true))
        #expect(actions["D-2"] == .approve(proof: false))
        #expect(actions["D-3"] == .done)
        #expect(actions["D-4"] == .answer("Go ahead"))
        #expect(actions["D-5"] == .open)
        #expect(actions["https://github.com/acme/app/pull/0"] == .review(URL(string: "https://github.com/acme/app/pull/0")!))
    }

    @Test func theThrottleSwitchWaitsForLoomsOperations() {
        #expect((LoomOp(rawValue: "throttle.on") == nil) == (LoomOp(rawValue: "throttle.off") == nil))
    }

    private static func defaults() throws -> UserDefaults {
        let name = "loom.tests.attention.\(UUID().uuidString)"
        return try #require(UserDefaults(suiteName: name))
    }

    /// Lets the observation callbacks and posting tasks run.
    private static func settle() async {
        for _ in 0..<5 { await Task.yield() }
        try? await Task.sleep(for: .milliseconds(20))
    }
}

/// Records what would reach the desktop, so no test posts a real notification.
@MainActor final class RecordingOutlet: AlertOutlet {
    var posted: [Alert] = []
    var more: [Int] = []
    var withdrawn: [String] = []
    var badges: [String?] = []

    func post(_ alert: Alert) { posted.append(alert) }
    func post(more count: Int) { more.append(count) }
    func withdraw(_ keys: [String]) { withdrawn += keys }
    func badge(_ label: String?) { badges.append(label) }
    func permission(ask: Bool) async -> AlertPermission { .allowed }
    func listen(_ handle: @escaping @MainActor (AlertResponse) async -> Void) {}
}

/// A core that takes nothing.
actor RefusingLoom: LoomCalls {
    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        throw StandInRefusal(op: op)
    }

    func poll(after cursor: Int64) throws -> ChangePage { throw StandInRefusal(op: .changesPoll) }
}
