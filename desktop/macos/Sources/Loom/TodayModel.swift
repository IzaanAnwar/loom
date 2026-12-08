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

    enum CodingKeys: String, CodingKey {
        case id, title, stage, pr, on, state, horizon, repo, areas
        case planRank = "plan_rank"
        case parentID = "parent_id"
        case accountable = "accountable_id"
    }
}

struct TodaySnapshot: Decodable {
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

    enum CodingKeys: String, CodingKey {
        case date, owner, decisions, asks, reviews, blocked, today, warnings
        case inProgress = "in_progress"
        case doneToday = "done_today"
    }
}

@MainActor
@Observable
final class TodayModel {
    var snapshot: TodaySnapshot?
    var error: String?
    var sharedError: String?
    var shared: [SharedCard] = []
    var agents: [AgentCard] = []
    var agentFilter = AgentFilter.active
    var teammates: [Teammate] = []
    var isActing = false
    var page: Destination = .today
    var selection: Selection?
    var agentDetail: AgentDetail?
    var search = false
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
            while !Task.isCancelled {
                try await Task.sleep(for: .milliseconds(350))
                var change: ChangePage
                let previous = cursor
                var refreshNeeded = false
                repeat {
                    change = try await client.poll(after: cursor)
                    cursor = change.nextSeq
                    refreshNeeded = refreshNeeded || change.changed
                } while change.hasMore
                if refreshNeeded || cursor != previous { await refresh() }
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
            snapshot = try await client.call("today.get")
            agents = try await client.call("agent.list", arguments: AgentQuery(done: agentFilter == .done))
            error = nil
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
            shared = try await client.call("shared.list")
            sharedError = nil
        } catch {
            sharedError = error.localizedDescription
        }
    }

    func select(_ selection: Selection?) {
        if self.selection != selection { shell.renaming = nil }
        self.selection = selection
        agentDetail = nil
        shell.links = []
        if case .shared(let id) = selection {
            Task { await loadLinks(id) }
        }
        guard case .agent(let id) = selection, let client else { return }
        Task {
            do {
                let detail: AgentDetail = try await client.call("agent.get", args: ["id": id])
                if self.selection == selection { agentDetail = detail }
            } catch {
                self.error = error.localizedDescription
            }
        }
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
            page = .shared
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

private struct OwnerAnswer: Decodable {
    let id: String
}

private struct SettingResult: Decodable {
    let key: String
}
