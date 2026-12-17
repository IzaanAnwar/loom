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
    let health: SessionHealth?
    /// The shared item it carries out, on the hub this laptop is linked to.
    let sharedID: String?

    enum CodingKeys: String, CodingKey {
        case id, title, stage, pr, on, state, horizon, repo, areas, ask, health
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

    /// "Fern working", "Moss quiet 38 min", "Ember waits on you".
    var words: String {
        switch state {
        case "quiet": "\(session) quiet \(minutes) min"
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
    }

    struct Builders: Decodable, Hashable {
        let load: Int
        let limit: Int?
        let full: Bool
    }

    let items: [AgentCard]
    let sessions: [LiveSession]
    let builders: Builders?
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
    /// What the last action said, shown briefly at the bottom of the window.
    var notice: String?
    var agentFilter = AgentFilter.active
    var teammates: [Teammate] = []
    var isActing = false
    /// The place showing. Moving to another one closes the item panel: an item has no context on another page.
    var page: Destination = .today {
        didSet { if oldValue != page { select(nil) } }
    }
    /// The Insights tab ⌘K asked for by an old page's name (Releases, Reviews, Learning).
    var insightsTab: InsightsPage.Tab?
    /// Unread room messages, for the sidebar.
    var roomUnread = 0

    /// Who this laptop's loom belongs to.
    var me: TodaySnapshot.Person { snapshot?.me ?? TodaySnapshot.Person(id: "", name: "You") }
    var selection: Selection?
    /// Counts refreshes, so open details reload when loom's record moves.
    private(set) var refreshCount = 0
    /// The item the panel showed last, so ⌥⌘I can bring it back.
    private(set) var lastSelection: Selection?
    var search = false
    /// An item to open in its own window; the window shell picks it up.
    var windowRequest: Selection?
    var create = false
    /// The shell's spaces, filters and editing state.
    let shell = Shell()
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

    func watch() async {
        do {
            let client = try DesktopClient()
            self.client = client
            var cursor = try await client.poll(after: -1).nextSeq
            await loadSpaces()
            await refresh()
            if let url = (try? LaunchPaths(CommandLine.arguments))?.open { await open(url) }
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
            let board: AgentBoard = try await client.call("agent.list", arguments: AgentQuery(done: agentFilter == .done))
            if agents != board.items { agents = board.items }
            if liveSessions != board.sessions { liveSessions = board.sessions }
            if builders != board.builders { builders = board.builders }
            error = nil
            refreshCount += 1
            if let channels: JSON = try? await client.call("room.channels") {
                roomUnread = channels.array.reduce(0) { $0 + ($1["unread"].int ?? 0) }
            }
            await reloadShared()
        } catch {
            self.error = error.localizedDescription
        }
    }

    func showAgents(_ filter: AgentFilter) {
        guard filter != agentFilter else { return }
        agentFilter = filter
        agents = []
        Task { await refresh() }
    }

    func loadTeammates() async {
        guard let client else { return }
        do {
            teammates = try await client.call("team.list")
        } catch {
            self.error = error.localizedDescription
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
        case "decision": page = .today
        case "session": page = .room
        case "settings": SettingsLink.open()
        default:
            if let place = Destination(rawValue: host) { page = place }
        }
    }

    /// ⌥⌘I: hides the item panel, or shows the item it showed last.
    func togglePanel() {
        select(selection == nil ? lastSelection : nil)
    }

    func answer(_ id: String, _ answer: String) async {
        guard let client, !isActing else { return }
        isActing = true
        defer { isActing = false }
        do {
            let _: OwnerAnswer = try await client.call("decision.answer", args: ["id": id, "answer": answer])
            await refresh()
        } catch {
            await refresh()
            self.error = error.localizedDescription
        }
    }

    /// Runs a page operation (explain, done, drop, a room reply) and refreshes; true when it went through.
    @discardableResult
    func act(_ operation: String, _ args: JSON, done: String? = nil) async -> Bool {
        guard let client, !isActing else { return false }
        isActing = true
        defer { isActing = false }
        do {
            let _: JSON = try await client.call(operation, arguments: args)
            notice = done
            await refresh()
            return true
        } catch {
            self.error = error.localizedDescription
            return false
        }
    }

    func newItem(
        title: String, body: String, assignee: String?, parent: String?, horizon: String, labels: [String] = []
    ) async -> Bool {
        guard let client, !isActing else { return false }
        isActing = true
        defer { isActing = false }
        do {
            let item: SharedCard = try await client.call("shared.create", arguments: SharedDraft(
                title: title, body: body, assignee: assignee, parent: parent, horizon: horizon, labels: labels
            ))
            // A new item made inside a space belongs to that space's repo.
            if let space = shell.space {
                let _: SharedCard = try await client.call("shared.edit", arguments: [
                    "id": JSONArg.string(item.id), "repo": .string(space.key),
                ])
            }
            await reloadShared()
            select(.shared(item.id))
            page = .board
            return true
        } catch {
            self.error = error.localizedDescription
            return false
        }
    }

    func setSetting(key: String, value: String) async -> String {
        guard let client, !isActing else { return "Loom is busy." }
        isActing = true
        defer { isActing = false }
        do {
            let _: SettingResult = try await client.call("settings.set", args: ["key": key, "value": value])
            return "Setting applied."
        } catch {
            return error.localizedDescription
        }
    }

    func order(_ id: String, before target: String?, horizon: String) async {
        guard let client, id != target else { return }
        do {
            let _: SharedCard = try await client.call("shared.order", arguments: SharedOrder(
                id: id, before: target, horizon: horizon
            ))
            await reloadShared()
        } catch {
            sharedError = error.localizedDescription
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

private struct OwnerAnswer: Decodable {
    let id: String
}

private struct SettingResult: Decodable {
    let key: String
}
