import Foundation
import LoomCore

actor DesktopClient {
    private let core: DesktopCore
    private let decoder = JSONDecoder()

    init() throws {
        let launch = try LaunchPaths(CommandLine.arguments)
        let paths = desktopPaths(config: launch.config, database: launch.database)
        let defaults = try JSONSerialization.jsonObject(with: Data(paths.utf8))
        guard let envelope = defaults as? [String: Any], let options = envelope["ok"] else {
            let failure = (defaults as? [String: Any])?["error"] as? [String: Any]
            throw ClientError.message(failure?["message"] as? String
                ?? "Loom could not locate its database. Check your loom configuration.")
        }
        let encoded = try JSONSerialization.data(withJSONObject: options)
        core = try DesktopCore.open(options: String(decoding: encoded, as: UTF8.self))
    }

    func call<T: Decodable & Sendable>(_ name: String, args: [String: String] = [:]) throws -> T {
        try call(name, arguments: args)
    }

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ name: String, arguments: Args) throws -> T {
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

/// `--config <path>` and `--db <path>` (or `--db=<path>`): a test run opens only these files. A flag without a path
/// stops the app rather than fall back to the live database. `--open <loom://…>` opens a link once loaded.
nonisolated struct LaunchPaths {
    private(set) var config: String?
    private(set) var database: String?
    private(set) var open: URL?

    init(_ arguments: [String]) throws {
        var index = 1
        while index < arguments.count {
            let argument = arguments[index]
            index += 1
            let parts = argument.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            guard let flag = parts.first, flag == "--config" || flag == "--db" || flag == "--open" else { continue }
            var path = parts.count == 2 ? parts[1] : nil
            if path == nil, index < arguments.count {
                path = arguments[index]
                index += 1
            }
            guard let path, !path.isEmpty, !path.hasPrefix("--") else {
                throw ClientError.message("\(flag) needs a path.")
            }
            if flag == "--open" {
                guard let url = URL(string: path), url.scheme == "loom" else { throw ClientError.message("--open takes a loom:// link.") }
                open = url
                continue
            }
            let absolute = URL(fileURLWithPath: (path as NSString).expandingTildeInPath).standardizedFileURL.path
            if flag == "--config" { config = absolute } else { database = absolute }
        }
    }
}

private nonisolated struct Envelope<T: Decodable>: Decodable {
    nonisolated struct Failure: Decodable, Sendable { let message: String }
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

nonisolated struct ChangePage: Decodable, Sendable {
    let nextSeq: Int64
    let changed: Bool
    let hasMore: Bool
    /// Something happened that a page shows, as loom's core decides for every app: not a session's sign of life or
    /// the record of its every tool call, which agents write many times a minute.
    let hasEvents: Bool

    enum CodingKeys: String, CodingKey {
        case changed
        case nextSeq = "next_seq"
        case hasMore = "has_more"
        case hasEvents = "has_facts"
    }
}
