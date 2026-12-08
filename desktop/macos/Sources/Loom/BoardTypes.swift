import Foundation

struct OwnerAsk: Decodable, Identifiable {
    struct Context: Decodable {
        struct Field: Decodable { let name: String; let value: String }
        struct Diff: Decodable { let before: String; let after: String }
        let situation: String?
        let descriptions: [String]
        let fields: [Field]?
        let diff: Diff?
        let verify: String?
    }

    let id: String
    let what: String
    let ask: String
    let unblocks: String
    let options: [String]
    let context: Context
}

struct RoomAsk: Decodable, Identifiable {
    let id: String
    let text: String
    let fromName: String?
    enum CodingKeys: String, CodingKey {
        case id, text
        case fromName = "from_name"
    }
}

struct ReviewLink: Decodable, Identifiable {
    let title: String
    let url: URL
    var id: URL { url }
}

struct SharedCard: Decodable, Identifiable {
    struct Part: Decodable {
        struct AgentLink: Decodable {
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
}

struct SharedDraft: Encodable {
    let title: String
    let body: String
    let assignee: String?
    let labels: [String] = []
}

struct SharedOrder: Encodable {
    let id: String
    let before: String?
    let horizon: String
}

struct AgentDetail: Decodable {
    struct Detail: Decodable {
        struct Item: Decodable {
            let title: String
            let stage: String
            let body: String?
            enum CodingKeys: String, CodingKey {
                case title, stage
                case body = "body_md"
            }
        }
        let work: Item
        let prs: [ReviewLink]
    }

    let detail: Detail
    let sharedID: String?
    let history: [FieldChange]
    enum CodingKeys: String, CodingKey {
        case detail, history
        case sharedID = "shared_id"
    }
}

struct FieldChange: Decodable {
    let field: String
    let old: HistoryValue
    let new: HistoryValue
    let actor: String
    let at: String
}

indirect enum HistoryValue: Decodable {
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
