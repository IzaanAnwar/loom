import Foundation

/// What a search doc is: it decides the row's mark and what a click opens.
nonisolated enum SearchKind: String, CaseIterable, Sendable {
    case item, handoff, comment, evidence, decision, mistake, pr, commit, message, session, prompt, answer, report, doc

    var symbol: String {
        switch self {
        case .item, .handoff: "circle.dashed"
        case .comment, .message: "bubble.left"
        case .evidence: "checkmark.seal"
        case .decision: "questionmark.bubble"
        case .mistake: "flag"
        case .pr: "arrow.triangle.pull"
        case .commit: "smallcircle.filled.circle"
        case .session: "person.crop.circle"
        case .prompt: "person"
        case .answer, .report: "sparkles"
        case .doc: "doc.text"
        }
    }

    /// What VoiceOver says for the row's mark.
    var name: String {
        switch self {
        case .item: "Item"
        case .handoff: "Handoff note"
        case .comment: "Comment"
        case .evidence: "Evidence"
        case .decision: "Decision"
        case .mistake: "Mistake"
        case .pr: "Pull request"
        case .commit: "Commit"
        case .message: "Room message"
        case .session: "Session"
        case .prompt: "Your message"
        case .answer: "Agent reply"
        case .report: "Agent report"
        case .doc: "Doc"
        }
    }

    /// Read where it matched in a sheet, not on a page.
    var previewed: Bool { [.prompt, .answer, .report, .doc].contains(self) }
}

/// A run of the snippet: plain, or one of the words searched for.
nonisolated struct SearchRun: Hashable, Sendable {
    let text: String
    let hit: Bool
}

/// One row loom's search found (`search.query`): what it is, where it matched, and what a click opens.
nonisolated struct SearchHit: Hashable, Sendable, Identifiable {
    let id: String
    let kind: SearchKind
    let group: String
    let title: String
    let target: String
    let snippet: String
    /// Matched words in `snippet`, as (from, length) in characters.
    let marks: [[Int]]
    let place: String
    let why: String
    let at: String
    let state: String?
    let workID: String?
    let session: String?
    let sessionID: String?
    let more: Int
    let reply: String?
    /// Ids the row names: a prompt's lead to the item it was about.
    let refs: [String]

    init?(_ json: JSON) {
        guard let id = json["id"].string, let kind = SearchKind(rawValue: json["kind"].string ?? "") else { return nil }
        self.id = id
        self.kind = kind
        group = json["group"].string ?? ""
        title = json["title"].string ?? id
        target = json["target"].string ?? ""
        snippet = json["snippet"].string ?? ""
        marks = json["marks"].array.map { $0.array.compactMap(\.int) }.filter { $0.count == 2 }
        place = json["where"].string ?? ""
        why = json["why"].string ?? ""
        at = json["at"].string ?? ""
        state = json["state"].string
        workID = json["work_id"].string
        session = json["session"].string
        sessionID = json["session_id"].string
        more = json["more"].int ?? 0
        reply = json["reply"].string
        refs = json["refs"].array.compactMap(\.string)
    }

    /// The item a message of the owner's or an agent's led to, as the board's ⌥Return opens it.
    var ledTo: String? {
        guard [.prompt, .answer, .report].contains(kind) else { return nil }
        return refs.first { ref in
            let parts = ref.split(separator: "-")
            guard parts.count == 2, let prefix = parts.first, Int(parts[1]) != nil else { return false }
            return prefix.first?.isUppercase == true && prefix.allSatisfy { $0.isUppercase || $0.isNumber }
                && !["D", "M", "MK", "REL"].contains(String(prefix))
        }
    }

    /// The snippet cut into plain and matched runs, so the words searched for can stand out.
    var runs: [SearchRun] { Self.runs(snippet, marks: marks) }

    static func runs(_ snippet: String, marks: [[Int]]) -> [SearchRun] {
        let chars = Array(snippet)
        var out: [SearchRun] = []
        var at = 0
        for mark in marks.sorted(by: { $0[0] < $1[0] }) {
            let from = max(0, mark[0])
            let end = min(chars.count, from + max(0, mark[1]))
            guard from >= at, from < end else { continue }
            if from > at { out.append(SearchRun(text: String(chars[at..<from]), hit: false)) }
            out.append(SearchRun(text: String(chars[from..<end]), hit: true))
            at = end
        }
        if at < chars.count { out.append(SearchRun(text: String(chars[at...]), hit: false)) }
        return out
    }

    /// Found by meaning, not the words typed: nothing in it is marked.
    var bySense: Bool { why == "similar" }
}

/// How fresh the index is, and whether meaning search is on.
nonisolated struct SearchIndex: Hashable, Sendable {
    var behind = 0
    var lagSeconds: Int?
    var filesLagSeconds: Int?
    var semantic = "on"
    var chunks = 0
    var waiting = 0

    init() {}

    init(_ json: JSON) {
        behind = json["behind"].int ?? 0
        lagSeconds = json["lag_s"].int
        filesLagSeconds = json["files_lag_s"].int
        semantic = json["semantic"].string ?? "on"
        chunks = json["chunks"].int ?? 0
        waiting = json["waiting"].int ?? 0
    }

    /// The palette's foot: what is not up to date, or nothing when all is.
    var line: String? {
        if lagSeconds == nil { return "Search is being built" }
        if behind > 0 { return behind == 1 ? "1 change not in search yet" : "\(behind) changes not in search yet" }
        if let files = filesLagSeconds, files > 600 { return "Conversations last read \(Self.ago(files)) ago" }
        switch semantic {
        case "on":
            guard chunks > 0 else { return nil }
            let share = 100 * (chunks - waiting) / chunks
            return share < 95 ? "Meaning search \(share)% ready" : nil
        case "loading": return "Meaning search loading"
        case "no_model": return "Exact words only · run loom search setup for meaning"
        case "failed": return "Exact words only · the model failed to load"
        default: return nil
        }
    }

    static func ago(_ seconds: Int) -> String {
        if seconds < 3600 { return "\(max(1, seconds / 60)) min" }
        if seconds < 86_400 { return "\(seconds / 3600) h" }
        return "\(seconds / 86_400) d"
    }
}

/// One group of rows as the engine ranked it.
nonisolated struct SearchGroup: Hashable, Sendable {
    let key: String
    let label: String
    let total: Int
    let rows: [SearchHit]
    let shown: Bool

    init(_ json: JSON) {
        key = json["group"].string ?? ""
        label = json["label"].string ?? ""
        total = json["total"].int ?? 0
        rows = json["rows"].array.compactMap(SearchHit.init)
        shown = json["shown"].bool
    }
}

/// A filter the query holds (`repo:loom`, `type:pr`, a time word): removing it removes its words.
nonisolated struct SearchChip: Hashable, Sendable {
    let kind: String
    let label: String
    let token: String

    init?(_ json: JSON) {
        guard let token = json["token"].string, !token.isEmpty else { return nil }
        self.token = token
        kind = json["kind"].string ?? ""
        label = json["label"].string ?? token
    }

    /// The query without this filter's words.
    func removed(from query: String) -> String {
        guard let range = query.range(of: token) else { return query }
        var rest = query
        rest.removeSubrange(range)
        return rest.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }
}

/// `search.query`'s answer.
nonisolated struct SearchAnswer: Hashable, Sendable {
    var query = ""
    var top: SearchHit?
    var results: [SearchHit] = []
    var groups: [SearchGroup] = []
    var total = 0
    var suggestion: String?
    /// The words as typed, when they found nothing and `query` is the spelling loom searched instead.
    var correctedFrom: String?
    /// The filter to take off when filters left nothing.
    var relax: SearchChip?
    var chips: [SearchChip] = []
    var index = SearchIndex()

    init() {}

    init(_ json: JSON) {
        query = json["query"].string ?? ""
        top = SearchHit(json["top"])
        results = json["results"].array.compactMap(SearchHit.init)
        groups = json["groups"].array.map(SearchGroup.init)
        total = json["total"].int ?? 0
        suggestion = json["suggestion"].string
        correctedFrom = json["corrected_from"].string
        relax = SearchChip(json["relax"])
        chips = json["parsed"]["chips"].array.compactMap(SearchChip.init)
        index = SearchIndex(json["index"])
    }
}

/// The kinds the palette narrows to, sent to loom as `kinds`.
nonisolated enum SearchFilter: String, CaseIterable, Sendable {
    case everything, items, messages, sessions, prs, said, replies, docs

    var label: String {
        switch self {
        case .everything: "All"
        case .items: "Items"
        case .messages: "Room"
        case .sessions: "Sessions"
        case .prs: "PRs"
        case .said: "You said"
        case .replies: "Replies"
        case .docs: "Docs"
        }
    }

    /// Whether a row of this kind belongs, as loom's `kinds` filter reads the names sent.
    func admits(_ kind: SearchKind) -> Bool {
        switch self {
        case .everything: true
        case .items: [.item, .handoff, .comment, .evidence, .decision].contains(kind)
        case .messages: kind == .message
        case .sessions: [.session, .prompt, .answer, .report, .mistake].contains(kind)
        case .prs: kind == .pr || kind == .commit
        case .said: kind == .prompt
        case .replies: kind == .answer || kind == .report
        case .docs: kind == .doc
        }
    }

    /// The filter a group's "more" line narrows to.
    static func narrowing(group: String) -> SearchFilter? {
        switch group {
        case "items": .items
        case "messages": .messages
        case "sessions": .sessions
        case "prs": .prs
        case "docs": .docs
        default: nil
        }
    }

    var kinds: [String] {
        switch self {
        case .everything: []
        case .items: ["item", "decision"]
        case .messages: ["message"]
        case .sessions: ["session"]
        case .prs: ["pr"]
        case .said: ["prompt"]
        case .replies: ["answer", "report"]
        case .docs: ["doc"]
        }
    }
}

/// A heading and the rows under it, and how many more its group holds.
nonisolated struct SearchSection: Hashable, Sendable {
    let title: String
    let hits: [SearchHit]
    var more = 0
    /// What the "more" line narrows to.
    var narrows: SearchFilter?
}

nonisolated enum SearchSections {
    /// Rows shown per group, as the board shows them.
    static let perGroup = 2
    /// Every time the owner typed the words shows, when those lead.
    static let typed = 8
    /// A narrowed search lists this many.
    static let narrowed = 20

    /// The palette's sections for one answer: the top hit, then the groups the engine picked with two rows each (every
    /// message of the owner's holding the words as typed, when those lead). Narrowed to a kind, one list of that kind.
    /// `all` (⌘Return) lists every row the answer holds, in every group.
    static func build(_ answer: SearchAnswer, filter: SearchFilter, all: Bool = false) -> [SearchSection] {
        if filter != .everything {
            let rows = answer.results.filter { filter.admits($0.kind) }
            return rows.isEmpty ? [] : [SearchSection(title: filter.label, hits: all ? rows : Array(rows.prefix(narrowed)))]
        }
        var out: [SearchSection] = []
        let top = answer.top
        if let top { out.append(SearchSection(title: "Top hit", hits: [top])) }
        for group in answer.groups where group.shown || all {
            let typedHere = group.rows.contains { $0.why == "phrase" }
            let rows = group.rows.filter { $0.id != top?.id }.prefix(all ? group.rows.count : typedHere ? typed : perGroup)
            guard !rows.isEmpty else { continue }
            let held = rows.count + (group.rows.contains { $0.id == top?.id } ? 1 : 0)
            out.append(SearchSection(title: typedHere ? "Your messages" : group.label, hits: Array(rows),
                                     more: max(0, group.total - held), narrows: SearchFilter.narrowing(group: group.key)))
        }
        return out
    }
}

/// Where a hit opens: the item at the part that matched, an open ask on Today or a settled decision read in full, the
/// room at its message, the conversation at its moment, the mistake, or a document's section.
nonisolated enum SearchOpening: Hashable, Sendable {
    /// The part of an item a hit matched: its tab, and the section the page scrolls to.
    nonisolated enum Spot: Hashable, Sendable {
        case overview, thread, handoff, links

        var onThread: Bool { self == .thread }
    }

    case item(String, Spot)
    case ask(String)
    case moment(session: String, line: Int)
    case preview(String)
    case message(String)
    case session(String)
    case run(String)
    case link(URL)
    case mistake(String?)

    static func of(_ hit: SearchHit) -> SearchOpening {
        let (path, query, anchor) = split(hit.target)
        if hit.kind == .prompt || hit.kind == .answer {
            if let session = hit.sessionID ?? path.dropping("/sessions/"), let line = query["at"].flatMap(Int.init) ?? lineOf(hit.id) {
                return .moment(session: session, line: line)
            }
        }
        if hit.kind.previewed { return .preview(hit.id) }
        if hit.kind == .message {
            // A message on an item lives in that item's thread; any other in the room's.
            if let work = hit.workID { return .item(work, .thread) }
            if let id = query["m"] { return .message(id) }
            return .preview(hit.id)
        }
        if let url = URL(string: hit.target), url.scheme == "https" || url.scheme == "http" { return .link(url) }
        if let id = path.dropping("/work/") {
            let spot: Spot = switch anchor {
            case let a? where a.hasPrefix("c-"): .thread
            case "handoff": .handoff
            case let a? where a.hasPrefix("e-") || a == "pr": .links
            default: .overview
            }
            return .item(id, spot)
        }
        if let id = path.dropping("/decisions/") {
            // Only an open ask waits on Today; a settled one reads in full where it was decided.
            return hit.state == "open" ? .ask(id) : .preview(hit.id)
        }
        if let id = path.dropping("/sessions/") { return .session(id) }
        if let id = path.dropping("/runs/") { return .run(id) }
        if path == "/mistakes" { return .mistake(query["id"]) }
        if let work = hit.workID { return .item(work, .overview) }
        return .preview(hit.id)
    }

    /// A prompt's or an answer's transcript line, the last part of its id (`prompt:<session>:<line>`).
    static func lineOf(_ id: String) -> Int? {
        id.split(separator: ":").last.flatMap { Int($0) }
    }

    private static func split(_ target: String) -> (String, [String: String], String?) {
        let hash = target.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        let anchor = hash.count == 2 ? String(hash[1]) : nil
        let parts = String(hash.first ?? "").split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
        var query: [String: String] = [:]
        if parts.count == 2 {
            for pair in parts[1].split(separator: "&") {
                let kv = pair.split(separator: "=", maxSplits: 1)
                if kv.count == 2 { query[String(kv[0])] = String(kv[1]).removingPercentEncoding ?? String(kv[1]) }
            }
        }
        return (String(parts.first ?? ""), query, anchor)
    }
}

nonisolated extension String {
    /// What follows `prefix`, when this starts with it and something follows.
    fileprivate func dropping(_ prefix: String) -> String? {
        guard hasPrefix(prefix), count > prefix.count else { return nil }
        return String(dropFirst(prefix.count)).removingPercentEncoding
    }
}

/// What the owner opened from search lately, newest first; kept on this Mac.
nonisolated struct SearchRecents: Hashable, Sendable {
    nonisolated struct Opened: Codable, Hashable, Sendable {
        let id: String
        let kind: String
        let title: String
        let target: String
        /// Where it stood and which item it is on: an open ask opens on Today, a message on an item in its thread.
        var state: String?
        var workID: String?
    }

    static let limit = 5
    private(set) var opened: [Opened] = []

    init(_ opened: [Opened] = []) { self.opened = Array(opened.prefix(Self.limit)) }

    /// Puts `hit` first, once.
    mutating func remember(_ hit: SearchHit) {
        let entry = Opened(id: hit.id, kind: hit.kind.rawValue, title: hit.title, target: hit.target, state: hit.state, workID: hit.workID)
        opened = Array(([entry] + opened.filter { $0.id != hit.id }).prefix(Self.limit))
    }

    static let key = "search.recent"

    static func load(_ defaults: UserDefaults = .standard) -> SearchRecents {
        guard let data = defaults.data(forKey: key), let list = try? JSONDecoder().decode([Opened].self, from: data) else {
            return SearchRecents()
        }
        return SearchRecents(list)
    }

    func save(_ defaults: UserDefaults = .standard) {
        if let data = try? JSONEncoder().encode(opened) { defaults.set(data, forKey: Self.key) }
    }
}

nonisolated extension SearchRecents.Opened {
    /// A hit rebuilt from what was kept, so a recent opens as it did.
    var hit: SearchHit? {
        SearchHit(.object([
            "id": .string(id), "kind": .string(kind), "title": .string(title), "target": .string(target),
            "state": state.map(JSON.string) ?? .null, "work_id": workID.map(JSON.string) ?? .null,
        ]))
    }
}
