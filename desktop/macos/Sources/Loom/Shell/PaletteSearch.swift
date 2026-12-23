import Foundation
import Observation

/// ⌘K's search as the owner types: each key asks loom for the exact words at once (`quick`, no meaning leg), and a
/// moment after the last key for the full search, words and meaning. A newer key drops the older asks. A search that
/// finds nothing but has a "did you mean" shows that word's results, and says so.
@Observable
final class PaletteSearch {
    private(set) var answer: SearchAnswer?
    /// The words searched instead of the typed ones, when those found nothing.
    private(set) var corrected: String?
    private(set) var pending = false
    private(set) var failure: String?
    var filter = SearchFilter.everything {
        didSet { if filter != oldValue { ask(typed) } }
    }
    private(set) var recentPrompts: [SearchHit] = []
    var recents = SearchRecents.load()

    @ObservationIgnored private var typed = ""
    @ObservationIgnored private var quickTask: Task<Void, Never>?
    @ObservationIgnored private var fullTask: Task<Void, Never>?
    @ObservationIgnored private var askedAt: ContinuousClock.Instant?
    @ObservationIgnored private var logged = false
    @ObservationIgnored private let client: () -> DesktopClient?

    /// The full search waits this long after the last key.
    static let settle: Duration = .milliseconds(120)

    init(client: @escaping () -> DesktopClient?) {
        self.client = client
    }

    /// The owner's last few prompts, for the empty palette.
    func loadRecentPrompts() async {
        guard let client = client(), let rows: JSON = try? await client.call("search.recent") else { return }
        recentPrompts = rows.array.compactMap(SearchHit.init)
    }

    func ask(_ query: String) {
        typed = query
        quickTask?.cancel()
        fullTask?.cancel()
        corrected = nil
        let words = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty, let client = client() else {
            answer = nil
            pending = false
            return
        }
        if askedAt == nil { askedAt = .now }
        logged = false
        pending = true
        let kinds = filter.kinds
        quickTask = Task { [weak self] in
            guard let found = await Self.search(client, words, kinds: kinds, quick: true), !Task.isCancelled else { return }
            // The full answer, when it came first, stays.
            if self?.pending == true { self?.answer = found }
        }
        fullTask = Task { [weak self] in
            try? await Task.sleep(for: Self.settle)
            guard !Task.isCancelled else { return }
            var found = await Self.search(client, words, kinds: kinds, quick: false)
            guard !Task.isCancelled else { return }
            var instead: String?
            if let first = found, first.total == 0, let better = first.suggestion {
                if let retried = await Self.search(client, better, kinds: kinds, quick: false), retried.total > 0 {
                    found = retried
                    instead = better
                }
            }
            guard !Task.isCancelled, let self else { return }
            if let found {
                self.answer = found
                self.corrected = instead
                self.failure = nil
            } else {
                self.failure = "Search is unavailable right now"
            }
            self.pending = false
        }
    }

    private static func search(_ client: DesktopClient, _ q: String, kinds: [String], quick: Bool) async -> SearchAnswer? {
        let args = JSON.args([
            "q": .string(q),
            "limit": .number(20),
            "quick": quick ? .bool(true) : nil,
            "kinds": kinds.isEmpty ? nil : .array(kinds.map(JSON.string)),
        ])
        guard let json: JSON = try? await client.call("search.query", arguments: args) else { return nil }
        return SearchAnswer(json)
    }

    /// Remembers an opened row and logs the search once, with the row's rank, as the board's palette does.
    func opened(_ hit: SearchHit, rank: Int?) {
        recents.remember(hit)
        recents.save()
        log(rank: rank)
    }

    /// The palette closed on a query: logged once, without a click.
    func closed() {
        log(rank: nil)
        quickTask?.cancel()
        fullTask?.cancel()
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
        Task { let _: JSON? = try? await client.call("search.log", arguments: args) }
    }
}
