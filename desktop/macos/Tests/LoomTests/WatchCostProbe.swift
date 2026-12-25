import Darwin
import Foundation
import Testing
@testable import Loom

/// What following loom costs this process while agents write all the time: how often loom is asked what changed,
/// how often it is read, and the processor time used, with no loom window seen and with one. Runs only when
/// `LOOM_WATCH_PROBE` names the seconds to watch for each.
@MainActor @Suite(.enabled(if: ProcessInfo.processInfo.environment["LOOM_WATCH_PROBE"] != nil), .serialized)
struct WatchCostProbe {
    private static var seconds: Double { Double(ProcessInfo.processInfo.environment["LOOM_WATCH_PROBE"] ?? "") ?? 60 }

    @Test(arguments: [false, true]) func watch(seen: Bool) async throws {
        let core = try Self.core()
        let model = TodayModel(client: core)
        model.isSeen = { seen }
        let start = Self.cpu()
        model.keepWatching()
        try await Task.sleep(for: .seconds(Self.seconds))
        model.stopWatching()
        let used = Self.cpu() - start
        // loom's own core counts no polls; its reads are the model's.
        let busy = core as? BusyLoom
        let polls = await busy?.polls ?? -1
        let reads = await busy?.reads ?? model.refreshCount
        let real = busy == nil
        let perMinute = 60 / Self.seconds
        print("""
            watch-probe core=\(real ? "loom" : "stand-in") seen=\(seen) seconds=\(Int(Self.seconds)) polls/min=\(Int((Double(polls) * perMinute).rounded())) \
            reads/min=\(Int((Double(reads) * perMinute).rounded())) cpu=\(String(format: "%.3f", used))s \
            cpu%=\(String(format: "%.3f", used / Self.seconds * 100))
            """)
        #expect(reads > 0 || !seen)
    }

    /// loom's own core on the scratch store `LOOM_WATCH_STORE` names (its `loom.db` and `loom.toml`), counted; else a
    /// stand-in whose reads cost nothing.
    private static func core() throws -> any LoomCalls {
        guard let store = ProcessInfo.processInfo.environment["LOOM_WATCH_STORE"], !store.isEmpty else { return BusyLoom() }
        return try DesktopClient(arguments: ["loom", "--config", "\(store)/loom.toml", "--db", "\(store)/loom.db"])
    }

    /// This process's user and system time, in seconds.
    private static func cpu() -> Double {
        var usage = rusage()
        getrusage(RUSAGE_SELF, &usage)
        func seconds(_ t: timeval) -> Double { Double(t.tv_sec) + Double(t.tv_usec) / 1_000_000 }
        return seconds(usage.ru_utime) + seconds(usage.ru_stime)
    }
}

/// A core whose agents never stop writing: every ask of what changed has news, and each read answers a full board
/// (28 asks, 40 items, 8 sessions), decoded as the app decodes loom's.
actor BusyLoom: LoomCalls {
    private(set) var polls = 0
    private(set) var reads = 0
    private var seq: Int64 = 0
    private let today: Data

    init() {
        let cards: [JSON] = (0..<28).map { i in
            ["id": .string("D-\(i)"), "kind": "decision", "what": .string("Pick the wording for screen \(i)"), "headline": "Pick the wording",
             "ask": "Which wording should the empty state use?", "options": ["A", "B"], "session_name": "Kai",
             "opened_at": "2026-12-20T10:00:00Z", "needs_proof": ["approve": false, "drop": false]]
        }
        let items: [JSON] = (0..<40).map { i in
            ["id": .string("ITEM-\(i)"), "title": .string("Item \(i)"), "short": .string("Item \(i)"), "stage": "building", "place": "worked_on"]
        }
        let sessions: [JSON] = (0..<8).map { i in
            ["id": .string("s\(i)"), "name": .string("Agent \(i)"), "state": "working", "minutes": 3, "line": "Building"]
        }
        let answer: JSON = [
            "date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "owner", "name": "Sam"],
            "cards": .array(cards), "agents": ["items": .array(items), "sessions": .array(sessions)], "shared": [],
        ]
        today = (try? JSONEncoder().encode(answer)) ?? Data()
    }

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        let data: Data
        switch op {
        case .todayGet:
            reads += 1
            data = today
        case .workSince:
            // Answers from the look it was asked about, as loom does.
            let since = try JSONDecoder().decode(JSON.self, from: JSONEncoder().encode(arguments))["since"]
            data = try JSONEncoder().encode(JSON.object(["since": since, "moved": [], "stuck": []]))
        case .spacesList:
            data = Data("[]".utf8)
        default:
            throw StandInRefusal(op: op)
        }
        return try JSONDecoder().decode(T.self, from: data)
    }

    func poll(after cursor: Int64) throws -> ChangePage {
        if cursor >= 0 { polls += 1 }
        seq += 1
        return try JSONDecoder().decode(ChangePage.self, from: Data(#"{"next_seq": \#(seq), "changed": true, "has_more": false, "has_facts": true}"#.utf8))
    }
}
