import Foundation

/// Something waiting on the owner: an ask, a session's question, or a review.
struct Need: Identifiable {
    enum Kind {
        case ask(Ask)
        case question(RoomAsk)
        case review(ReviewLink)
        /// A Needs-you row with no ask behind it: a ready PR's Merge.
        case row(JSON)
    }

    let kind: Kind

    var id: String {
        switch kind {
        case .ask(let ask): ask.id
        case .question(let message): message.id
        case .review(let review): review.url.absoluteString
        case .row(let row): row["id"].text
        }
    }

    var short: String {
        switch kind {
        case .ask(let ask): ask.short
        case .question(let message): message.short ?? message.text
        case .review(let review): "Review \(review.title ?? review.url.lastPathComponent)"
        case .row(let row): row["what"].text
        }
    }

    var from: String? {
        switch kind {
        case .ask(let ask): ask.asker
        case .question(let message): message.fromName
        case .review, .row: nil
        }
    }

    /// A name as asks are matched by: an ask carries its session's name as it was written then, in any case.
    static func asker(_ name: String) -> String { name.lowercased() }

    /// Whether the agent named `name` raised it.
    func isFrom(_ name: String?) -> Bool {
        guard let from, let name else { return false }
        return Self.asker(from) == Self.asker(name)
    }

    var at: Date? {
        switch kind {
        case .ask(let ask): ask.openedAt
        case .question(let message): message.at.loomDate
        case .review(let review): review.openedAt?.loomDate
        case .row(let row): row["opened_at"].date
        }
    }

    /// The item it is about.
    var work: String? {
        switch kind {
        case .ask(let ask): ask.workID
        case .question(let message): message.work
        case .review: nil
        case .row(let row): row["work_id"].string
        }
    }

    /// The oldest open need of each key: by asker (`asker(_:)`), what an agent waits on you for and since when; by
    /// item, what the item does. One read of Today's needs, so the sidebar, Work and Today give one title and one age.
    static func oldest(_ needs: [Need], by key: (Need) -> String?) -> [String: Open] {
        var oldest: [String: Open] = [:]
        for need in needs {
            guard let key = key(need), let at = need.at, at < oldest[key]?.at ?? .distantFuture else { continue }
            oldest[key] = Open(title: need.short, at: at)
        }
        return oldest
    }

    /// An open need as the sidebar and Work name it: its title, and when it was raised.
    struct Open: Equatable {
        let title: String
        let at: Date
    }

    /// Everything waiting on the owner in Needs you's order (most blocking first), then the rest oldest first.
    static func all(_ board: TodaySnapshot) -> [Need] {
        let needs = board.shownCards.map { Need(kind: .ask(Ask(card: $0))) } + board.asks.map { Need(kind: .question($0)) }
            + board.reviews.map { Need(kind: .review($0)) } + board.mergeRows.map { Need(kind: .row($0)) }
        let rank = Dictionary(board.needsYouRows.enumerated().map { ($1["id"].text, $0) }) { first, _ in first }
        return needs.sorted {
            let (a, b) = (rank[$0.id] ?? .max, rank[$1.id] ?? .max)
            return a != b ? a < b : ($0.at ?? .distantFuture) < ($1.at ?? .distantFuture)
        }
    }
}
