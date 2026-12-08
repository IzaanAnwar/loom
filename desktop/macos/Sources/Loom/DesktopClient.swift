import Foundation
import LoomCore

actor DesktopClient {
    private let core: DesktopCore
    private let decoder = JSONDecoder()

    init() throws {
        let defaults = try JSONSerialization.jsonObject(with: Data(desktopDefaults().utf8))
        guard let envelope = defaults as? [String: Any], let options = envelope["ok"] else {
            throw ClientError.message("Loom could not locate its database. Check your loom configuration.")
        }
        let encoded = try JSONSerialization.data(withJSONObject: options)
        core = try DesktopCore.open(options: String(decoding: encoded, as: UTF8.self))
    }

    func call<T: Decodable>(_ name: String, args: [String: String] = [:]) throws -> T {
        try call(name, arguments: args)
    }

    func call<T: Decodable, Args: Encodable>(_ name: String, arguments: Args) throws -> T {
        let bytes = try JSONEncoder().encode(arguments)
        return try decode(core.call(name: name, args: String(decoding: bytes, as: UTF8.self)))
    }

    func poll(after cursor: Int64) throws -> ChangePage {
        try decode(core.changesPoll(afterSeq: cursor, limit: 250))
    }

    private func decode<T: Decodable>(_ response: String) throws -> T {
        let envelope = try decoder.decode(Envelope<T>.self, from: Data(response.utf8))
        if let result = envelope.ok { return result }
        throw ClientError.message(envelope.error?.message ?? "Loom returned an empty response.")
    }
}

private struct Envelope<T: Decodable>: Decodable {
    struct Failure: Decodable { let message: String }
    let ok: T?
    let error: Failure?
}

enum ClientError: LocalizedError {
    case message(String)

    var errorDescription: String? {
        switch self {
        case .message(let text): text
        }
    }
}

struct ChangePage: Decodable {
    let nextSeq: Int64
    let changed: Bool
    let hasMore: Bool

    enum CodingKeys: String, CodingKey {
        case changed
        case nextSeq = "next_seq"
        case hasMore = "has_more"
    }
}
