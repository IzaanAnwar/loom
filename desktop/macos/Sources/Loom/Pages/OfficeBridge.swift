// The Room page is loom town (desktop/town, a web bundle in the app's resources) in a web view, with the office as a
// home's inside. It asks loom for the town and the room through a message handler named `room`; these are the rules
// for what it may ask and how the answer goes back. Pure, so the tests read them without a web view.
import Foundation

/// What the page may ask: loom's own operations for the town and the office; `open`, which asks the app to show
/// a session's conversation; and `town.prefs.set`, which asks the app to keep the owner's town settings.
nonisolated enum OfficeOp: String, CaseIterable, Sendable {
    case snapshot = "room.snapshot"
    case events = "room.events"
    case pin = "room.desk.pin"
    case unpin = "room.desk.unpin"
    case hold = "room.desk.hold"
    case open = "room.open"
    case town = "town.snapshot"
    case delta = "town.next"
    case homePin = "town.pin"
    case homeUnpin = "town.unpin"
    case homeHold = "town.hold"
    case prefs = "town.prefs.set"
    case reopen = "town.reopen"

    /// The owner's writes: the page reads the room again after one.
    var writes: Bool { [.pin, .unpin, .hold, .homePin, .homeUnpin, .homeHold].contains(self) }

    /// The loom operation behind the call; nil for the app's own (`open`, `prefs`, `reopen`).
    var loom: LoomOp? {
        switch self {
        case .snapshot: .roomSnapshot
        case .events: .roomEvents
        case .pin: .roomDeskPin
        case .unpin: .roomDeskUnpin
        case .hold: .roomDeskHold
        case .town: .townSnapshot
        case .delta: .townNext
        case .homePin: .townPin
        case .homeUnpin: .townUnpin
        case .homeHold: .townHold
        case .open, .prefs, .reopen: nil
        }
    }

    /// Reads the page keeps one of in flight; a second while one runs is refused, so a page bug can't flood loom.
    var single: Bool { [.delta, .events].contains(self) }
}

/// The reads in flight now, one per kind.
nonisolated struct OfficeFlights: Sendable {
    private var running: Set<OfficeOp> = []

    /// Takes the slot for `op`; false when one of its kind is already in flight.
    mutating func begin(_ op: OfficeOp) -> Bool {
        guard op.single else { return true }
        return running.insert(op).inserted
    }

    mutating func end(_ op: OfficeOp) {
        running.remove(op)
    }
}

/// How often the page may be loaded again after its process died: past the cap it stays stopped until the owner
/// reopens it, so a page that dies while it loads can't reload all day.
nonisolated struct OfficeCrashes: Sendable {
    static let cap = 3
    static let window: TimeInterval = 10 * 60
    private var at: [Date] = []

    /// Records a crash at `now`; true when the page may load again.
    mutating func reload(at now: Date) -> Bool {
        at = at.filter { now.timeIntervalSince($0) < Self.window }
        at.append(now)
        return at.count <= Self.cap
    }

    /// The owner chose Reopen: the count starts again.
    mutating func reset() {
        at = []
    }
}

/// One call the office made: its id comes back with the answer.
nonisolated struct OfficeCall: Equatable, Sendable {
    let id: Int
    let op: OfficeOp
    let args: JSON
}

/// A call the bridge refused, with the id to answer when the message had one.
nonisolated struct OfficeRefusal: Error, Equatable {
    let id: Int?
    let message: String
}

nonisolated enum OfficeAnswer: Equatable, Sendable {
    case value(JSON)
    case failure(String)
}

nonisolated enum OfficeBridge {
    /// loom's own limits on these calls, checked here too so the page can reach nothing wider.
    static let eventsMax = 500
    static let holdMax = 600
    static let reach = 200.0
    static let handleMax = 200
    static let nameMax = 64

    /// Reads a message the page posted, `{id, op, args}`, and checks its arguments against the operation's shape.
    static func read(_ body: Any) throws(OfficeRefusal) -> OfficeCall {
        guard JSONSerialization.isValidJSONObject(body),
              let data = try? JSONSerialization.data(withJSONObject: body),
              let message = try? JSONDecoder().decode(JSON.self, from: data),
              case .object(let fields) = message
        else { throw OfficeRefusal(id: nil, message: "not a call") }
        guard let id = whole(fields["id"]), id >= 0 else { throw OfficeRefusal(id: nil, message: "a call needs an id") }
        guard let name = fields["op"]?.string, let op = OfficeOp(rawValue: name) else {
            throw OfficeRefusal(id: id, message: "the office can't ask for \(fields["op"]?.string ?? "that")")
        }
        let given = fields["args"] ?? [:]
        guard case .object(let args) = given else { throw OfficeRefusal(id: id, message: "\(name): arguments must be an object") }
        func refuse(_ why: String) -> OfficeRefusal { OfficeRefusal(id: id, message: "\(name): \(why)") }
        func only(_ keys: Set<String>) throws(OfficeRefusal) {
            if let extra = Set(args.keys).subtracting(keys).sorted().first { throw refuse("unknown argument \(extra)") }
        }
        func text(_ key: String, max: Int, _ why: String) throws(OfficeRefusal) -> JSON {
            guard case .string(let s)? = args[key], !s.isEmpty, s.count <= max else { throw refuse(why) }
            return .string(s)
        }
        func session() throws(OfficeRefusal) -> JSON { try text("session", max: handleMax, "a session is needed") }
        func resident() throws(OfficeRefusal) -> JSON { try text("resident", max: handleMax, "a resident is needed") }
        func place() throws(OfficeRefusal) -> (Double, Double) {
            guard let x = args["x"]?.finite, let z = args["z"]?.finite, abs(x) <= reach, abs(z) <= reach else {
                throw refuse("x and z are metres within \(Int(reach)) of the centre")
            }
            return (x, z)
        }
        switch op {
        case .snapshot:
            try only([])
            return OfficeCall(id: id, op: op, args: [:])
        case .events:
            try only(["since_seq", "limit"])
            guard let since = whole(args["since_seq"]), since >= 0 else { throw refuse("since_seq must be a whole number") }
            var out: [String: JSON] = ["since_seq": .number(Double(since))]
            if let given = args["limit"] {
                guard let limit = whole(given), (1...eventsMax).contains(limit) else { throw refuse("limit is 1 to \(eventsMax)") }
                out["limit"] = .number(Double(limit))
            }
            return OfficeCall(id: id, op: op, args: .object(out))
        case .pin:
            try only(["session", "x", "z"])
            let who = try session()
            let (x, z) = try place()
            return OfficeCall(id: id, op: op, args: ["session": who, "x": .number(x), "z": .number(z)])
        case .unpin, .open:
            try only(["session"])
            return OfficeCall(id: id, op: op, args: ["session": try session()])
        case .hold:
            try only(["secs"])
            guard let secs = whole(args["secs"]), (1...holdMax).contains(secs) else { throw refuse("secs is 1 to \(holdMax)") }
            return OfficeCall(id: id, op: op, args: ["secs": .number(Double(secs))])
        case .homeHold:
            try only(["secs"])
            guard let secs = whole(args["secs"]), (0...holdMax).contains(secs) else { throw refuse("secs is 0 to \(holdMax)") }
            return OfficeCall(id: id, op: op, args: ["secs": .number(Double(secs))])
        case .town, .reopen:
            try only([])
            return OfficeCall(id: id, op: op, args: [:])
        case .delta:
            try only(["cursor"])
            guard case .object(let cursor)? = args["cursor"] else { throw refuse("a cursor is needed") }
            if let extra = Set(cursor.keys).subtracting(["epoch", "seq", "tick", "v"]).sorted().first { throw refuse("unknown cursor field \(extra)") }
            guard case .string(let epoch)? = cursor["epoch"], !epoch.isEmpty, epoch.count <= nameMax,
                  let seq = whole(cursor["seq"]), seq >= 0, let tick = whole(cursor["tick"]), tick >= 0,
                  let v = whole(cursor["v"]), v >= 0
            else { throw refuse("the cursor is {epoch, seq, tick, v} as loom gave it") }
            let back: [String: JSON] = ["epoch": .string(epoch), "seq": .number(Double(seq)), "tick": .number(Double(tick)), "v": .number(Double(v))]
            return OfficeCall(id: id, op: op, args: ["cursor": .object(back)])
        case .homePin:
            try only(["resident", "district", "x", "z"])
            let who = try resident()
            let district = try text("district", max: nameMax, "a district is needed")
            let (x, z) = try place()
            return OfficeCall(id: id, op: op, args: ["resident": who, "district": district, "x": .number(x), "z": .number(z)])
        case .homeUnpin:
            try only(["resident"])
            return OfficeCall(id: id, op: op, args: ["resident": try resident()])
        case .prefs:
            try only(Set(OfficePrefs.allowed.keys))
            var out: [String: JSON] = [:]
            for (key, allowed) in OfficePrefs.allowed {
                guard let given = args[key] else { continue }
                guard case .string(let value) = given, allowed.contains(value) else {
                    throw refuse("\(key) is one of \(allowed.sorted().joined(separator: ", "))")
                }
                out[key] = .string(value)
            }
            guard !out.isEmpty else { throw refuse("a setting is needed") }
            return OfficeCall(id: id, op: op, args: .object(out))
        }
    }

    /// The answer as JSON text, `{id, ok, value}` or `{id, ok: false, error}`, which the page parses itself: no part
    /// of it is ever run as script.
    static func reply(id: Int, _ answer: OfficeAnswer) -> String {
        let reply: Reply = switch answer {
        case .value(let value): Reply(id: id, ok: true, value: value, error: nil)
        case .failure(let message): Reply(id: id, ok: false, value: nil, error: message)
        }
        let data = (try? JSONEncoder().encode(reply)) ?? Data(#"{"id":\#(id),"ok":false,"error":"the answer could not be encoded"}"#.utf8)
        return String(decoding: data, as: UTF8.self)
    }

    private struct Reply: Encodable {
        let id: Int
        let ok: Bool
        let value: JSON?
        let error: String?
    }

    /// A whole number, from JSON's numbers.
    private static func whole(_ value: JSON?) -> Int? {
        guard case .number(let n)? = value, n.isFinite, n.rounded() == n, abs(n) < 9e15 else { return nil }
        return Int(n)
    }
}

private extension JSON {
    /// A finite number; a string never counts.
    nonisolated var finite: Double? {
        if case .number(let n) = self, n.isFinite { return n }
        return nil
    }
}

/// The office's files: the web bundle in the app's resources, served under `loom-room://office/`, and nothing else.
nonisolated enum OfficeFiles {
    static let scheme = "loom-room"
    static let host = "office"
    /// No network and no other origin: the page talks to loom only through the bridge.
    static let policy = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'"
    static let types = [
        "html": "text/html; charset=utf-8", "js": "text/javascript; charset=utf-8", "css": "text/css; charset=utf-8",
        "svg": "image/svg+xml", "png": "image/png", "json": "application/json", "woff2": "font/woff2",
    ]

    /// The bundle's folder in the app: `Contents/Resources/Room`.
    static var root: URL? { Bundle.main.resourceURL?.appending(path: "Room", directoryHint: .isDirectory) }

    /// The page to load: the look it starts in, the owner's town settings, and the hour and power state. `stopped`:
    /// its process died too often, so it opens as the list with a Reopen button and no WebGL.
    static func page(night: Bool, reduced: Bool, prefs: OfficePrefs = OfficePrefs(), clock: OfficeClock? = nil, stopped: Bool = false) -> URL {
        var parts = URLComponents()
        parts.scheme = scheme
        parts.host = host
        parts.path = "/index.html"
        parts.queryItems = [URLQueryItem(name: "theme", value: night ? "dark" : "light"), URLQueryItem(name: "rm", value: reduced ? "1" : "0")]
            + prefs.queryItems + (clock?.queryItems ?? []) + (stopped ? [URLQueryItem(name: "stopped", value: "1")] : [])
        return parts.url!
    }

    /// The file a request names inside `root`, or nil: another scheme or host, a hidden or parent path part, a link
    /// that leads out, or a type the office doesn't ship.
    static func file(for url: URL, root: URL) -> URL? {
        guard url.scheme == scheme, url.host() == host else { return nil }
        let parts = url.path(percentEncoded: false).split(separator: "/").map(String.init)
        guard !parts.isEmpty, !parts.contains(where: { $0.hasPrefix(".") || $0.contains("\\") }) else { return nil }
        let base = root.standardizedFileURL.resolvingSymlinksInPath()
        let file = parts.reduce(base) { $0.appending(path: $1) }.standardizedFileURL.resolvingSymlinksInPath()
        guard file.path.hasPrefix(base.path + "/"), types[file.pathExtension.lowercased()] != nil else { return nil }
        return file
    }

    static func type(of file: URL) -> String { types[file.pathExtension.lowercased()] ?? "application/octet-stream" }
}

/// The owner's town settings, kept in the app's preferences: the web view stores nothing between launches.
nonisolated struct OfficePrefs: Equatable, Sendable {
    /// Each setting and the values the page may ask for.
    static let allowed: [String: Set<String>] = [
        "look": ["blocks", "smooth"],
        "tier": ["auto", "high", "balanced", "low"],
        "ambient": ["attended", "always", "off"],
    ]
    static let defaults = ["look": "blocks", "tier": "auto", "ambient": "attended"]
    private static func key(_ name: String) -> String { "town.\(name)" }

    var values: [String: String] = OfficePrefs.defaults

    init() {}

    /// The settings kept in `store`; a value it no longer knows reads as the default.
    init(store: UserDefaults) {
        for (name, allowed) in Self.allowed {
            if let kept = store.string(forKey: Self.key(name)), allowed.contains(kept) { values[name] = kept }
        }
    }

    /// Keeps the settings of a `town.prefs.set` call the bridge already checked.
    static func keep(_ args: JSON, in store: UserDefaults) {
        for name in allowed.keys {
            if case .string(let value) = args[name], allowed[name]?.contains(value) == true { store.set(value, forKey: key(name)) }
        }
    }

    var queryItems: [URLQueryItem] {
        ["look", "tier", "ambient"].map { URLQueryItem(name: $0, value: values[$0]) }
    }
}

/// The hour and the power state the town is drawn for: the sun follows the hour, and on battery or in Low Power Mode
/// the town picks a lighter quality tier.
nonisolated struct OfficeClock: Equatable, Sendable {
    /// Local hours, 0 to 24.
    let hour: Double
    let battery: Bool
    let lowPower: Bool

    /// The local hour of `date`.
    static func hour(of date: Date, in calendar: Calendar = .current) -> Double {
        let parts = calendar.dateComponents([.hour, .minute], from: date)
        return Double(parts.hour ?? 12) + Double(parts.minute ?? 0) / 60
    }

    var queryItems: [URLQueryItem] {
        [URLQueryItem(name: "hour", value: String(format: "%.2f", hour)), URLQueryItem(name: "power", value: battery ? "battery" : "ac"),
         URLQueryItem(name: "lp", value: lowPower ? "1" : "0")]
    }
}
