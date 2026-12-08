import Foundation
import Observation

struct AgentCard: Decodable, Identifiable, Hashable {
    let id: String
    let title: String
    let stage: String
}

struct TodaySnapshot: Decodable {
    let date: String
    let decisions: [OwnerAsk]
    let asks: [RoomAsk]
    let reviews: [ReviewLink]
    let blocked: [AgentCard]
    let today: [AgentCard]
    let inProgress: [AgentCard]
    let doneToday: [AgentCard]
    let warnings: [String]

    enum CodingKeys: String, CodingKey {
        case date, decisions, asks, reviews, blocked, today, warnings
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
    var isActing = false
    var page: Page = .today
    var selection: Selection?
    var agentDetail: AgentDetail?
    var search = false
    var create = false
    private(set) var client: DesktopClient?

    enum Page: String, CaseIterable {
        case today = "Today"
        case shared = "Shared board"
        case agent = "Agent board"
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
            agents = try await client.call("agent.list")
            error = nil
            await reloadShared()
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
        self.selection = selection
        agentDetail = nil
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

    func newItem(title: String, body: String, assignee: String) async -> Bool {
        guard let client, !isActing else { return false }
        isActing = true
        defer { isActing = false }
        do {
            let item: SharedCard = try await client.call("shared.create", arguments: SharedDraft(
                title: title, body: body, assignee: assignee.isEmpty ? nil : assignee
            ))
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
