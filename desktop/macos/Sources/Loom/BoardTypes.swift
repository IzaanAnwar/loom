import Foundation

nonisolated struct OwnerAsk: Decodable, Identifiable, Equatable, Sendable {
    nonisolated struct Context: Decodable, Equatable, Sendable {
        nonisolated struct Field: Decodable, Equatable, Sendable { let name: String; let value: String }
        nonisolated struct Diff: Decodable, Equatable, Sendable { let before: String; let after: String }
        let situation: String?
        let descriptions: [String]
        let fields: [Field]?
        let diff: Diff?
        let verify: String?
    }

    nonisolated struct WorkRef: Decodable, Equatable, Sendable {
        let id: String
        let title: String
    }

    let id: String
    let what: String
    let ask: String
    let unblocks: String
    let options: [String]
    let context: Context
    let gateFor: String?
    let work: WorkRef?
    let asker: String?
    let openedAt: String

    enum CodingKeys: String, CodingKey {
        case id, what, ask, unblocks, options, context, work
        case gateFor = "gate_for"
        case asker = "session_name"
        case openedAt = "opened_at"
    }
}

nonisolated struct RoomAsk: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let text: String
    /// What it asks, in a few words.
    let short: String?
    let fromName: String?
    let at: String
    /// The item it is about.
    let work: String?
    enum CodingKeys: String, CodingKey {
        case id, text, at, work, short
        case fromName = "from_name"
    }
}

/// A PR someone asked the owner to review.
nonisolated struct ReviewLink: Decodable, Identifiable, Equatable, Sendable {
    let title: String?
    let url: URL
    let number: Int?
    let ci: Checks?
    let openedAt: String?
    var id: URL { url }
    enum CodingKeys: String, CodingKey {
        case title, url, number, ci
        case openedAt = "opened_at"
    }
}

nonisolated struct Teammate: Decodable, Identifiable, Hashable, Sendable {
    let id: String
    let name: String?
    var label: String { name ?? id }
}

nonisolated struct SharedCard: Decodable, Identifiable, Equatable, Sendable {
    nonisolated struct Part: Decodable, Equatable, Sendable {
        nonisolated struct AgentLink: Decodable, Equatable, Sendable {
            let laptop: String
            let localID: String
            /// What its laptop shows the item as after `loom work rekey`; absent when it was never moved.
            let label: String?
            /// The item as its owner reads it: its label, else its first id.
            var shown: String { label ?? localID }
            enum CodingKeys: String, CodingKey {
                case laptop, label
                case localID = "local_id"
            }
        }
        let link: AgentLink
        let stage: String
    }

    let id: String
    let title: String
    let body: String
    let assignee: String?
    let parent: String?
    let stage: String
    let horizon: String
    let rank: Int64
    let labels: [String]
    let link: URL
    let parts: [Part]
    /// Its Activity, worded by loom's core as every app shows it.
    let timeline: [TimelineEntry]?
    let comments: [Comment]?
    /// "closed" once it ended without shipping: shown apart from its stage, which comes only from facts.
    let ended: String?
    /// The repo it belongs to: its space in the sidebar.
    let repo: String?
    /// When someone archived it: it waits under the Archived filter until restored.
    let archivedAt: String?
    /// The ask waiting on this laptop's items that carry it out (owner only).
    let ask: String?
    /// The live session on this laptop's item that carries it out.
    let health: SessionHealth?
    /// The item as people call it.
    let short: String

    nonisolated struct Comment: Decodable, Equatable, Identifiable, Sendable {
        let id: String
        let author: String
        let body: String
        let at: String
    }

    var isOpen: Bool { ended == nil }

    enum CodingKeys: String, CodingKey {
        case id, title, body, assignee, parent, stage, horizon, rank, labels, link, parts, timeline, comments, ended, repo, ask, health, short
        case archivedAt = "archived_at"
    }
}

nonisolated struct SharedDraft: Encodable, Sendable {
    let title: String
    let body: String
    let assignee: String?
    let parent: String?
    let horizon: String
    let labels: [String]
}

/// `today.get`'s arguments: the agent board too, its open items or its finished ones.
nonisolated struct TodayQuery: Encodable, Sendable {
    let agents: TodayModel.AgentFilter
}

/// `work.since`: the open items that moved after a time, each with its newest move, and the stuck ones with why and
/// since when. loom decides both, and the order, so Work, Today and Windows say the same.
nonisolated struct WorkSince: Decodable, Equatable, Sendable {
    /// The time loom read from: the owner's last look that it was asked about.
    let since: String
    /// Newest first, one per item.
    let moved: [Move]
    let stuck: [Stuck]

    nonisolated struct Move: Decodable, Equatable, Sendable {
        let id: String
        let at: String
        let tone: Tone
        /// "Merged · 2h".
        let line: String
    }

    nonisolated struct Stuck: Decodable, Equatable, Sendable {
        let id: String
        let reason: Reason
        /// The stuck item it waits on.
        let on: String?
        /// When the reason began to hold.
        let since: String
        /// Bad once the reason has held past loom's limit: loom decides, the app colours by it.
        let tone: Tone
        /// "CI red on #728 for 3h".
        let line: String
    }

    /// What kind of move it was: only a failure takes colour.
    nonisolated enum Tone: Decodable, Equatable, Sendable {
        case bad, other

        init(from decoder: Decoder) throws {
            self = try decoder.singleValueContainer().decode(String.self) == "bad" ? .bad : .other
        }
    }

    nonisolated enum Reason: String, Decodable, Equatable, Sendable, CaseIterable {
        case checksFailing = "checks_failing", silent, waitingOn = "waiting_on", other

        init(from decoder: Decoder) throws {
            self = Reason(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .other
        }

        /// The group the stuck items with this reason fold under.
        var title: String {
            switch self {
            case .checksFailing: "CI red"
            case .silent: "No commit or message"
            case .waitingOn: "Waiting on stuck work"
            case .other: "Stuck"
            }
        }
    }

    /// The line a row says in place of its age, and whether it is bad news.
    nonisolated struct Note: Equatable, Sendable {
        let line: String
        let isBad: Bool
    }

    /// Each item's one line: its newest move, else why it is stuck.
    var notes: [String: Note] {
        let stuck = stuck.map { ($0.id, Note(line: $0.line, isBad: $0.tone == .bad)) }
        let moved = Dictionary(moved.map { ($0.id, Note(line: $0.line, isBad: $0.tone == .bad)) }, uniquingKeysWith: { newest, _ in newest })
        return Dictionary(stuck, uniquingKeysWith: { first, _ in first }).merging(moved) { _, move in move }
    }
}

nonisolated struct WorkSinceQuery: Encodable, Sendable {
    let since: String

    init(lookedAt: Date) { since = lookedAt.ISO8601Format() }
}

extension WorkSince {
    /// Whether this answer reads from the look `lookedAt`: one asked before the owner looked again is stale.
    func reads(from lookedAt: Date) -> Bool {
        since.loomDate != nil && since.loomDate == WorkSinceQuery(lookedAt: lookedAt).since.loomDate
    }
}

/// `today.get` with the agent board: Today's fields, and the board under `agents`.
nonisolated struct TodayAnswer: Decodable, Sendable {
    let today: TodaySnapshot
    let agents: AgentBoard
    /// The shared cards, marked from the same read; none while the hub link stands refused, which `shared.list` says.
    let shared: [SharedCard]?

    private enum CodingKeys: String, CodingKey { case agents, shared }

    init(from decoder: Decoder) throws {
        today = try TodaySnapshot(from: decoder)
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        agents = try fields.decode(AgentBoard.self, forKey: .agents)
        shared = try fields.decodeIfPresent([SharedCard].self, forKey: .shared)
    }
}

nonisolated extension String {
    /// A stage or state as a reader says it: "in_pr" is "in pr".
    var words: String { replacingOccurrences(of: "_", with: " ") }

    /// The words as a label starts them: "waiting_merge" is "Waiting merge", "qa_verified" is "QA verified".
    var sentence: String {
        let names = ["qa": "QA", "pr": "PR", "ci": "CI", "ui": "UI"]
        let text = words.split(separator: " ").map { names[String($0)] ?? String($0) }.joined(separator: " ")
        return text.prefix(1).uppercased() + text.dropFirst()
    }

    /// loom's timestamps ("2026-12-08T08:15:44.830Z").
    var loomDate: Date? {
        (try? LoomDates.fractional.parse(self)) ?? (try? LoomDates.whole.parse(self))
    }
}

/// The two shapes loom writes times in, as format styles: values, safe to use from any thread.
private nonisolated enum LoomDates {
    static let fractional = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
    static let whole = Date.ISO8601FormatStyle()
}

nonisolated struct AgentDetail: Decodable, Sendable {
    nonisolated struct Detail: Decodable, Sendable {
        nonisolated struct Item: Decodable, Sendable {
            let id: String
            let title: String
            let stage: String
            let body: String?
            let repo: String?
            let horizon: String?
            let parentID: String?
            let areas: [String]?
            let stageSince: String?
            let stageCause: StageCause?
            enum CodingKeys: String, CodingKey {
                case id, title, stage, repo, horizon, areas
                case body = "body_md"
                case parentID = "parent_id"
                case stageSince = "stage_since"
                case stageCause = "stage_cause"
            }
        }
        nonisolated struct Comment: Decodable, Identifiable, Sendable {
            let id: String
            let actorID: String
            let body: String
            let createdAt: String
            enum CodingKeys: String, CodingKey {
                case id
                case actorID = "actor_id"
                case body = "body_md"
                case createdAt = "created_at"
            }
        }
        /// A PR that names the item but awaits the owner's link, from someone not on it.
        nonisolated struct ProposedPR: Decodable, Identifiable, Hashable, Sendable {
            let url: String
            let repo: String
            let number: Int
            let author: String?
            let title: String?
            var id: String { url }
        }
        let work: Item
        let prs: [PullRequestInfo]
        let evidence: [EvidenceInfo]
        let comments: [Comment]
        let children: [WorkRef]
        let proposedPRs: [ProposedPR]

        enum CodingKeys: String, CodingKey {
            case work, prs, evidence, comments, children
            case proposedPRs = "proposed_prs"
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            work = try c.decode(Item.self, forKey: .work)
            prs = try c.decode([PullRequestInfo].self, forKey: .prs)
            evidence = try c.decode([EvidenceInfo].self, forKey: .evidence)
            comments = try c.decode([Comment].self, forKey: .comments)
            children = try c.decode([WorkRef].self, forKey: .children)
            // loom leaves the list out when it is empty.
            proposedPRs = try c.decodeIfPresent([ProposedPR].self, forKey: .proposedPRs) ?? []
        }
    }

    let detail: Detail
    /// The item as people call it.
    let short: String
    let sharedID: String?
    /// Facts, edits and stage changes with their causes, newest first.
    let timeline: [TimelineEntry]
    /// The fact that moved it to its stage, in words: "when PR #418 opened".
    let movedBy: String?
    let handoff: HandoffNote?
    /// The linked issue or PR a comment can also post to; nil when it has none.
    let mirrorTo: String?
    enum CodingKeys: String, CodingKey {
        case detail, handoff, timeline, short
        case sharedID = "shared_id"
        case movedBy = "moved_by"
        case mirrorTo = "mirror_to"
    }
}

/// One line of an item's Activity: a fact, an edit, a stage change with its cause, or a message.
nonisolated struct TimelineEntry: Decodable, Hashable, Identifiable, Sendable {
    let at: String
    /// fact, edit, stage or message.
    let kind: String
    /// ok, bad, merged, ask, stage or plain.
    let tone: String
    let title: String
    let detail: String?
    var id: String { "\(at)|\(kind)|\(title)" }
}

nonisolated struct WorkRef: Decodable, Identifiable, Hashable, Sendable {
    let id: String
    let title: String
    let stage: String
}

/// A PR as the item panel shows it: its state, CI and review.
nonisolated struct PullRequestInfo: PullRequestFacts, Decodable, Identifiable, Hashable, Sendable {
    let url: URL
    let repo: String
    let number: Int
    let title: String?
    let state: PullRequestState
    let review: String
    let checks: Checks
    var id: URL { url }

    private enum CodingKeys: String, CodingKey { case url, repo, number, title, state, review, checks = "ci" }
}

/// Where a pull request is.
nonisolated enum PullRequestState: String, Decodable, Hashable, Sendable {
    case open, merged, closed

    init(from decoder: Decoder) throws {
        self = Self(rawValue: try decoder.singleValueContainer().decode(String.self).lowercased()) ?? .open
    }
}

/// Where a pull request's checks are; nothing when none ran.
nonisolated enum Checks: Decodable, Hashable, Sendable {
    case passed, failed, running, notRun

    init(from decoder: Decoder) throws {
        switch try decoder.singleValueContainer().decode(String?.self) {
        case "success": self = .passed
        case "failure": self = .failed
        case "pending": self = .running
        default: self = .notRun
        }
    }

    /// "Checks failed", "Checks passed", "Checks running"; nothing when none ran.
    var words: String? {
        switch self {
        case .failed: "Checks failed"
        case .passed: "Checks passed"
        case .running: "Checks running"
        case .notRun: nil
        }
    }
}

/// What every pull request record says the same way, wherever it shows: the card's and the item's.
nonisolated protocol PullRequestFacts {
    var number: Int { get }
    var state: PullRequestState { get }
    var checks: Checks { get }
}

nonisolated extension PullRequestFacts {
    /// Open with failed checks: the one case that takes colour.
    var isFailing: Bool { state == .open && checks == .failed }

    /// "Merged", "Checks failed", "Checks running", "Open".
    var status: String {
        switch state {
        case .merged: "Merged"
        case .closed: "Closed"
        case .open: checks.words ?? "Open"
        }
    }

    /// "#418 checks passed", "#415 merged".
    var words: String { "#\(number) \(status.lowercased())" }
}

/// Evidence recorded for an item: a review, a QA check, a test run.
nonisolated struct EvidenceInfo: Decodable, Identifiable, Hashable, Sendable {
    let id: String
    let kind: String
    let reference: String?
    let body: String
    let ok: Bool
    let createdAt: String
    enum CodingKeys: String, CodingKey {
        case id, kind, ok
        case reference = "ref"
        case body = "body_md"
        case createdAt = "created_at"
    }
}

nonisolated extension EvidenceInfo {
    /// One line for each kind of evidence, as the latest of that kind says it: a review given in two rounds is
    /// "Review · 2 rounds", not two lines that look the same. A reference that is a web address is where the line
    /// leads, never words on it.
    struct Line {
        let latest: EvidenceInfo
        let count: Int

        var link: URL? {
            guard let reference = latest.reference, let url = URL(string: reference), ["https", "http"].contains(url.scheme) else { return nil }
            return url
        }

        var words: String {
            var words = latest.kind.sentence
            if count > 1 { words += " · \(count) rounds" }
            if link == nil, let reference = latest.reference, !reference.isEmpty { words += " · \(reference)" }
            return words
        }
    }

    static func byKind(_ evidence: [EvidenceInfo]) -> [Line] {
        var order: [String] = []
        var lines: [String: Line] = [:]
        for item in evidence {
            if let line = lines[item.kind] {
                let newer = item.createdAt > line.latest.createdAt ? item : line.latest
                lines[item.kind] = Line(latest: newer, count: line.count + 1)
            } else {
                order.append(item.kind)
                lines[item.kind] = Line(latest: item, count: 1)
            }
        }
        return order.compactMap { lines[$0] }
    }
}

nonisolated struct HandoffNote: Decodable, Hashable, Sendable {
    let body: String
    let updatedAt: String
    let updatedBy: String
    enum CodingKeys: String, CodingKey {
        case body = "body_md"
        case updatedAt = "updated_at"
        case updatedBy = "updated_by"
    }
}

/// A local item that carries out a shared item (`shared.links`).
nonisolated struct LinkedWork: Decodable, Identifiable, Sendable {
    let id: String
    let title: String
    let stage: String
    let prs: [PullRequestInfo]
    let evidence: [EvidenceInfo]
    let handoff: HandoffNote?
}

/// A space: one configured repo (`spaces.list`).
nonisolated struct Space: Decodable, Identifiable, Hashable, Sendable {
    let key: String
    let repo: String
    let name: String
    /// The local clone loom reads the repo's commits in, if it has one.
    var clone: String? = nil
    /// Whether loom found that clone by itself rather than from loom.toml.
    var cloneFound: Bool? = nil
    /// The clone loom.toml names for it, when set: loom then looks for no other.
    var cloneConfigured: String? = nil
    var id: String { key }

    private enum CodingKeys: String, CodingKey {
        case key, repo, name, clone
        case cloneFound = "clone_found"
        case cloneConfigured = "clone_configured"
    }

    /// Whether an item's repo (a key, a bare name or owner/name) is this space's.
    func holds(_ repo: String?) -> Bool {
        guard let repo else { return false }
        return repo == key || repo == name || repo.lowercased() == self.repo.lowercased()
    }
}

