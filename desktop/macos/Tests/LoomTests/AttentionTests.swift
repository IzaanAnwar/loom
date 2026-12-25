import Foundation
import Testing
@testable import Loom

/// The Dock badge's count, which asks notify and how often, and the menu bar's rows, from stand-in Today answers.
@MainActor @Suite struct AttentionTests {
    /// A Today read; `needsYou` is loom's own count (`needs_you::count`), which sessions' questions and reviews never add to.
    private static func board(cards: [JSON] = [], asks: Int = 0, reviews: Int = 0, owner: Bool = true, hidden: JSON = .null,
                              needsYou: Int? = nil) throws -> TodaySnapshot {
        let questions: [JSON] = (0..<asks).map { ["id": .string("M-\($0)"), "text": "Which name?", "at": "2026-12-20T10:00:00Z"] }
        let prs: [JSON] = (0..<reviews).map { ["url": .string("https://github.com/acme/app/pull/\($0)")] }
        let json: JSON = [
            "date": "2026-12-24", "owner": .bool(owner), "decisions": [], "asks": .array(questions), "reviews": .array(prs),
            "blocked": [], "today": [], "in_progress": [], "done_today": [], "warnings": [], "hidden": hidden,
            "me": ["id": "owner", "name": "Sam"], "cards": .array(cards),
        ]
        var board = try JSONDecoder().decode(TodaySnapshot.self, from: JSONEncoder().encode(json))
        if let needsYou { board.needsYou = ["rows": [], "count": .number(Double(needsYou)), "hidden": []] }
        return board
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
        let board = try Self.board(cards: [Self.ask("D-1", "Rename the module?")], asks: 2, reviews: 1, needsYou: 1)
        #expect(NeedsYouCount.of(board) == board.needsYouCount)
        #expect(NeedsYouCount.badge(board) == "1", "loom's count: questions and reviews are not added in")
    }

    @Test func badgeIsEmptyAtZeroAndOutsideTheOwnersWindow() throws {
        #expect(NeedsYouCount.badge(try Self.board()) == nil)
        #expect(NeedsYouCount.badge(nil) == nil)
        #expect(NeedsYouCount.badge(try Self.board(asks: 3, owner: false, needsYou: 3)) == nil)
        #expect(NeedsYouCount.badge(try Self.board(asks: 3, hidden: ["reason": "agent_session"], needsYou: 3)) == nil)
    }

    @Test func badgeCapsAtNinetyNine() throws {
        #expect(NeedsYouCount.badge(try Self.board(needsYou: 120)) == "99+")
    }

    @Test func badgeFollowsTheModelLive() async throws {
        let model = TodayModel()
        let outlet = RecordingOutlet()
        let attention = Attention(model: model, outlet: outlet, defaults: try Self.defaults())
        attention.start()
        #expect(outlet.badges.last == .some(nil))
        model.snapshot = try Self.board(needsYou: 2)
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
        let (model, core, attention, revealed) = try await Self.approving([Self.ask("D-1", "Release 1", gate: "release")])
        await attention.handle(AlertResponse(choice: .notNow, ask: "D-1", session: nil))
        #expect(await core.sent.isEmpty)
        #expect(revealed.count == 0)
        #expect(model.snapshot?.cards.count == 1)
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

    @Test func theMenuBarRowsAreWhatItsCountCounts() throws {
        let board = try Self.board(asks: 2, reviews: 1, needsYou: 0)
        #expect(NeedsYouCount.of(board) == 0)
        #expect(PanelNeeds.top(board).isEmpty, "no question rows under “Nothing needs you”")
        #expect(board.fromSessions == 3, "they show on their own line")
    }

    @Test func eachRowHasOneFittingAnswer() throws {
        let board = try Self.board(cards: [
            Self.ask("D-1", "Approve the done gate for the billing work", gate: "done", proof: true),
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

    @Test func securityAndProdRowsOpenToBeReadFirst() throws {
        let board = try Self.board(cards: [
            Self.ask("D-1", "Rotate the leaked password now?", options: ["Rotate it now"], kind: "decision"),
            Self.ask("D-2", "Turn the prod flag on?", options: ["Turn it on"], kind: "decision"),
            Self.ask("D-3", "Release 3", gate: "release", proof: true),
        ])
        for need in Need.all(board) { #expect(PanelNeeds.Action(need) == .open, "\(need.id)") }
    }

    // MARK: Approving from a notification

    /// An approval loom took: exactly the answer, with what he read.
    private static func expectApproval(_ sent: [Sent], _ id: String) {
        // Reads after it don't count.
        let sent = sent.filter { $0.op == .decisionAnswer }
        #expect(sent.count == 1)
        #expect(sent.first?.args["id"].string == id && sent.first?.args["answer"].string == "Approve")
        #expect(sent.first?.args["seen"]["what"].string != nil, "with what he read")
    }

    @Test func approvingAPlainGateWaitsForUndoWhereLoomShowsIt() async throws {
        let (model, core, attention, revealed) = try await Self.approving([Self.ask("D-1", "Done gate", gate: "done")])
        await attention.handle(AlertResponse(choice: .approve, ask: "D-1", session: nil))
        #expect(await core.sent.isEmpty, "it waits for Undo, the way a click in the list does")
        #expect(model.drafts.waiting?.id == "D-1")
        #expect(revealed.count == 1 && model.wantedAsk == "D-1", "loom opens at the ask, where Undo is")
        model.drafts.flush()
        await Self.settle()
        Self.expectApproval(await core.sent, "D-1")
    }

    @Test func approvingAGateBehindTouchIDAsksAtOnceAndShowsIt() async throws {
        let (model, core, attention, revealed) = try await Self.approving([Self.ask("D-2", "Release 2", gate: "release", proof: true)])
        await attention.handle(AlertResponse(choice: .approve, ask: "D-2", session: nil))
        await Self.settle()
        Self.expectApproval(await core.sent, "D-2")
        #expect(revealed.count == 1)
        #expect(model.wantedAsk == "D-2")
    }

    @Test func approveNeverSendsForAnUnknownAskANonGateOrAPlan() async throws {
        var plan = Self.ask("D-5", "Plan for ITEM-9", gate: "plan")
        plan = .object(plan.object.merging(["plan": ["parent": "ITEM-9", "items": []]]) { _, new in new })
        let (_, core, attention, revealed) = try await Self.approving([
            Self.ask("D-4", "Which?", options: ["A", "B"], kind: "decision"), plan,
        ])
        for id in ["D-3", "D-4", "D-5"] { await attention.handle(AlertResponse(choice: .approve, ask: id, session: nil)) }
        #expect(await core.sent.isEmpty)
        #expect(revealed.count == 3)
    }

    @Test func aRefusedApprovalShowsTheAsk() async throws {
        let (model, core, attention, revealed) = try await Self.approving([Self.ask("D-6", "Done gate", gate: "done")])
        await core.refuse()
        await attention.handle(AlertResponse(choice: .approve, ask: "D-6", session: nil))
        #expect(revealed.count == 1)
        #expect(model.wantedAsk == "D-6")
        model.drafts.flush()
        await Self.settle()
        #expect(model.failure?.on == "D-6", "the refusal says why on the ask he is looking at")
    }

    // MARK: The watch loop

    @Test func keepWatchingStartsOneLoopHoweverOftenAsked() async throws {
        let core = CountingLoom()
        let model = TodayModel(client: core)
        model.isSeen = { false }
        model.keepWatching()
        model.keepWatching()
        model.keepWatching()
        await Self.settle()
        model.stopWatching()
        #expect(await core.starts == 1)
    }

    @Test func unseenLoomIsAskedEveryTwentySecondsAndNoSooner() {
        #expect(TodayModel.unseenPoll >= .seconds(20))
        for since in [Duration.zero, .seconds(3), .seconds(19.9)] { #expect(!TodayModel.asks(seen: false, since: since)) }
        #expect(TodayModel.asks(seen: false, since: .seconds(20)))
        #expect(TodayModel.asks(seen: true, since: .zero))
    }

    @Test func unseenLoomReadsAndRetriesNoFasterThanItAsks() throws {
        #expect(TodayModel.retry(seen: false) >= .seconds(20))
        #expect(TodayModel.retry(seen: true) == .seconds(3))
        #expect(try #require(TodayModel.readPause(facts: true, seen: false)) >= .seconds(20))
        #expect(try #require(TodayModel.readPause(facts: false, seen: false)) >= .seconds(20))
    }

    // MARK: Which windows count as seen

    @Test func theKeyPanelAndUncoveredNormalWindowsCountTheMenuBarItemNever() {
        typealias W = LoomWindows.Facts
        // The main window, an item's window or Settings, on screen and uncovered.
        #expect(LoomWindows.counts(W(normalLevel: true, visible: true, key: false, uncovered: true)))
        // The open menu bar panel: above the normal level, holding the keyboard.
        #expect(LoomWindows.counts(W(normalLevel: false, visible: true, key: true, uncovered: true)))
        // The menu bar item: on screen, above the normal level, never key.
        #expect(!LoomWindows.counts(W(normalLevel: false, visible: true, key: false, uncovered: true)))
        // A closed panel kept by SwiftUI, a covered window, a minimised one.
        #expect(!LoomWindows.counts(W(normalLevel: false, visible: false, key: false, uncovered: false)))
        #expect(!LoomWindows.counts(W(normalLevel: true, visible: true, key: false, uncovered: false)))
        #expect(!LoomWindows.counts(W(normalLevel: true, visible: true, key: true, uncovered: true, minimised: true)))
    }

    // MARK: Merges

    @Test func aMergeIsNeverOneClickFromTheMenuBarOrANotification() async throws {
        var board = try Self.board(cards: [
            Self.ask("D-1", "Merge app#41?", gate: "done"),
            Self.ask("D-2", "Release 2", gate: "release"),
        ])
        board.needsYou = ["rows": [["id": "app#41", "kind": "merge", "what": "Merge app#41"]], "hidden": ["D-1"]]
        let actions = Dictionary(uniqueKeysWithValues: PanelNeeds.top(board, limit: 5).map { ($0.id, PanelNeeds.Action($0)) })
        #expect(actions["app#41"] == .open)
        #expect(actions["D-1"] == nil, "the merge row stands for it")
        #expect(Alerts.make(board, sessions: []).map(\.key) == ["ask:D-2"])

        let (model, core, attention, revealed) = try await Self.approving([])
        model.snapshot = board
        await attention.handle(AlertResponse(choice: .approve, ask: "D-1", session: nil))
        #expect(await core.sent.isEmpty)
        #expect(revealed.count == 1)
    }

    @Test func aReadyToMergeLineIsNeverApprovedFromANotification() async throws {
        var ready = Self.ask("D-7", "app#42 is ready to merge", gate: "done")
        ready = .object(ready.object.merging(["merge": ["line": "ready", "pr": "app#42"]]) { _, new in new })
        let (_, core, attention, revealed) = try await Self.approving([ready])
        #expect(Ask(card: ready).isReadyToMerge)
        await attention.handle(AlertResponse(choice: .approve, ask: "D-7", session: nil))
        #expect(await core.sent.isEmpty)
        #expect(revealed.count == 1)
    }

    // MARK: Notifications through Attention

    @Test func permissionDeniedPostsNothingButRecordsWhatWasOpen() async throws {
        let model = TodayModel()
        let outlet = RecordingOutlet()
        outlet.answer = .denied
        let defaults = try Self.defaults()
        defaults.set([String](), forKey: Preference.alertsSeen.rawValue)
        let attention = Attention(model: model, outlet: outlet, defaults: defaults)
        attention.start()
        model.snapshot = try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release")])
        await Self.settle()
        #expect(outlet.posted.isEmpty)
        #expect(defaults.stringArray(forKey: Preference.alertsSeen.rawValue) == ["ask:D-1"])
        #expect(attention.permission == .denied)
    }

    @Test func aFloodPostsThreeThenASummaryThatGoesWithItsAsks() async throws {
        let model = TodayModel()
        let outlet = RecordingOutlet()
        let defaults = try Self.defaults()
        defaults.set([String](), forKey: Preference.alertsSeen.rawValue)
        let attention = Attention(model: model, outlet: outlet, defaults: defaults)
        attention.start()
        let gates = (1...5).map { Self.ask("D-\($0)", "Release \($0)", gate: "release") }
        model.snapshot = try Self.board(cards: gates)
        await Self.settle()
        #expect(outlet.posted.map(\.key) == ["ask:D-1", "ask:D-2", "ask:D-3"])
        #expect(outlet.more == [2])
        model.snapshot = try Self.board(cards: Array(gates.prefix(4)))
        await Self.settle()
        #expect(!outlet.withdrawn.contains(Attention.moreKey), "D-4 is still open")
        model.snapshot = try Self.board(cards: Array(gates.prefix(3)))
        await Self.settle()
        #expect(outlet.withdrawn.contains(Attention.moreKey))
    }

    @Test func aRelaunchTakesAwayNotificationsOfAsksClosedMeanwhile() async throws {
        let model = TodayModel()
        let outlet = RecordingOutlet()
        outlet.inCenter = ["ask:D-old", "ask:D-1", Attention.moreKey]
        let defaults = try Self.defaults()
        defaults.set(["ask:D-old", "ask:D-1"], forKey: Preference.alertsSeen.rawValue)
        let attention = Attention(model: model, outlet: outlet, defaults: defaults)
        attention.start()
        model.snapshot = try Self.board(cards: [Self.ask("D-1", "Release 1", gate: "release")])
        await Self.settle()
        #expect(outlet.withdrawn == ["ask:D-old"])
        #expect(outlet.posted.isEmpty)
    }

    @Test func aStuckAgentCountsFromTenMinutes() throws {
        let board = try Self.board()
        #expect(Alerts.make(board, sessions: [try Self.session("s1", state: "waits", minutes: 9)]).isEmpty)
        #expect(Alerts.make(board, sessions: [try Self.session("s1", state: "waits", minutes: 10)]).map(\.key) == ["session:s1"])
    }

    @Test func aStuckAgentNotifiesAgainOnItsNextWait() async throws {
        let model = TodayModel()
        let outlet = RecordingOutlet()
        let defaults = try Self.defaults()
        defaults.set([String](), forKey: Preference.alertsSeen.rawValue)
        let attention = Attention(model: model, outlet: outlet, defaults: defaults)
        attention.start()
        model.snapshot = try Self.board()
        model.liveSessions = [try Self.session("s1", state: "waits", minutes: 12)]
        await Self.settle()
        model.liveSessions = [try Self.session("s1", state: "working", minutes: 1)]
        await Self.settle()
        model.liveSessions = [try Self.session("s1", state: "waits", minutes: 11)]
        await Self.settle()
        #expect(outlet.posted.map(\.key) == ["session:s1", "session:s1"])
    }

    @Test func theLedgerIsSavedOnlyWhenItChanges() async throws {
        let model = TodayModel()
        let defaults = try #require(CountingDefaults(suiteName: "loom.tests.attention.\(UUID().uuidString)"))
        defaults.set([String](), forKey: Preference.alertsSeen.rawValue)
        defaults.writes = 0
        let attention = Attention(model: model, outlet: RecordingOutlet(), defaults: defaults)
        attention.start()
        let gate = Self.ask("D-1", "Release 1", gate: "release")
        model.snapshot = try Self.board(cards: [gate])
        await Self.settle()
        #expect(defaults.writes == 1)
        for minutes in 1...4 {
            model.snapshot = try Self.board(cards: [gate], asks: minutes)
            await Self.settle()
        }
        #expect(defaults.writes == 1)
    }

    private static func approving(_ cards: [JSON]) async throws -> (TodayModel, RecordingLoom, Attention, Counter) {
        let core = RecordingLoom()
        let model = TodayModel(client: core)
        model.snapshot = try board(cards: cards)
        let attention = Attention(model: model, outlet: RecordingOutlet(), defaults: try defaults())
        let revealed = Counter()
        attention.reveal = { revealed.count += 1 }
        return (model, core, attention, revealed)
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
    /// What Notification Center holds from an earlier launch.
    var inCenter: [String] = []
    var answer = AlertPermission.allowed

    func post(_ alert: Alert) { posted.append(alert) }
    func post(more count: Int) { more.append(count) }
    func withdraw(_ keys: [String]) { withdrawn += keys }
    func delivered() async -> [String] { inCenter }
    func badge(_ label: String?) { badges.append(label) }
    func permission(ask: Bool) async -> AlertPermission { answer }
    func listen(_ handle: @escaping @MainActor (AlertResponse) async -> Void) {}
}

@MainActor final class Counter {
    var count = 0
}

/// One call a stand-in core took.
struct Sent: Equatable, Sendable {
    let op: LoomOp
    let args: JSON
}

/// A core that records each call and answers it, or refuses them all.
actor RecordingLoom: LoomCalls {
    private(set) var sent: [Sent] = []
    private var refusing = false

    func refuse() { refusing = true }

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        if refusing { throw StandInRefusal(op: op) }
        sent.append(Sent(op: op, args: try JSONDecoder().decode(JSON.self, from: JSONEncoder().encode(arguments))))
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(JSON.object([:])))
    }

    func poll(after cursor: Int64) throws -> ChangePage { throw StandInRefusal(op: .changesPoll) }
}

/// A core that counts how often it is asked what changed: the first ask starts a watch loop.
actor CountingLoom: LoomCalls {
    private(set) var starts = 0
    private(set) var polls = 0

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        throw StandInRefusal(op: op)
    }

    func poll(after cursor: Int64) throws -> ChangePage {
        if cursor < 0 { starts += 1 } else { polls += 1 }
        return try JSONDecoder().decode(ChangePage.self, from: Data(#"{"next_seq": 1, "changed": false, "has_more": false, "has_facts": false}"#.utf8))
    }
}

/// Counts the ledger's writes.
final class CountingDefaults: UserDefaults, @unchecked Sendable {
    var writes = 0

    override func set(_ value: Any?, forKey key: String) {
        if key == Preference.alertsSeen.rawValue { writes += 1 }
        super.set(value, forKey: key)
    }
}
