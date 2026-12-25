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

    /// Everything waiting on the owner, the oldest first.
    static func all(_ board: TodaySnapshot) -> [Need] {
        let needs = board.cards.map { Need(kind: .ask(Ask(card: $0))) } + board.asks.map { Need(kind: .question($0)) }
            + board.reviews.map { Need(kind: .review($0)) }
        return needs.sorted { ($0.at ?? .distantFuture) < ($1.at ?? .distantFuture) }
    }
}
