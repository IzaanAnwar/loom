import AppKit
import Observation

/// Where an open item sits, as loom reads it from what is asked, what runs and what its PR does.
nonisolated enum Place: String, Decodable, CaseIterable, Identifiable, Sendable {
    case workedOn = "worked_on"
    case inReview = "in_review"
    case readyToShip = "ready_to_ship"
    case notMoving = "not_moving"

    var id: Self { self }
    var title: String {
        switch self {
        case .workedOn: "Being worked on"
        case .inReview: "In review"
        case .readyToShip: "Ready to ship"
        case .notMoving: "Not moving"
        }
    }
}

/// An item as Today and Work list it: its stage (from facts), its PR and that PR's CI, and who is on it.
nonisolated struct AgentCard: Decodable, Identifiable, Hashable, Sendable {
    nonisolated struct PullRequest: PullRequestFacts, Decodable, Hashable, Sendable {
        let number: Int
        let title: String?
        let url: URL
        let state: PullRequestState
        let checks: Checks

        private enum CodingKeys: String, CodingKey { case number, title, url, state, checks = "ci" }
    }

    let id: String
    var title: String
    /// The item as people call it.
    let short: String
    let stage: String
    /// Where it sits; nothing for a planned or finished item.
    var place: Place?
    let pr: PullRequest?
    let on: String?
    let state: String?
    var horizon: String?
    var planRank: Double?
    let repo: String?
    let parentID: String?
    let areas: [String]?
    let accountable: String?
    /// When its state last changed.
    let stateSince: String?
    /// When it reached its stage, and the fact that moved it there.
    let stageSince: String?
    let stageCause: StageCause?
    /// The open ask waiting on it (merge_gate, gate, review, approval, decision): the owner's window only.
    let ask: String?
    let askID: String?
    let askName: String?
    /// The live session on it and how it is doing.
    let health: SessionHealth?
    /// The shared item it carries out, on the hub this laptop is linked to.
    let sharedID: String?
    /// When it finished, by loom's one rule: when it turned done, else when it shipped.
    let finished: String?
    /// Started, with no session on it and nothing moved for a week: Work's Stale list.
    var stale: Bool?
    /// Snoozed until this day (`YYYY-MM-DD`).
    var snoozedUntil: String?
    /// Blocked by hand, with a reason on its record.
    var blocked: Bool?

    enum CodingKeys: String, CodingKey {
        case id, title, short, stage, place, pr, on, state, horizon, repo, areas, ask, health
        case askID = "ask_id"
        case askName = "ask_name"
        case planRank = "plan_rank"
        case parentID = "parent_id"
        case accountable = "accountable_id"
        case stateSince = "state_since"
        case stageSince = "stage_since"
        case stageCause = "stage_cause"
        case sharedID = "shared_id"
        case finished = "finished_at"
        case stale, blocked
        case snoozedUntil = "snoozed_until"
    }

    /// Done, or shipped as loom counts it (verified on QA or in prod): it has a finish time.
    var isDone: Bool { state == "done" || finishedAt != nil }
    var finishedAt: Date? { finished?.loomDate }
}

/// The fact that last moved an item's stage.
nonisolated struct StageCause: Decodable, Hashable, Sendable {
    let kind: String
    let actor: String
}

/// A live session on an item: working, quiet for `minutes`, or waiting on the owner.
nonisolated struct SessionHealth: Decodable, Hashable, Sendable {
    let session: String
    let state: SessionState
    let minutes: Int

    /// "Fern is working", "Moss is quiet for 38m", "Ember waits on you".
    var words: String { state.words(session, minutes: minutes) }
}

/// How a session is doing, as loom words it: at work, waiting on the owner, quiet, or gone. One set of words for it
/// everywhere it shows.
nonisolated enum SessionState: Decodable, Hashable, Sendable {
    case working, waits, quiet, gone

    init(_ word: String?) {
        switch word {
        // "idle" is the room's word for between turns: at work until loom calls it quiet.
        case "working", "busy", "running", "live", "idle": self = .working
        case "waits": self = .waits
        case "quiet": self = .quiet
        default: self = .gone
        }
    }

    init(from decoder: Decoder) throws {
        self.init(try decoder.singleValueContainer().decode(String?.self))
    }

    /// A run's state as one reading of loom's: quiet when loom says so, else what its exec state means. A run's mark and
    /// word come from it together, so they never disagree.
    init(run: JSON) {
        if run["quiet"].bool { self = .quiet; return }
        switch run["exec_state"].string {
        case "running", "validating": self = .working
        case "awaiting_owner": self = .waits
        default: self = .gone
        }
    }

    /// "working", "waits on you", "quiet for 38m".
    func phrase(minutes: Int) -> String {
        switch self {
        case .working: "working"
        case .waits: "waits on you"
        case .quiet, .gone: "quiet for \(age(minutes: minutes))"
        }
    }

    /// "Kaze is working", "Aki waits on you", "Moss is quiet for 38m".
    func words(_ name: String, minutes: Int) -> String {
        self == .waits ? "\(name) waits on you" : "\(name) is \(phrase(minutes: minutes))"
    }
}

/// `agent.list`: the agent board's items, the live sessions and the builder slots in use.
nonisolated struct AgentBoard: Decodable, Sendable {
    nonisolated struct LiveSession: Decodable, Identifiable, Hashable, Sendable {
        nonisolated struct Work: Decodable, Hashable, Sendable {
            let id: String
            let title: String
            let short: String
            let stage: String
        }
        let id: String
        let name: String
        let state: SessionState
        let minutes: Int
        /// What it waits for or is on, in one line.
        let line: String
        let askID: String?
        let work: Work?
        /// When it stopped, for one still listed because an ask of its waits.
        let endedAt: String?
        /// The owner put it to rest: only his messages and new work wake it.
        var resting: Bool?

        var isResting: Bool { resting == true }

        enum CodingKeys: String, CodingKey {
            case id, name, state, minutes, line, work
            case askID = "ask_id"
            case endedAt = "ended_at"
            case resting
        }
    }

    nonisolated struct Builders: Decodable, Hashable, Sendable {
        let load: Int
        let limit: Int?
        let full: Bool
    }

    let items: [AgentCard]
    let sessions: [LiveSession]
    let builders: Builders?
}

nonisolated struct TodaySnapshot: Decodable, Equatable, Sendable {
    let date: String
    let owner: Bool
    let decisions: [OwnerAsk]
    let asks: [RoomAsk]
    let reviews: [ReviewLink]
    let blocked: [AgentCard]
    let today: [AgentCard]
    let inProgress: [AgentCard]
    let doneToday: [AgentCard]
    let warnings: [String]
    /// The owner's open asks as full cards, answerable where they are shown.
    var cards: [JSON]
    /// Why this window shows no decisions (`agent_session`, `no_owner`, `not_owner`); nil in the owner's own window.
    let hidden: JSON?
    /// Who this laptop's loom belongs to.
    let me: Person
    /// Full throttle's `{line, until}` while it is on.
    let throttle: JSON?
    /// Whether loom counts the owner away, and until when he said: `{away, away_until}`.
    let presence: JSON?
    /// The owner's asks loom answered for him in the last day, as the digest lists them.
    let decidedForYou: [JSON]?
    /// Needs you as loom's core orders it (`needs_you.get`), read beside Today.
    var needsYou: JSON?

    enum CodingKeys: String, CodingKey {
        case date, owner, decisions, asks, reviews, blocked, today, warnings, cards, hidden, me, throttle, presence
        case inProgress = "in_progress"
        case doneToday = "done_today"
        case decidedForYou = "decided_for_you"
    }

    /// Full throttle's line, while it is on, with when it ends.
    var throttleLine: String? { throttle.flatMap { ThrottleWords.line($0) } }

    nonisolated struct Person: Decodable, Hashable, Sendable {
        let id: String
        let name: String
    }

    /// The one count every surface shows: loom's own (`needs_you::count`, the number `loom now` and `decide list`
    /// say). Sessions' questions and reviews are shown apart and never added in. Without a Needs-you read, the asks
    /// Today lists.
    var needsYouCount: Int {
        needsYou?["count"].int ?? (shownCards.count + mergeRows.count)
    }

    /// Sessions' questions and PRs to review: shown on their own line, out of the count.
    var fromSessions: Int { asks.count + reviews.count }

    /// Scripts run from Needs you that ended lately: what each answered and its last lines.
    var ranScripts: [JSON] { needsYou?["ran"].array ?? [] }

    /// How many rows each section holds, as loom counts them.
    var sections: (decide: Int, chores: Int, approve: Int) {
        let counts = needsYou?["sections"] ?? .null
        return (counts["decide"].int ?? 0, counts["do"].int ?? 0, counts["approve"].int ?? 0)
    }

    /// The bulk buttons: "Merge 8 ready PRs", "Approve Kai's 4 gates".
    var bulk: [JSON] { needsYou?["bulk"].array ?? [] }

    /// Asks their asker didn't confirm are still needed: a quiet fold, out of the count.
    var staleRows: [JSON] { needsYou?["stale"].array ?? [] }

    /// Chores the owner put off with Remind me.
    var later: Int { needsYou?["later"].int ?? 0 }

    /// The ask cards Today lists: all of them, less those a Needs-you row stands for (a ready PR's own line, an ask
    /// folded into its Merge row). Without a Needs-you read, none is left out.
    var shownCards: [JSON] {
        let hidden = Set(needsYou?["hidden"].array.compactMap(\.string) ?? [])
        return cards.filter { !hidden.contains($0["id"].text) }
    }

    /// Every Needs-you row in order, a row's waiting rows and the rows about the same subject right after it.
    var needsYouRows: [JSON] {
        func flat(_ rows: [JSON]) -> [JSON] { rows.flatMap { [$0] + flat($0["under"].array) + flat($0["same"].array) } }
        return flat(needsYou?["rows"].array ?? [])
    }

    /// The rows no ask stands behind: ready PRs to merge.
    var mergeRows: [JSON] { needsYouRows.filter { $0["kind"].string == "merge" } }

    /// The Needs-you row of the ask or PR `id`.
    func needsYouRow(_ id: String) -> JSON? { needsYouRows.first { $0["id"].string == id } }
}

@MainActor
@Observable
final class TodayModel {
    var snapshot: TodaySnapshot? {
        didSet { if let snapshot { drafts.see(Need.all(snapshot)) } }
    }
    var error: String?
    var sharedError: String?
    var shared: [SharedCard] = [] {
        didSet {
            sharedItems = shared.map(BoardItem.init)
            nameRepos()
        }
    }
    var agents: [AgentCard] = [] {
        didSet {
            agentItems = agents.map(BoardItem.init)
            nameRepos()
        }
    }
    /// The cards as Work draws them, made once per change of the cards, not on every read.
    private(set) var sharedItems: [BoardItem] = []
    private(set) var agentItems: [BoardItem] = []
    /// Repos by the names Work shows.
    private(set) var repoNames: [String: String] = [:]
    var liveSessions: [AgentBoard.LiveSession] = []
    /// Each present name's avatar colour, kept across launches while the name stays: see `AvatarColors.assign`.
    private(set) var avatarHues = UserDefaults.standard.object(for: .avatarColors) as? [String: Int] ?? [:]
    var builders: AgentBoard.Builders?
    /// What the last action did, shown briefly at the bottom of the window.
    var notice: String?
    /// Why the last action failed, shown on what it was for until it is dismissed or another one works.
    var failure: Failure?

    struct Failure: Equatable {
        /// The ask, item or message it was for.
        let on: String?
        let text: String
    }
    /// What finished since midnight here, each saying when: loom's list for its day, read against this Mac's clock.
    private(set) var finishedToday: [BoardItem] = []

    /// Each agent's oldest open ask, by `Need.asker(_:)`.
    private(set) var oldestAsks: [String: Need.Open] = [:]
    /// The sessions the sidebar lists, by `Need.asker(_:)`: who raised an ask, and whether it has stopped.
    private var sessionsByAsker: [String: AgentBoard.LiveSession] = [:]
    /// Each item's oldest open ask: Work says its age for an item that waits on you.
    private(set) var oldestAskByItem: [String: Need.Open] = [:]

    func oldestAsk(from name: String) -> Need.Open? { oldestAsks[Need.asker(name)] }

    /// How many open asks each agent has, by `Need.asker(_:)`.
    private(set) var askCounts: [String: Int] = [:]

    func askCount(from name: String) -> Int { askCounts[Need.asker(name), default: 0] }

    /// The listed session an ask came from, by the name the ask carries.
    func session(named name: String?) -> AgentBoard.LiveSession? { name.flatMap { sessionsByAsker[Need.asker($0)] } }

    /// What moved on Work since the owner last looked, and what is stuck.
    private(set) var sinceLooked: WorkSince?
    /// Why the last read of what moved failed, until one works.
    private(set) var workSinceFailure: String?
    private(set) var agentFilter = AgentFilter.active
    /// Which of them `agents` holds: the last answer stays on the page until the new one comes.
    private(set) var agentsShown = AgentFilter.active
    var teammates: [Teammate] = []
    /// What a running action works on (an ask's, an item's or a setting's id): only its own buttons wait for it.
    var acting: Set<String> = []
    /// Whether this Mac is linked to a hub, as the hub's own answer says.
    var hub: Hub { sharedError.map(Hub.failing) ?? hubLink }
    private var hubLink = Hub.checking
    /// The place showing. Moving to another one closes the item panel, and drops a search's landing that no view
    /// took: an item has no context on another page, and a request lives for one navigation.
    var page: Destination = .today {
        didSet {
            guard oldValue != page else { return }
            select(nil)
            openAt = nil
        }
    }
    /// The ask Today scrolls to, by its id or its item's, and the session Room opens, by its id or name: from a link,
    /// an item's Open Ask or a session's card. The page takes it and clears it.
    var wantedAsk: String?
    /// The ask open on Today and on an agent's page: one at a time.
    var openNeed: String?
    /// Every row's answer in the making: what he saw, picked and typed, and what waits for Undo.
    let drafts = Drafts()
    /// The agent whose page shows, by its session's id.
    var shownAgent: String?
    var wantedSession: String?
    /// What each page's operations last answered, so a page shows at once when it comes back.
    @ObservationIgnored var answers = RecentAnswers(limit: 64)
    /// The Insights tab ⌘K asked for by an old page's name (Releases, Reviews, Learning).
    var insightsTab: InsightsPage.Tab?

    /// Who this laptop's loom belongs to; while loom can't be read, who it last said, so a failed read never turns
    /// the owner into "You".
    var me: TodaySnapshot.Person {
        if let me = snapshot?.me { return me }
        let defaults = UserDefaults.standard
        guard let name = defaults.object(for: .ownerName) as? String else { return TodaySnapshot.Person(id: "", name: "You") }
        return TodaySnapshot.Person(id: defaults.object(for: .ownerID) as? String ?? "", name: name)
    }
    var selection: Selection?
    /// The ask whose plan the item panel shows, instead of an item.
    private(set) var shownPlan: String?
    /// Counts refreshes, so open details reload when loom's record moves.
    private(set) var refreshCount = 0
    /// The item the panel showed last, so ⌥⌘I can bring it back.
    private(set) var lastSelection: Selection?
    /// The toolbar's search field: what it holds and whether it has the keyboard.
    var query = ""
    var search = false
    /// A search hit read where it matched, in a sheet over the window.
    var previewedHit: SearchHit?
    /// Where a search hit asked to land: an item's part, a room message, a mistake. Only the view showing that id
    /// takes it, and clears it; set it after `page`, which drops it.
    var openAt: SearchOpening?

    /// The message a search found, for the room's everyone conversation once its first page is in. Replies, notes and
    /// older messages are not on that page, so it opens by id whether the page holds it or not.
    func takeMessage(channel: String, loaded: Bool) -> String? {
        guard channel == "all", loaded, case .message(let id)? = openAt else { return nil }
        openAt = nil
        return id
    }
    /// ⌘K's search, one per window, so its recents and its answer outlive each redraw.
    @ObservationIgnored private(set) lazy var paletteSearch = PaletteSearch { [weak self] in self?.client as? any SearchClient }
    /// An item to open in its own window; the window shell picks it up.
    var windowRequest: Selection?
    var create = false
    /// The New Item sheet for agents' items.
    var createLocal = false
    /// The health sheet open over the window (Free Up Space or Stop Idle), from the strip or the File menu.
    var healthSheet: HealthSheet?
    /// The shell's spaces, filters and editing state.
    let shell = Shell()
    /// Counts requests to open Settings from outside its menu, a link for one.
    private(set) var settingsRequests = 0
    /// A document a link asked Docs to show; Docs takes it and clears it.
    var documentRequest: String?
    private(set) var client: (any LoomCalls)?

    /// A window's model; with `client`, one that calls it instead of opening loom's database.
    init(client: (any LoomCalls)? = nil) {
        self.client = client
        drafts.deliver = { [weak self] id, choice in
            await self?.act(choice.op, choice.args, done: "\(id): \(choice.label)") ?? false
        }
        drafts.tell = { [weak self] words in self?.notice = words }
    }

    /// Operations that walk the disk or wait on processes for seconds to minutes. They run on a second database
    /// connection (a worker instance: no hub link, poller or keeper), so the window's other reads never queue behind.
    static let slowOperations: Set<LoomOp> = [.cleanPreview, .cleanApply, .idleStop]
    @ObservationIgnored private var slowLane: (any LoomCalls)?

    /// The client to call `operation` on: the window's own, or for a slow one, the second connection.
    func caller(for operation: LoomOp) -> (any LoomCalls)? {
        guard let client, Self.slowOperations.contains(operation), client is DesktopClient else { return client }
        if slowLane == nil { slowLane = try? DesktopClient(worker: true) }
        return slowLane ?? client
    }
    @ObservationIgnored private var reading: Task<Void, Never>?
    @ObservationIgnored private var watching: Task<Void, Never>?
    @ObservationIgnored private var readWanted = false

    /// The agent board's open items, or its finished ones, as loom names them.
    nonisolated enum AgentFilter: String, Hashable, Encodable, Sendable {
        case active = "open"
        case done
    }

    enum Selection: Hashable {
        case shared(String)
        case agent(String)

        var itemID: String {
            switch self {
            case .shared(let id), .agent(let id): id
            }
        }
    }

    private func nameRepos() {
        repoNames = Self.shortNames(of: agents.compactMap(\.repo) + shared.compactMap(\.repo))
    }

    /// Follows loom's database for the life of the app, once however often it is asked: the Dock badge, the menu bar
    /// and notifications keep up while the window is closed.
    func keepWatching() {
        guard watching == nil else { return }
        watching = Task { await watch() }
    }

    /// Returns once loom has been read, or after `limit`: a notification's action can launch the app.
    func firstRead(limit: Duration = .seconds(10)) async {
        let end = ContinuousClock.now + limit
        while snapshot == nil, error == nil, ContinuousClock.now < end, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    /// Stops following loom, at quit.
    func stopWatching() {
        watching?.cancel()
        watching = nil
    }

    /// Whether the owner can see loom: one of its windows on screen, or the menu bar panel open. It sets how often
    /// loom is asked what changed; a test stands in for it.
    @ObservationIgnored var isSeen: () -> Bool = { LoomWindows.seen() }

    /// Opens loom’s database and follows it until cancelled. A failure is said and tried again, so a busy
    /// database never leaves the page behind for good.
    func watch() async {
        var link = (try? LaunchPaths(CommandLine.arguments))?.open
        while !Task.isCancelled {
            do {
                let client: any LoomCalls = try self.client ?? DesktopClient()
                self.client = client
                var cursor = try await client.poll(after: -1).nextSeq
                await loadSpaces()
                await refresh()
                if let url = link {
                    link = nil
                    await open(url)
                }
                var waiting = Change.none
                var read = ContinuousClock.now
                var asked = ContinuousClock.now
                while !Task.isCancelled {
                    // Seen, loom is asked what changed about three times a second; unseen, every 20 s, with a glance
                    // each second at whether a window has come back.
                    let seen = isSeen()
                    try await Task.sleep(for: seen ? Self.seenPoll : Self.glance)
                    guard Self.asks(seen: seen || isSeen(), since: .now - asked) else { continue }
                    asked = .now
                    var change: ChangePage
                    repeat {
                        change = try await client.poll(after: cursor)
                        cursor = change.nextSeq
                        waiting = max(waiting, change.hasFacts ? .facts : change.changed ? .liveness : .none)
                    } while change.hasMore
                    guard let pause = waiting.pause(seen: isSeen()), read + pause <= .now else { continue }
                    let facts = waiting == .facts
                    waiting = .none
                    await refresh(facts: facts)
                    read = .now
                }
            } catch is CancellationError {
                return
            } catch {
                self.error = error.localizedDescription
                // A database that stays busy or unreadable is tried again at the pace loom is followed.
                try? await Task.sleep(for: Self.retry(seen: isSeen()))
            }
        }
    }

    static let seenPoll: Duration = .milliseconds(350)
    static let unseenPoll: Duration = .seconds(20)
    private static let glance: Duration = .seconds(1)

    /// Whether to ask loom what changed, `since` the last ask: at every turn while seen, else every 20 s.
    static func asks(seen: Bool, since: Duration) -> Bool {
        seen || since >= unseenPoll
    }

    /// How long after a failed open or read loom is tried again.
    static func retry(seen: Bool) -> Duration {
        seen ? .seconds(3) : unseenPoll
    }

    /// How long after a change loom is read again, nil when nothing needs a read.
    static func readPause(facts: Bool, seen: Bool) -> Duration? {
        (facts ? Change.facts : Change.liveness).pause(seen: seen)
    }

    /// What changed in loom's database since the last read, and how long after it the next read may start: agents
    /// write many times a second, and reading after each write kept a processor core busy.
    private enum Change: Int, Comparable {
        /// Nothing.
        case none
        /// Only sessions' signs of life: the minutes on a quiet session.
        case liveness
        /// Something happened: a run, a PR, an ask, an edit.
        case facts

        static func < (a: Change, b: Change) -> Bool { a.rawValue < b.rawValue }

        func pause(seen: Bool) -> Duration? {
            switch self {
            case .none: nil
            case .liveness: .seconds(30)
            case .facts: .seconds(seen ? 3 : 20)
            }
        }
    }

    /// Reads everything again. With `facts`, open details read theirs again too; a sign of life alone leaves them.
    func refresh(facts: Bool = true) async {
        guard let client else { return }
        do {
            // One answer for Today and the agent board, from one read of what each session is doing.
            let filter = agentFilter
            async let read: TodayAnswer = client.call(.todayGet, arguments: TodayQuery(agents: filter))
            async let moved: WorkSince = client.call(.workSince, arguments: WorkSinceQuery(lookedAt: shell.lookedAt))
            let answer = try await read
            // Needs you's order, holds and merge rows; Today still shows its asks if this read fails.
            let needsYou: JSON? = try? await client.call(.needsYouGet)
            // A failed read of what moved fails only Since You Looked, which says so; an answer from before the owner
            // looked again is dropped, and the next read asks from the new look.
            do {
                let since = try await moved
                if workSinceFailure != nil { workSinceFailure = nil }
                if !since.reads(from: shell.lookedAt) { readAgain() }
                else if sinceLooked != since { sinceLooked = since }
            } catch {
                let why = error.localizedDescription
                if workSinceFailure != why { workSinceFailure = why }
            }
            var today = answer.today
            let board = answer.agents
            today.needsYou = needsYou
            Avatar.owner = (today.me.id, today.me.name)
            if snapshot?.me != today.me {
                UserDefaults.standard.set(today.me.id, for: .ownerID)
                UserDefaults.standard.set(today.me.name, for: .ownerName)
            }
            if snapshot != today {
                snapshot = today
                let needs = Need.all(today)
                oldestAsks = Need.oldest(needs) { $0.from.map(Need.asker) }
                askCounts = needs.compactMap { $0.from.map(Need.asker) }.reduce(into: [:]) { $0[$1, default: 0] += 1 }
                oldestAskByItem = Need.oldest(needs, by: \.work)
            }
            let finished = today.doneToday.map(BoardItem.init).filter { FinishedDay.isToday($0.finishedAt, now: .now, calendar: .current) }
            if finishedToday != finished { finishedToday = finished }
            if agents != board.items { agents = board.items }
            if agentsShown != filter { agentsShown = filter }
            let sessions = AgentBoard.LiveSession.ordered(board.sessions) { self.oldestAsk(from: $0)?.at }
            if liveSessions != sessions {
                liveSessions = sessions
                sessionsByAsker = AgentBoard.LiveSession.byAsker(sessions)
            }
            let hues = AvatarColors.assign(avatarHues, to: [today.me.name] + board.sessions.map(\.name) + teammates.compactMap(\.name))
            if hues != avatarHues {
                avatarHues = hues
                UserDefaults.standard.set(hues, for: .avatarColors)
            }
            if builders != board.builders { builders = board.builders }
            error = nil
            if facts { refreshCount += 1 }
            if let cards = answer.shared {
                if shared != cards { shared = cards }
                sharedError = nil
            } else {
                await reloadShared()
            }
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// Reads everything again behind what the page shows. One asked for while a read runs follows it, once.
    func readAgain() {
        readWanted = true
        guard reading == nil else { return }
        reading = Task {
            while readWanted {
                readWanted = false
                await refresh()
            }
            reading = nil
        }
    }

    func showAgents(_ filter: AgentFilter) {
        guard filter != agentFilter else { return }
        agentFilter = filter
        readAgain()
    }

    func loadTeammates() async {
        guard let client else { return }
        do {
            teammates = try await client.call(.teamList)
            hubLink = .connected
        } catch {
            let why = error.localizedDescription
            hubLink = why.contains("loom link join") ? .notLinked : .failing(why)
        }
    }

    func reloadShared() async {
        guard let client else { return }
        do {
            let cards: [SharedCard] = try await client.call(.sharedList)
            if shared != cards { shared = cards }
            sharedError = nil
        } catch {
            sharedError = error.localizedDescription
        }
    }

    /// Writes only what changes: every view that reads one of these redraws on any write, equal or not.
    func select(_ selection: Selection?) {
        if self.selection != selection, shell.renaming != nil { shell.renaming = nil }
        if let selection, lastSelection != selection { lastSelection = selection }
        if shownPlan != nil { shownPlan = nil }
        if self.selection != selection { self.selection = selection }
    }

    /// The panel shows the plan an ask proposes, by the ask's id.
    func showPlan(_ askID: String) {
        selection = nil
        shownPlan = askID
    }

    /// Opens a loom link: `loom://work/<id>` (a local item, or `shared:<id>` on the board), `loom://item/shared:<id>`,
    /// `loom://decision/<D-n>`, `loom://session/<name>`, a place (`loom://today`, `board`, `agents`, `room`,
    /// `insights`) or `loom://settings`.
    func open(_ url: URL) async {
        guard url.scheme == "loom", let host = url.host() else { return }
        let id = url.pathComponents.dropFirst().joined(separator: "/")
        switch host {
        case "work", "item":
            guard !id.isEmpty else { return }
            if id.hasPrefix("shared:") {
                await reloadShared()
                shell.grouping = .shared
                page = .work
                select(.shared(id))
            } else {
                page = .work
                select(.agent(id))
            }
        case "decision": showAsk(id)
        case "session": showSession(id)
        case "settings": openSettings()
        case "board": page = .work
        case "sessions": page = .agents
        default:
            if let place = Destination(rawValue: host) { page = place }
        }
    }

    func openSettings() { settingsRequests += 1 }

    /// Shows a document in Docs.
    func openDocument(_ path: String) {
        documentRequest = path
        go(to: .docs)
    }

    /// The folders Docs may read, as loom names them; none when loom can't be asked.
    func documentFolders() async -> [String] {
        guard let client, let recent: JSON = try? await client.call(.docsRecent) else { return [] }
        return recent["roots"].array.compactMap(\.string)
    }

    /// Opens a search hit where it matched; `ledTo` opens the item a message of the owner's or an agent's led to.
    func open(_ hit: SearchHit, ledTo: Bool = false) {
        if ledTo, let item = hit.ledTo { return showItem(item, at: .overview) }
        switch SearchOpening.of(hit) {
        case .item(let id, let spot): showItem(id, at: spot)
        case .ask(let id): showAsk(id)
        case .session(let id): showSession(id)
        case .message(let id):
            page = .room
            openAt = .message(id)
        case .mistake(let id):
            insightsTab = .mistakes
            page = .insights
            openAt = .mistake(id)
        case .link(let url): Task { await LinkPolicy.open(url, in: self) }
        case .moment, .preview, .run: previewedHit = hit
        }
    }

    /// The board with an item open at one of its parts.
    func showItem(_ id: String, at spot: SearchOpening.Spot) {
        if shell.grouping == .shared { shell.grouping = .status }
        page = .work
        select(.agent(id))
        openAt = .item(id, spot)
    }

    /// Today, scrolled to an ask, by its own id or the item's it waits on.
    func showAsk(_ id: String) {
        page = .today
        wantedAsk = id
    }

    /// An agent's page, by its session's id.
    func showAgent(_ id: String) {
        shownAgent = id
        page = .agent
    }

    /// Room, with one session's chat open, by its id or name.
    func showSession(_ id: String) {
        page = .room
        wantedSession = id
    }

    /// ⌥⌘I: hides the item panel, or shows the item it showed last.
    func togglePanel() {
        select(selection == nil ? lastSelection : nil)
    }

    /// The answer `text` to ask `id` from outside the window (the menu bar, a notification), sent the list's one way:
    /// the caller then shows the ask, where its Undo is. False when its row doesn't offer it.
    @discardableResult
    func answerFromOutside(_ id: String, _ text: String) -> Bool {
        guard let board = snapshot, let need = Need.all(board).first(where: { $0.id == id }),
              let choice = NeedChoice.answer(text, of: need, in: board) else { return false }
        return drafts.send(choice, for: id)
    }

    /// Runs a page operation (an answer, done, drop, a room reply); true once loom took it. An ask it closes leaves
    /// the page at once, and the rest is read again behind it.
    @discardableResult
    func act(_ operation: LoomOp, _ args: JSON, done: String? = nil) async -> Bool {
        // A plan is approved by its item's id; its card is the decision.
        let on = args["decision"].string ?? args["id"].string ?? args["reply_to"].string
        guard let _: JSON = await run(operation, args, on: on) else { return false }
        if Self.closesAsk.contains(operation), let id = on { snapshot?.cards.removeAll { $0["id"].string == id } }
        notice = done
        return true
    }

    /// The operations after which their ask is no longer open.
    private static let closesAsk: Set<LoomOp> = [.decisionAnswer, .decisionDone, .decisionDrop, .decisionSupersede, .planApprove]

    /// Sends one change and returns loom's answer, or nil with the reason said on what it was for. It ends when loom
    /// accepts or refuses it; the page reads the rest again behind it. While one change to a thing runs, another to
    /// the same thing is not sent, and the window says why.
    func run<Args: Encodable & Sendable, Answer: Decodable & Sendable>(_ operation: LoomOp, _ args: Args, on: String?) async -> Answer? {
        guard let client else {
            failure = Failure(on: on, text: "loom is still opening its database.")
            return nil
        }
        let key = on ?? operation.rawValue
        guard acting.insert(key).inserted else {
            notice = "Still saving your last change to it"
            return nil
        }
        defer {
            acting.remove(key)
            readAgain()
        }
        do {
            let answer: Answer = try await client.call(operation, arguments: args)
            failure = nil
            return answer
        } catch {
            failure = Failure(on: on, text: error.localizedDescription)
            return nil
        }
    }

    /// Makes a shared item and opens it, or says why it couldn't. One made while a repo is picked belongs to it.
    func newItem(
        title: String, body: String, assignee: String?, parent: String?, horizon: String, labels: [String] = []
    ) async -> String? {
        guard let client else { return "loom is still opening." }
        do {
            let item: SharedCard = try await client.call(.sharedCreate, arguments: SharedDraft(
                title: title, body: body, assignee: assignee, parent: parent, horizon: horizon, labels: labels
            ))
            keep(item)
            if let space = shell.space { await editShared(item.id, ["repo": .string(space.key)]) }
            shell.grouping = .shared
            page = .work
            select(.shared(item.id))
            readAgain()
            return nil
        } catch {
            return error.localizedDescription
        }
    }
}

/// Page answers by request, the most recently answered first kept: every page and the threads and documents opened
/// lately come back at once, without keeping every document and thread ever opened for the life of the window.
nonisolated struct RecentAnswers {
    let limit: Int
    private var values: [JSON: JSON] = [:]
    /// Requests from the longest unanswered to the latest.
    private var order: [JSON] = []

    init(limit: Int) {
        self.limit = limit
    }

    subscript(key: JSON) -> JSON? {
        get { values[key] }
        set {
            order.removeAll { $0 == key }
            values[key] = newValue
            guard newValue != nil else { return }
            order.append(key)
            while order.count > limit { values[order.removeFirst()] = nil }
        }
    }
}
