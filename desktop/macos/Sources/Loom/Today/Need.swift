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

    /// The sections of Needs you, in the order they show: loom's three, then the sessions' questions and reviews,
    /// which loom's count leaves out.
    enum Section: String, CaseIterable {
        /// Real questions and gates: options on the row.
        case decide
        /// Chores only the owner does: Done, Remind me, Can't.
        case chores = "do"
        /// Merges and approvals, many at once.
        case approve
        /// Sessions' questions and PRs to review: not decisions, so not in loom's count.
        case room

        /// The section's heading with how many it holds: "3 to decide".
        func heading(_ count: Int) -> String {
            switch self {
            case .decide: "\(count) to decide"
            case .chores: "\(count) to do"
            case .approve: "\(count) to approve"
            case .room: "\(count) from sessions"
            }
        }
    }

    /// Its section: as loom's row says, else from what it is.
    func section(in board: TodaySnapshot) -> Section {
        if let section = board.needsYouRow(id)?["section"].string.flatMap(Section.init(rawValue:)) { return section }
        switch kind {
        case .ask(let ask): return ask.isChore ? .chores : .decide
        case .question, .review: return .room
        case .row: return .approve
        }
    }

    /// Whether prod or security is at stake: such a row comes first, whatever its section.
    func isUrgent(in board: TodaySnapshot) -> Bool {
        guard let stakes = row(in: board)?["stakes"].string else { return false }
        return stakes == "prod" || stakes == "security"
    }

    /// The ask it stands for, when it is one.
    var ask: Ask? {
        if case .ask(let ask) = kind { return ask }
        return nil
    }

    /// The Needs-you row behind it, when loom has one.
    func row(in board: TodaySnapshot) -> JSON? {
        if case .row(let row) = kind { return row }
        return board.needsYouRow(id)
    }

    /// Everything waiting on the owner: prod and security first, then by section (Decide, Do, Approve, then the
    /// sessions'), each in Needs you's order (most blocking first), then the rest oldest first.
    static func all(_ board: TodaySnapshot) -> [Need] {
        let needs = board.shownCards.map { Need(kind: .ask(Ask(card: $0))) } + board.asks.map { Need(kind: .question($0)) }
            + board.reviews.map { Need(kind: .review($0)) } + board.mergeRows.map { Need(kind: .row($0)) }
        let rank = Dictionary(board.needsYouRows.enumerated().map { ($1["id"].text, $0) }) { first, _ in first }
        let order = Dictionary(uniqueKeysWithValues: Section.allCases.enumerated().map { ($1, $0) })
        let section = Dictionary(needs.map { ($0.id, order[$0.section(in: board)] ?? 0) }) { first, _ in first }
        let urgent = Set(needs.filter { $0.isUrgent(in: board) }.map(\.id))
        return needs.sorted {
            let (ua, ub) = (urgent.contains($0.id), urgent.contains($1.id))
            if ua != ub { return ua }
            let (sa, sb) = (section[$0.id] ?? 0, section[$1.id] ?? 0)
            if sa != sb { return sa < sb }
            let (a, b) = (rank[$0.id] ?? .max, rank[$1.id] ?? .max)
            return a != b ? a < b : ($0.at ?? .distantFuture) < ($1.at ?? .distantFuture)
        }
    }
}
