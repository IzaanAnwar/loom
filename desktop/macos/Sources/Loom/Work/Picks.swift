import AppKit

/// Items picked on Work for one act on all of them: ⌘-click adds or drops one, ⇧-click takes every item between the
/// last one picked and this one, Space picks the focused one. Kept by id; acts take them in the order shown.
nonisolated struct WorkPicks: Equatable, Sendable {
    private(set) var ids: Set<String> = []
    /// Where a ⇧-click run starts: the last item picked or clicked.
    private(set) var anchor: String?

    var isEmpty: Bool { ids.isEmpty }
    var count: Int { ids.count }

    func contains(_ id: String) -> Bool { ids.contains(id) }

    /// ⌘-click or Space: adds it, or drops it when picked; either way the next run starts from it.
    mutating func toggle(_ id: String) {
        if ids.remove(id) == nil { ids.insert(id) }
        anchor = id
    }

    /// ⇧-click: adds every item from the anchor to this one, in the order shown. With no anchor shown, picks it alone.
    mutating func extend(to id: String, in order: [String]) {
        guard let anchor, let from = order.firstIndex(of: anchor), let to = order.firstIndex(of: id) else {
            return toggle(id)
        }
        ids.formUnion(order[min(from, to)...max(from, to)])
    }

    /// A plain click opens one item: the picks go, and a later ⇧-click runs from it.
    mutating func restart(at id: String) {
        ids = []
        anchor = id
    }

    mutating func clear() {
        ids = []
        anchor = nil
    }

    /// Drops the picks no longer shown, after a filter or an act changed what Work lists.
    mutating func keep(only shown: Set<String>) {
        ids.formIntersection(shown)
        if let anchor, !shown.contains(anchor) { self.anchor = nil }
    }

    /// The picks in the order shown.
    func ordered(_ order: [String]) -> [String] {
        order.filter(ids.contains)
    }
}

/// What a click on a line or card does, by the keys held.
nonisolated enum PickClick: Equatable, Sendable {
    case open, toggle, extend

    init(_ flags: NSEvent.ModifierFlags) {
        if flags.contains(.command) { self = .toggle } else if flags.contains(.shift) { self = .extend } else { self = .open }
    }
}

/// Moving the focus over a board's columns with the arrow keys.
nonisolated enum BoardKeys {
    enum Direction: Sendable { case up, down, left, right }

    /// The card an arrow moves to: up and down within its column, stopping at the ends; left and right to the same
    /// place in the nearest column that has cards, or its last card when that column is shorter. With nothing focused,
    /// the first card.
    static func move(from id: String?, _ direction: Direction, columns: [[String]]) -> String? {
        let filled = columns.filter { !$0.isEmpty }
        guard let first = filled.first?.first else { return nil }
        guard let id, let column = filled.firstIndex(where: { $0.contains(id) }),
              let row = filled[column].firstIndex(of: id) else { return first }
        switch direction {
        case .up: return filled[column][max(row - 1, 0)]
        case .down: return filled[column][min(row + 1, filled[column].count - 1)]
        case .left, .right:
            let next = column + (direction == .left ? -1 : 1)
            guard filled.indices.contains(next) else { return id }
            return filled[next][min(row, filled[next].count - 1)]
        }
    }
}

/// What a bulk act says when it is done: how many changed, and which were refused and why.
nonisolated enum BulkWords {
    static func line(_ answer: JSON, done verb: String) -> String {
        let done = answer["done"].array.count
        let failed = answer["failed"].array
        let head = done == 0 ? "Nothing \(verb.lowercased())" : "\(verb) \(plural(done, "item"))"
        guard !failed.isEmpty else { return head }
        let first = failed[0]
        let more = failed.count > 1 ? " and \(failed.count - 1) more" : ""
        return "\(head). Not \(first["id"].text): \(first["why"].text)\(more)"
    }
}
