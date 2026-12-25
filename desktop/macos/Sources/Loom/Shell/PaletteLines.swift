import Foundation

/// A place, agent, repo, command or item ⌘K finds in what the window already holds.
struct PaletteEntry {
    enum Kind: String { case place = "Places", agent = "Agents", command = "Commands", item = "Items", space = "Repos" }
    /// What leads a line: an item's status and an agent's own mark, so a result reads like the line it opens.
    enum Mark { case symbol(String), item(BoardItem), agent(AgentBoard.LiveSession) }
    let kind: Kind
    let title: String
    var detail = ""
    /// Words it is found by beyond its title and detail: an item's full title behind its short name.
    var also = ""
    /// A hub item: loom's search on this Mac does not hold it, so it is always matched here.
    var isShared = false
    let mark: Mark
    let run: () -> Void
}

/// One line of ⌘K's list: something it opens (an entry found here or a row loom's search found), or a line that
/// changes the search (the words as typed, a spelling nearby, a filter to take off, a kind's other rows).
struct PaletteLine: Identifiable {
    enum Content {
        case entry(PaletteEntry)
        case hit(SearchHit, rank: Int?)
        case typed(corrected: String, typed: String)
        case suggestion(String)
        case relax(SearchChip)
        case more(Int, SearchFilter)
    }
    let id: String
    let section: String
    let content: Content

    /// Whether Return here opens something rather than changing the search.
    var opens: Bool {
        switch content {
        case .entry, .hit: true
        case .typed, .suggestion, .relax, .more: false
        }
    }

    /// A line that reads as a link above the results rather than as a row.
    var isLink: Bool {
        switch content {
        case .typed, .suggestion: true
        default: false
        }
    }

    /// What VoiceOver says when the line is picked.
    var spoken: String {
        switch content {
        case .entry(let entry): [entry.title, entry.detail].filter { !$0.isEmpty }.joined(separator: ", ")
        case .hit(let hit, _): [hit.kind.name, hit.title, hit.state].compactMap { $0 }.joined(separator: ", ")
        case .typed(_, let typed): "Search instead for \(typed)"
        case .suggestion(let word): "Did you mean \(word)?"
        case .relax(let chip): "Remove \(chip.kind) \(chip.label)"
        case .more(let n, let filter): "\(n) more in \(filter.label)"
        }
    }
}

/// What ⌘K lists for the words typed, and which line Return opens.
enum PaletteLines {
    /// The list: with nothing typed, recent opens, the owner's last prompts and the places, agents and commands; with
    /// words, the engine's correction or suggestion, a filter to drop when nothing matched, its rows by section, and the
    /// entries named this. Until loom answers, the items this window holds stand in.
    static func build(query: String, answer: SearchAnswer?, filter: SearchFilter, all: Bool = false, entries: [PaletteEntry],
                      recents: [SearchHit] = [], prompts: [SearchHit] = []) -> [PaletteLine] {
        guard !query.trimmed.isEmpty else {
            let recent = recents.map { PaletteLine(id: "o-\($0.id)", section: "Recent", content: .hit($0, rank: nil)) }
            let last = prompts.map { PaletteLine(id: "p-\($0.id)", section: "Your last prompts", content: .hit($0, rank: nil)) }
            return recent + last + entries.map { PaletteLine(id: "e-\($0.kind.rawValue)-\($0.title)", section: $0.kind.rawValue, content: .entry($0)) }
        }
        var out: [PaletteLine] = []
        var rank = 0
        if let answer {
            if let typed = answer.correctedFrom {
                out.append(PaletteLine(id: "typed", section: "", content: .typed(corrected: answer.query, typed: typed)))
            } else if let word = answer.suggestion {
                out.append(PaletteLine(id: "suggestion", section: "", content: .suggestion(word)))
            }
            if answer.total == 0, let chip = answer.relax {
                out.append(PaletteLine(id: "relax", section: "", content: .relax(chip)))
            }
            for section in SearchSections.build(answer, filter: filter, all: all) {
                for hit in section.hits {
                    rank += 1
                    out.append(PaletteLine(id: "h-\(hit.id)", section: section.title, content: .hit(hit, rank: rank)))
                }
                if filter == .everything, section.more > 0, let narrows = section.narrows {
                    out.append(PaletteLine(id: "more-\(section.title)", section: section.title, content: .more(section.more, narrows)))
                }
            }
        }
        let here = entries.filter { answer == nil || $0.kind != .item || $0.isShared }
        let named = filter == .everything ? here : here.filter { $0.kind == .item && filter == .items }
        out += named.prefix(answer == nil ? 60 : 6).map {
            PaletteLine(id: "e-\($0.kind.rawValue)-\($0.title)-\($0.detail)", section: answer == nil ? $0.kind.rawValue : "Go to", content: .entry($0))
        }
        return out
    }

    /// The line Return opens: the one picked while it is listed, else the best result. A line that changes the search
    /// is opened only when picked, and a filter to drop is the default only when nothing else is listed.
    static func current(in lines: [PaletteLine], picked: String?) -> Int? {
        if let picked, let at = lines.firstIndex(where: { $0.id == picked }) { return at }
        if let at = lines.firstIndex(where: \.opens) { return at }
        return lines.firstIndex { if case .relax = $0.content { true } else { false } }
    }

    /// The line a key moves to from `at`, or the first line when none is current.
    static func step(in lines: [PaletteLine], from at: Int?, by step: Int) -> Int? {
        guard !lines.isEmpty else { return nil }
        guard let at else { return 0 }
        return min(max(0, at + step), lines.count - 1)
    }
}
