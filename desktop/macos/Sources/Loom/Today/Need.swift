import Foundation

/// Something waiting on the owner: an ask, a session's question, or a review.
struct Need: Identifiable {
    enum Kind {
        case ask(Ask)
        case question(RoomAsk)
        case review(ReviewLink)
    }

    let kind: Kind

    var id: String {
        switch kind {
        case .ask(let ask): ask.id
        case .question(let message): message.id
        case .review(let review): review.url.absoluteString
        }
    }

    var short: String {
        switch kind {
        case .ask(let ask): ask.short
        case .question(let message): message.short ?? message.text
        case .review(let review): "Review \(review.title ?? review.url.lastPathComponent)"
        }
    }

    var from: String? {
        switch kind {
        case .ask(let ask): ask.asker
        case .question(let message): message.fromName
        case .review: nil
        }
    }

    var at: Date? {
        switch kind {
        case .ask(let ask): ask.openedAt
        case .question(let message): message.at.loomDate
        case .review(let review): review.openedAt?.loomDate
        }
    }

    /// The item it is about.
    var work: String? {
        switch kind {
        case .ask(let ask): ask.workID
        case .question(let message): message.work
        case .review: nil
        }
    }

    /// When each asker's oldest open ask was raised, by name in lower case: an agent waits on you since then.
    static func oldestByAsker(_ board: TodaySnapshot) -> [String: Date] {
        var oldest: [String: Date] = [:]
        for need in all(board) {
            guard let from = need.from?.lowercased(), let at = need.at else { continue }
            oldest[from] = min(oldest[from] ?? at, at)
        }
        return oldest
    }

    /// Everything waiting on the owner, the oldest first.
    static func all(_ board: TodaySnapshot) -> [Need] {
        let needs = board.cards.map { Need(kind: .ask(Ask(card: $0))) } + board.asks.map { Need(kind: .question($0)) }
            + board.reviews.map { Need(kind: .review($0)) }
        return needs.sorted { ($0.at ?? .distantFuture) < ($1.at ?? .distantFuture) }
    }
}
