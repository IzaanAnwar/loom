import Foundation

nonisolated struct OwnerAsk: Decodable, Identifiable, Equatable {
    nonisolated struct Context: Decodable, Equatable {
        nonisolated struct Field: Decodable, Equatable { let name: String; let value: String }
        nonisolated struct Diff: Decodable, Equatable { let before: String; let after: String }
        let situation: String?
        let descriptions: [String]
        let fields: [Field]?
        let diff: Diff?
        let verify: String?
    }

    nonisolated struct WorkRef: Decodable, Equatable {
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
    let sessionName: String?
    let openedAt: String

    enum CodingKeys: String, CodingKey {
        case id, what, ask, unblocks, options, context, work
        case gateFor = "gate_for"
        case sessionName = "session_name"
        case openedAt = "opened_at"
    }
}

nonisolated struct RoomAsk: Decodable, Identifiable, Equatable {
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
nonisolated struct ReviewLink: Decodable, Identifiable, Equatable {
    let title: String?
    let url: URL
    let number: Int?
    let ci: String?
    let openedAt: String?
    var id: URL { url }
    enum CodingKeys: String, CodingKey {
        case title, url, number, ci
        case openedAt = "opened_at"
    }
}

nonisolated struct Teammate: Decodable, Identifiable, Hashable {
    let id: String
    let name: String?
    var label: String { name ?? id }
}

nonisolated struct SharedCard: Decodable, Identifiable, Equatable {
    nonisolated struct Part: Decodable, Equatable {
        nonisolated struct AgentLink: Decodable, Equatable {
            let laptop: String
            let localID: String
            enum CodingKeys: String, CodingKey {
                case laptop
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
    let history: [FieldChange]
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

    nonisolated struct Comment: Decodable, Equatable, Identifiable {
        let id: String
        let author: String
        let body: String
        let at: String
    }

    var isOpen: Bool { ended == nil }

    enum CodingKeys: String, CodingKey {
        case id, title, body, assignee, parent, stage, horizon, rank, labels, link, parts, history, comments, ended, repo, ask, health, short
        case archivedAt = "archived_at"
    }
}

nonisolated struct SharedDraft: Encodable {
    let title: String
    let body: String
    let assignee: String?
    let parent: String?
    let horizon: String
    let labels: [String]
}

nonisolated struct AgentQuery: Encodable {
    let done: Bool
}

extension String {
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
        LoomDates.fractional.date(from: self) ?? LoomDates.whole.date(from: self)
    }
}

/// The two shapes loom writes times in. A formatter costs far more to make than to use, and every row reads a date,
/// so they are made once; parsing with them is safe from any thread.
private enum LoomDates {
    nonisolated(unsafe) static let fractional: ISO8601DateFormatter = {
        let format = ISO8601DateFormatter()
        format.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return format
    }()
    nonisolated(unsafe) static let whole = ISO8601DateFormatter()
}

nonisolated struct AgentDetail: Decodable {
    nonisolated struct Detail: Decodable {
        nonisolated struct Item: Decodable {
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
        nonisolated struct Comment: Decodable, Identifiable {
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
        let work: Item
        let prs: [PullRequestInfo]
        let evidence: [EvidenceInfo]
        let comments: [Comment]
        let children: [WorkRef]
    }

    let detail: Detail
    /// The item as people call it.
    let short: String
    let sharedID: String?
    let history: [FieldChange]
    /// Facts, edits and stage changes with their causes, newest first.
    let timeline: [TimelineEntry]
    let handoff: HandoffNote?
    enum CodingKeys: String, CodingKey {
        case detail, history, handoff, timeline, short
        case sharedID = "shared_id"
    }
}

/// One line of an item's Activity: a fact, an edit, a stage change with its cause, or a message.
nonisolated struct TimelineEntry: Decodable, Hashable, Identifiable {
    let at: String
    /// fact, edit, stage or message.
    let kind: String
    /// ok, bad, merged, ask, stage or plain.
    let tone: String
    let title: String
    let detail: String?
    var id: String { "\(at)|\(kind)|\(title)" }
}

nonisolated struct WorkRef: Decodable, Identifiable, Hashable {
    let id: String
    let title: String
    let stage: String
}

/// A PR as the item panel shows it: its state, CI and review.
nonisolated struct PullRequestInfo: Decodable, Identifiable, Hashable {
    let url: URL
    let repo: String
    let number: Int
    let title: String?
    let state: String
    let review: String
    let ci: String
    var id: URL { url }
}

/// Evidence recorded for an item: a review, a QA check, a test run.
nonisolated struct EvidenceInfo: Decodable, Identifiable, Hashable {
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

nonisolated struct HandoffNote: Decodable, Hashable {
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
nonisolated struct LinkedWork: Decodable, Identifiable {
    let id: String
    let title: String
    let stage: String
    let prs: [PullRequestInfo]
    let evidence: [EvidenceInfo]
    let handoff: HandoffNote?
}

/// A space: one configured repo (`spaces.list`).
nonisolated struct Space: Decodable, Identifiable, Hashable {
    let key: String
    let repo: String
    let name: String
    var id: String { key }

    /// Whether an item's repo (a key, a bare name or owner/name) is this space's.
    func holds(_ repo: String?) -> Bool {
        guard let repo else { return false }
        return repo == key || repo == name || repo.lowercased() == self.repo.lowercased()
    }
}

nonisolated struct FieldChange: Decodable, Equatable {
    let field: String
    let old: HistoryValue
    let new: HistoryValue
    let actor: String
    let at: String
}

nonisolated enum HistoryValue: Decodable, Equatable {
    case text(String)

    init(from decoder: Decoder) throws {
        let box = try decoder.singleValueContainer()
        if box.decodeNil() { self = .text("—") }
        else if let item = try? box.decode(String.self) { self = .text(item) }
        else if let item = try? box.decode(Bool.self) { self = .text(item.description) }
        else if let item = try? box.decode(Double.self) { self = .text(item.formatted()) }
        else if let list = try? box.decode([HistoryValue].self) { self = .text(list.map(\.label).joined(separator: ", ")) }
        else if let map = try? box.decode([String: HistoryValue].self) {
            self = .text(map.sorted { $0.key < $1.key }.map { "\($0.key) = \($0.value.label)" }.joined(separator: ", "))
        } else { self = .text("—") }
    }

    var label: String {
        switch self { case .text(let text): text }
    }
}
