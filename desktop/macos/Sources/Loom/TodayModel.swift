import Foundation
import Observation

/// An item as Today and the agent board list it: its stage (from facts), its PR and that PR's CI, and who is on it.
struct AgentCard: Decodable, Identifiable, Hashable {
    struct PullRequest: Decodable, Hashable {
        let number: Int
        let url: URL
        let state: String
        let ci: String
    }

    let id: String
    let title: String
    let stage: String
    let pr: PullRequest?
    let on: String?
    let state: String?
    let horizon: String?
    let planRank: Double?
    let repo: String?
    let parentID: String?
    let areas: [String]?
    let accountable: String?
    /// When it reached its stage, and the fact that moved it there.
    let stageSince: String?
    let stageCause: StageCause?
    /// The open ask waiting on it (merge_gate, gate, review, approval, decision): the owner's window only.
    let ask: String?
    /// The live session on it and how it is doing.
    var health: SessionHealth? { lastHealth.flatMap { $0.isLive ? $0 : nil } }
    let lastHealth: SessionHealth?
    /// The shared item it carries out, on the hub this laptop is linked to.
    let sharedID: String?

    enum CodingKeys: String, CodingKey {
        case id, title, stage, pr, on, state, horizon, repo, areas, ask
        case lastHealth = "health"
        case planRank = "plan_rank"
        case parentID = "parent_id"
        case accountable = "accountable_id"
        case stageSince = "stage_since"
        case stageCause = "stage_cause"
        case sharedID = "shared_id"
    }
}

/// The fact that last moved an item's stage.
struct StageCause: Decodable, Hashable {
    let kind: String
    let actor: String
}

/// A live session on an item: working, quiet for `minutes`, or waiting on the owner.
struct SessionHealth: Decodable, Hashable {
    let session: String
    let state: String
    let minutes: Int

    /// A session quiet for a day has ended in all but name, so nothing shows it as on the item.
    var isLive: Bool { state != "quiet" || minutes < 24 * 60 }

    /// "Fern working", "Moss quiet 38 min", "Ember waits on you".
    var words: String {
        switch state {
        case "quiet": "\(session) quiet \(span(minutes: minutes))"
        case "waits": "\(session) waits on you"
        default: "\(session) working"
        }
    }
}

/// `agent.list`: the agent board's items, the live sessions and the builder slots in use.
struct AgentBoard: Decodable {
    struct LiveSession: Decodable, Identifiable, Hashable {
        struct Work: Decodable, Hashable {
            let id: String
            let title: String
            let stage: String
        }
        let id: String
        let name: String
        let state: String
        let minutes: Int
        let work: Work?

        var isLive: Bool { SessionHealth(session: name, state: state, minutes: minutes).isLive }
    }

    struct Builders: Decodable, Hashable {
        let load: Int
        let limit: Int?
        let full: Bool
    }

    let items: [AgentCard]
    var sessions: [LiveSession] { open.filter(\.isLive) }
    private let open: [LiveSession]
    let builders: Builders?

    enum CodingKeys: String, CodingKey {
        case items, builders
        case open = "sessions"
    }
}

struct TodaySnapshot: Decodable, Equatable {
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
    let cards: [JSON]
    /// Why this window shows no decisions (`agent_session`, `no_owner`, `not_owner`); nil in the owner's own window.
    let hidden: JSON?
    /// In-flight work by what it waits on.
    let inFlight: InFlight
    /// The per-person limit and the ship nudge, each with its cause and way out.
    let flight: Flight
    /// The day's moves: stages reached and CI that failed, newest first.
    let movedToday: [Moved]
    /// Who this laptop's loom belongs to.
    let me: Person

    enum CodingKeys: String, CodingKey {
        case date, owner, decisions, asks, reviews, blocked, today, warnings, cards, hidden, flight, me
        case inProgress = "in_progress"
        case doneToday = "done_today"
        case inFlight = "in_flight"
        case movedToday = "moved_today"
    }

    struct Person: Decodable, Hashable {
        let id: String
        let name: String
    }

    struct InFlight: Decodable, Equatable {
        let building: [AgentCard]
        let inReview: [AgentCard]
        let merged: [AgentCard]

        var count: Int { building.count + inReview.count + merged.count }

        enum CodingKeys: String, CodingKey {
            case building, merged
            case inReview = "in_review"
        }
    }

    struct Flight: Decodable, Equatable {
        struct Warning: Decodable, Hashable {
            let kind: String
            let title: String
            let detail: String
        }
        let limit: Int
        let shipDays: Int
        let warnings: [Warning]

        enum CodingKeys: String, CodingKey {
            case limit, warnings
            case shipDays = "ship_days"
        }
    }

    struct Moved: Decodable, Identifiable, Hashable {
        let at: String
        let work: String
        let title: String
        let tone: String
        let what: String
        let detail: String?
        var id: String { "\(at)|\(work)|\(what)" }
    }

    /// Asks, room questions and reviews: the one count every surface shows.
    var needsYouCount: Int { cards.count + asks.count + reviews.count }
}

@MainActor
@Observable
final class TodayModel {
    var snapshot: TodaySnapshot?
    var error: String?
    var sharedError: String?
    var shared: [SharedCard] = []
    var agents: [AgentCard] = []
    var liveSessions: [AgentBoard.LiveSession] = []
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
    private(set) var agentFilter = AgentFilter.active
    /// Which of them `agents` holds: the last answer stays on the page until the new one comes.
    private(set) var agentsShown = AgentFilter.active
    var teammates: [Teammate] = []
    /// What a running action works on (an ask's, an item's or a setting's id): only its own buttons wait for it.
    var acting: Set<String> = []
    /// Whether this Mac is linked to a hub, as the hub's own answer says.
    var hub: Hub { sharedError.map(Hub.failing) ?? hubLink }
    private var hubLink = Hub.checking
    /// The place showing. Moving to another one closes the item panel: an item has no context on another page.
    var page: Destination = .today {
        didSet { if oldValue != page { select(nil) } }
    }
    /// The ask Today scrolls to, by its id or its item's, and the session Room opens, by its id or name: from a link,
    /// an item's Open Ask or a session's card. The page takes it and clears it.
    var wantedAsk: String?
    var wantedSession: String?
    /// What each page's operations last answered, so a page shows at once when it comes back.
    @ObservationIgnored var answers: [JSON: JSON] = [:]
    /// The Insights tab ⌘K asked for by an old page's name (Releases, Reviews, Learning).
    var insightsTab: InsightsPage.Tab?

    /// Who this laptop's loom belongs to.
    var me: TodaySnapshot.Person { snapshot?.me ?? TodaySnapshot.Person(id: "", name: "You") }
    var selection: Selection?
    /// Counts refreshes, so open details reload when loom's record moves.
    private(set) var refreshCount = 0
    /// The item the panel showed last, so ⌥⌘I can bring it back.
    private(set) var lastSelection: Selection?
    /// The toolbar's search field: what it holds and whether it has the keyboard.
    var query = ""
    var search = false
    /// An item to open in its own window; the window shell picks it up.
    var windowRequest: Selection?
    var create = false
    /// The shell's spaces, filters and editing state.
    let shell = Shell()
    /// Counts requests to open Settings from outside its menu, a link for one.
    private(set) var settingsRequests = 0
    private(set) var client: DesktopClient?

    enum AgentFilter: Hashable {
        case active
        case done
    }

    enum Selection: Hashable {
        case shared(String)
        case agent(String)
    }

    var selectedShared: SharedCard? {
        guard case .shared(let id) = selection else { return nil }
        return shared.first { $0.id == id }
    }

    /// Opens loom's database and follows it while the window is open. A failure is said and tried again, so a busy
    /// database never leaves the page behind for good.
    func watch() async {
        var link = (try? LaunchPaths(CommandLine.arguments))?.open
        while !Task.isCancelled {
            do {
                let client = try self.client ?? DesktopClient()
                self.client = client
                var cursor = try await client.poll(after: -1).nextSeq
                await loadSpaces()
                await refresh()
                if let url = link {
                    link = nil
                    await open(url)
                }
                var pause = Duration.milliseconds(350)
                while !Task.isCancelled {
                    try await Task.sleep(for: pause)
                    var change: ChangePage
                    let previous = cursor
                    var refreshNeeded = false
                    repeat {
                        change = try await client.poll(after: cursor)
                        cursor = change.nextSeq
                        refreshNeeded = refreshNeeded || change.changed
                    } while change.hasMore
                    let changed = refreshNeeded || cursor != previous
                    if changed { await refresh() }
                    // Agents write many times a second; reading after each write kept a processor core busy.
                    pause = changed ? .seconds(3) : .milliseconds(350)
                }
            } catch is CancellationError {
                return
            } catch {
                self.error = error.localizedDescription
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }

    func refresh() async {
        guard let client else { return }
        do {
            let defaults = UserDefaults.standard
            let limits = TodayArgs(
                flightLimit: (defaults.object(forKey: SettingKey.flightLimit) as? Int) ?? 4,
                shipDays: (defaults.object(forKey: SettingKey.shipDays) as? Int) ?? 2
            )
            let today: TodaySnapshot = try await client.call("today.get", arguments: limits)
            if snapshot != today { snapshot = today }
            let filter = agentFilter
            let board: AgentBoard = try await client.call("agent.list", arguments: AgentQuery(done: filter == .done))
            if agents != board.items { agents = board.items }
            if agentsShown != filter { agentsShown = filter }
            if liveSessions != board.sessions { liveSessions = board.sessions }
            if builders != board.builders { builders = board.builders }
            error = nil
            refreshCount += 1
            await reloadShared()
        } catch {
            self.error = error.localizedDescription
        }
    }

    func showAgents(_ filter: AgentFilter) {
        guard filter != agentFilter else { return }
        agentFilter = filter
        Task { await refresh() }
    }

    func loadTeammates() async {
        guard let client else { return }
        do {
            teammates = try await client.call("team.list")
            hubLink = .connected
        } catch {
            let why = error.localizedDescription
            hubLink = why.contains("loom link join") ? .notLinked : .failing(why)
        }
    }

    func reloadShared() async {
        guard let client else { return }
        do {
            let cards: [SharedCard] = try await client.call("shared.list")
            if shared != cards { shared = cards }
            sharedError = nil
        } catch {
            sharedError = error.localizedDescription
        }
    }

    func select(_ selection: Selection?) {
        if self.selection != selection { shell.renaming = nil }
        if let selection { lastSelection = selection }
        self.selection = selection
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
                page = .board
                select(.shared(id))
            } else {
                page = .agents
                select(.agent(id))
            }
        case "decision": showAsk(id)
        case "session": showSession(id)
        case "settings": openSettings()
        default:
            if let place = Destination(rawValue: host) { page = place }
        }
    }

    func openSettings() { settingsRequests += 1 }

    /// Today, scrolled to an ask, by its own id or the item's it waits on.
    func showAsk(_ id: String) {
        page = .today
        wantedAsk = id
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

    func answer(_ id: String, _ answer: String) async -> Bool {
        await act("decision.answer", ["id": .string(id), "answer": .string(answer)], done: "Answer sent")
    }

    /// Runs a page operation (an answer, done, drop, a room reply) and refreshes; true when it went through. A second
    /// one on the same thing waits for the first.
    @discardableResult
    func act(_ operation: String, _ args: JSON, done: String? = nil) async -> Bool {
        // A plan is approved by its item's id; its card is the decision.
        let on = args["decision"].string ?? args["id"].string ?? args["reply_to"].string
        guard let client, acting.insert(on ?? operation).inserted else { return false }
        defer { acting.remove(on ?? operation) }
        do {
            let _: JSON = try await client.call(operation, arguments: args)
            failure = nil
            notice = done
            await refresh()
            return true
        } catch {
            failure = Failure(on: on, text: error.localizedDescription)
            await refresh()
            return false
        }
    }

    /// Makes a shared item and opens it, or says why it couldn't. One made while a repo is picked belongs to it.
    func newItem(
        title: String, body: String, assignee: String?, parent: String?, horizon: String, labels: [String] = []
    ) async -> String? {
        guard let client else { return "Loom is still opening." }
        do {
            let item: SharedCard = try await client.call("shared.create", arguments: SharedDraft(
                title: title, body: body, assignee: assignee, parent: parent, horizon: horizon, labels: labels
            ))
            if let space = shell.space { await editShared(item.id, ["repo": .string(space.key)]) }
            await reloadShared()
            page = .board
            select(.shared(item.id))
            return nil
        } catch {
            return error.localizedDescription
        }
    }
}

private struct TodayArgs: Encodable {
    let flightLimit: Int
    let shipDays: Int

    enum CodingKeys: String, CodingKey {
        case flightLimit = "flight_limit"
        case shipDays = "ship_days"
    }
}
