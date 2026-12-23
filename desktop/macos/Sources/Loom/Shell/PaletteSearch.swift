import Foundation
import Observation

/// What the palette asks loom: `search.*` operations, answered in JSON. The app's core answers one call at a time,
/// for every page, so a search the owner has typed past must never hold its line.
nonisolated protocol SearchClient: AnyObject, Sendable {
    func search(_ operation: String, _ args: JSON) async throws -> JSON
}

extension DesktopClient: SearchClient {
    /// A search typed past is dropped here, before it takes the core's one line.
    func search(_ operation: String, _ args: JSON) throws -> JSON {
        try Task.checkCancellation()
        return try call(operation, arguments: args)
    }
}

/// One search at a time on a line to loom. A newer ask takes the one waiting place, and the running one is cancelled,
/// so the core drops it if it hasn't started; one that has finishes, and its answer is thrown away.
final class SearchLane {
    private var running: Task<Void, Never>?
    private var waiting: (() async -> Void)?

    var isBusy: Bool { running != nil }

    func submit(_ work: @escaping () async -> Void) {
        guard let running else { return start(work) }
        running.cancel()
        waiting = work
    }

    func cancel() {
        running?.cancel()
        waiting = nil
    }

    private func start(_ work: @escaping () async -> Void) {
        running = Task { [weak self] in
            await work()
            self?.next()
        }
    }

    private func next() {
        running = nil
        if let work = waiting {
            waiting = nil
            start(work)
        }
    }
}

/// ⌘K's search as the owner types: each key asks loom for the exact words at once (`quick`, no meaning leg), and a
/// moment after the last key for the full search, words and meaning. Each pass keeps one search running and one
/// waiting, the newest; an answer to anything but the newest words is never shown. Words that match nothing are
/// searched as the spelling nearby by loom itself, which names the words typed so the owner can search them instead.
@Observable
final class PaletteSearch {
    private(set) var answer: SearchAnswer?
    /// Until the full answer to the newest words comes.
    private(set) var pending = false
    private(set) var failure: String?
    /// The words are searched as typed, at the owner's word, after loom searched a spelling nearby.
    private(set) var exact = false
    var filter = SearchFilter.everything {
        didSet { if filter != oldValue { ask(typed, exact: exact) } }
    }
    private(set) var recentPrompts: [SearchHit] = []
    var recents = SearchRecents.load()

    @ObservationIgnored private(set) var typed = ""
    @ObservationIgnored private var generation = 0
    /// The newest words' answer that shows: its pass, so a quick answer never replaces the full one.
    @ObservationIgnored private var shown: (generation: Int, full: Bool)?
    @ObservationIgnored private let quick = SearchLane()
    @ObservationIgnored private let full = SearchLane()
    @ObservationIgnored private var settling: Task<Void, Never>?
    @ObservationIgnored private var askedAt: ContinuousClock.Instant?
    @ObservationIgnored private var logged = false
    @ObservationIgnored private let settle: Duration
    @ObservationIgnored private let client: () -> (any SearchClient)?

    /// `settle`: how long the full search waits after the last key.
    init(settle: Duration = .milliseconds(120), client: @escaping () -> (any SearchClient)?) {
        self.settle = settle
        self.client = client
    }

    /// Both passes are idle: nothing running or waiting.
    var isIdle: Bool { !quick.isBusy && !full.isBusy && settling == nil }

    /// The owner's last few prompts, for the empty palette.
    func loadRecentPrompts() async {
        guard let client = client(), let rows = try? await client.search("search.recent", .object([:])) else { return }
        recentPrompts = rows.array.compactMap(SearchHit.init)
    }

    /// Searches `query`; `exact` searches the words as typed, never a spelling nearby.
    func ask(_ query: String, exact: Bool = false) {
        typed = query
        self.exact = exact
        generation += 1
        let asked = generation
        settling?.cancel()
        settling = nil
        let words = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty, let client = client() else {
            quick.cancel()
            full.cancel()
            answer = nil
            shown = nil
            pending = false
            failure = nil
            return
        }
        if askedAt == nil { askedAt = .now }
        logged = false
        pending = true
        let kinds = filter.kinds
        quick.submit { [weak self] in
            let found = try? await client.search("search.query", Self.args(words, kinds: kinds, quick: true, exact: exact))
            self?.show(found.map { Result<JSON, any Error>.success($0) }, asked: asked, full: false)
        }
        let settle = settle
        settling = Task { [weak self] in
            try? await Task.sleep(for: settle)
            guard !Task.isCancelled, let self else { return }
            self.settling = nil
            self.full.submit { [weak self] in
                let found: Result<JSON, any Error>
                do { found = .success(try await client.search("search.query", Self.args(words, kinds: kinds, quick: false, exact: exact))) }
                catch { found = .failure(error) }
                self?.show(found, asked: asked, full: true)
            }
        }
    }

    /// The words as typed, after loom searched a spelling nearby instead.
    func searchTyped() {
        ask(typed, exact: true)
    }

    private func show(_ found: Result<JSON, any Error>?, asked: Int, full: Bool) {
        guard asked == generation else { return }
        switch found {
        case .success(let json)?:
            if !full, shown?.generation == asked, shown?.full == true { return }
            answer = SearchAnswer(json)
            shown = (asked, full)
            failure = nil
        case .failure(let error)? where full && !(error is CancellationError):
            failure = "Search is unavailable right now"
            // Rows for older words never stay under these.
            if shown?.generation != asked {
                answer = nil
                shown = nil
            }
        default: break
        }
        if full { pending = false }
    }

    private static func args(_ q: String, kinds: [String], quick: Bool, exact: Bool) -> JSON {
        JSON.args([
            "q": .string(q),
            "limit": .number(20),
            "quick": quick ? .bool(true) : nil,
            "kinds": kinds.isEmpty ? nil : .array(kinds.map(JSON.string)),
            "exact": exact ? .bool(true) : nil,
        ])
    }

    /// Remembers an opened row and logs the search once, with the row's rank, as the board's palette does.
    func opened(_ hit: SearchHit, rank: Int?) {
        recents.remember(hit)
        recents.save()
        log(rank: rank)
    }

    /// The palette closes: the search is logged once, without a click, before its words are cleared; then it starts
    /// over for the next time.
    func closed() {
        log(rank: nil)
        ask("")
        filter = .everything
        askedAt = nil
    }

    private func log(rank: Int?) {
        let words = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !logged, !words.isEmpty, let answer, let client = client() else { return }
        logged = true
        let ms = rank == nil ? nil : askedAt.map { start -> Int in
            let took = start.duration(to: .now).components
            return Int(took.seconds * 1000 + took.attoseconds / 1_000_000_000_000_000)
        }
        let args = JSON.args([
            "q": .string(words),
            "results": .number(Double(answer.total)),
            "clicked_rank": rank.map { .number(Double($0)) },
            "ms_to_click": ms.map { .number(Double($0)) },
        ])
        Task { _ = try? await client.search("search.log", args) }
    }
}
