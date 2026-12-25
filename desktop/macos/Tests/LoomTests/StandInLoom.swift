import Foundation
@testable import Loom

/// loom's core for a test: the Plan page's reads and acts over a list of GitHub issues and one plan change. Any other
/// operation is refused.
actor StandInLoom: LoomCalls {
    private var issues: [String]
    private var seen = 0

    init(issues: [String]) {
        self.issues = issues
    }

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        let args = try JSONDecoder().decode(JSON.self, from: JSONEncoder().encode(arguments))
        let answer: JSON
        switch op {
        case .plannedGet:
            answer = ["issues": .array(issues.map { ["ref": .string($0), "title": "An issue"] }), "stale_issues": []]
        case .plannedIssue:
            issues.removeAll { $0 == args["issue"].text }
            answer = ["id": "ITEM-1"]
        case .plannedPark:
            let refs = args["refs"].array.map(\.text)
            issues.removeAll { refs.contains($0) }
            answer = ["parked": .array(refs.map(JSON.string))]
        case .roadmapGet:
            answer = ["seq": 7, "changes": seen < 7 ? [["type": "work.planned", "work_id": "ITEM-3", "data": ["to": "later"]]] : []]
        case .roadmapSeen:
            seen = args["seq"].int ?? 0
            answer = ["seq": .number(Double(seen))]
        default:
            throw StandInRefusal(op: op)
        }
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(answer))
    }

    func poll(after cursor: Int64) throws -> ChangePage {
        throw StandInRefusal(op: .changesPoll)
    }
}

struct StandInRefusal: LocalizedError {
    let op: LoomOp
    var errorDescription: String? { "the stand-in has no \(op.rawValue)" }
}
