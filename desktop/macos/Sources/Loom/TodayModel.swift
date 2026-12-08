import Foundation
import Observation

struct AgentCard: Decodable, Identifiable, Hashable {
    let id: String
    let title: String
    let stage: String
}

struct TodaySnapshot: Decodable {
    let date: String
    let blocked: [AgentCard]
    let today: [AgentCard]
    let inProgress: [AgentCard]
    let doneToday: [AgentCard]
    let warnings: [String]

    enum CodingKeys: String, CodingKey {
        case date, blocked, today, warnings
        case inProgress = "in_progress"
        case doneToday = "done_today"
    }
}

@MainActor
@Observable
final class TodayModel {
    var snapshot: TodaySnapshot?
    var error: String?
    private var client: DesktopClient?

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
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }
}
