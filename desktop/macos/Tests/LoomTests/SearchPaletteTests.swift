import Foundation
import Testing
@testable import Loom

/// ⌘K over loom's search: rows grouped and narrowed as the board shows them, the words searched for marked, and
/// each kind opening where it matched.
@Suite struct SearchPaletteTests {
    fileprivate static func row(_ id: String, _ kind: String, group: String, target: String = "", why: String = "words",
                                snippet: String = "", marks: [[Int]] = [], session: String? = nil, work: String? = nil,
                                state: String? = nil, refs: [String] = []) -> JSON {
        .object([
            "id": .string(id), "kind": .string(kind), "group": .string(group), "title": .string("Title of \(id)"),
            "target": .string(target), "snippet": .string(snippet), "marks": .array(marks.map { .array($0.map { .number(Double($0)) }) }),
            "where": "body", "why": .string(why), "at": "2026-12-23T10:00:00.000Z",
            "session_id": session.map(JSON.string) ?? .null, "work_id": work.map(JSON.string) ?? .null, "more": 0,
            "state": state.map(JSON.string) ?? .null, "refs": .array(refs.map(JSON.string)),
        ])
    }

    /// One row of every kind loom's search returns, in the groups it puts them in.
    private static let every: [(String, String, String, String)] = [
        ("work:ACME-1", "item", "items", "/work/ACME-1"),
        ("work:ACME-2", "handoff", "items", "/work/ACME-2#handoff"),
        ("work:ACME-3", "comment", "items", "/work/ACME-3#c-01ABC"),
        ("work:ACME-4", "evidence", "items", "/work/ACME-4#e-01DEF"),
        ("decision:D-5", "decision", "items", "/decisions/D-5"),
        ("mistake:MK-6", "mistake", "sessions", "/mistakes?id=MK-6"),
        ("pr:https://github.com/acme/app/pull/7", "pr", "prs", "https://github.com/acme/app/pull/7"),
        ("commit:abc1234", "commit", "prs", "/work/ACME-1#pr"),
        ("msg:M-9", "message", "messages", "/room?m=M-9"),
        ("session:s-1", "session", "sessions", "/sessions/s-1"),
        ("prompt:s-1:31", "prompt", "sessions", "/sessions/s-1?at=31"),
        ("answer:s-1:40", "answer", "sessions", "/sessions/s-1?at=40"),
        ("report:a1b2", "report", "sessions", "/runs/R-3"),
        ("doc:/notes/plan.md#scope", "doc", "docs", "/notes/plan.md#scope"),
    ]

    private static func answer() -> SearchAnswer {
        let rows = every.map { row($0.0, $0.1, group: $0.2, target: $0.3, session: $0.1 == "prompt" || $0.1 == "answer" ? "s-1" : nil) }
        let byGroup = Dictionary(grouping: rows, by: { $0["group"].string ?? "" })
        let order = ["items", "sessions", "prs", "messages", "docs"]
        let groups: [JSON] = order.map { key in
            .object(["group": .string(key), "label": .string(key.capitalized), "total": .number(Double(byGroup[key]?.count ?? 0)),
                     "rows": .array(byGroup[key] ?? []), "shown": .bool(key != "docs")])
        }
        return SearchAnswer(.object([
            "query": "plan", "top": rows[0], "results": .array(rows), "groups": .array(groups), "total": .number(Double(rows.count)),
            "suggestion": .null, "index": .object(["behind": 0, "lag_s": 0, "semantic": "on", "chunks": 10, "waiting": 0]),
        ]))
    }

    @Test func everyKindIsReadAndBelongsToOneFilter() {
        let answer = Self.answer()
        #expect(answer.results.count == SearchKind.allCases.count, "every kind decodes")
        for hit in answer.results {
            let narrowing = SearchFilter.allCases.filter { $0 != .everything && $0 != .said && $0 != .replies && $0.admits(hit.kind) }
            #expect(narrowing.count == 1, "\(hit.kind) is in exactly one group filter: \(narrowing)")
        }
    }

    @Test func theTopHitLeadsThenTwoOfEachShownGroup() {
        let sections = SearchSections.build(Self.answer(), filter: .everything)
        #expect(sections.map(\.title) == ["Top hit", "Items", "Sessions", "Prs", "Messages"], "\(sections.map(\.title))")
        #expect(sections[0].hits.map(\.id) == ["work:ACME-1"])
        #expect(sections[1].hits.map(\.id) == ["work:ACME-2", "work:ACME-3"], "the top hit is not shown twice")
        #expect(sections.dropFirst().allSatisfy { $0.hits.count <= SearchSections.perGroup })
        #expect(!sections.contains { $0.title == "Docs" }, "a group the engine did not pick stays out")
        #expect(sections[1].more == 2 && sections[1].narrows == .items, "5 items, the top hit and 2 shown: 2 more, narrowed to Items")
        #expect(sections[2].more == SearchSections.build(Self.answer(), filter: .sessions)[0].hits.count - 2)
    }

    /// The kinds each filter keeps are the engine's own expansion of the names it sends, read from the file the
    /// engine's test checks too.
    @Test func eachFilterKeepsWhatTheEngineSendsBack() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("loom/fixtures/contract/search-kinds.json")
        let names = try JSONDecoder().decode([String: [String]].self, from: Data(contentsOf: file))
        for filter in SearchFilter.allCases where filter != .everything {
            let engine = Set(try filter.kinds.flatMap { name in try #require(names[name], "\(name) is a name the engine knows") })
            let admitted = Set(SearchKind.allCases.filter(filter.admits).map(\.rawValue))
            #expect(admitted == engine, "\(filter)")
        }
    }

    @Test func eachFilterKeepsItsKindsOnly() {
        let answer = Self.answer()
        let expected: [SearchFilter: Set<SearchKind>] = [
            .items: [.item, .handoff, .comment, .evidence, .decision],
            .messages: [.message],
            .sessions: [.session, .prompt, .answer, .report, .mistake],
            .prs: [.pr, .commit],
            .said: [.prompt],
            .replies: [.answer, .report],
            .docs: [.doc],
        ]
        for (filter, kinds) in expected {
            let sections = SearchSections.build(answer, filter: filter)
            #expect(sections.map(\.title) == [filter.label])
            #expect(Set(sections.flatMap { $0.hits.map(\.kind) }) == kinds, "\(filter)")
            #expect(!filter.kinds.isEmpty, "\(filter) narrows loom's search too")
        }
        #expect(SearchFilter.everything.kinds.isEmpty)
    }

    @Test func everyTimeTheOwnerTypedTheWordsShows() {
        var rows = (1...6).map { Self.row("prompt:s-1:\($0)", "prompt", group: "sessions", why: "phrase") }
        rows.append(Self.row("session:s-2", "session", group: "sessions"))
        let answer = SearchAnswer(.object([
            "results": .array(rows),
            "groups": .array([.object(["group": "sessions", "label": "Sessions", "total": 7, "rows": .array(rows), "shown": true])]),
            "total": 7,
        ]))
        let sections = SearchSections.build(answer, filter: .everything)
        #expect(sections.map(\.title) == ["Your messages"])
        #expect(sections[0].hits.count == 7)
    }

    @Test func theWordsSearchedForAreMarked() {
        let runs = SearchHit.runs("the session resume path", marks: [[12, 6], [4, 7], [2, 4]])
        #expect(runs == [
            SearchRun(text: "th", hit: false), SearchRun(text: "e se", hit: true), SearchRun(text: "ssion ", hit: false),
            SearchRun(text: "resume", hit: true), SearchRun(text: " path", hit: false),
        ], "in order, an overlapping mark skipped: \(runs)")
        let plain = SearchHit.runs("café ☕ resume", marks: [[7, 6], [40, 3]])
        #expect(plain.map(\.text).joined() == "café ☕ resume", "marks count characters and never run past the end")
        #expect(plain.last == SearchRun(text: "resume", hit: true))
    }

    @Test func eachKindOpensWhereItMatched() {
        let opened = Dictionary(uniqueKeysWithValues: Self.answer().results.map { ($0.kind, SearchOpening.of($0)) })
        #expect(opened[.item] == .item("ACME-1", .overview))
        #expect(opened[.handoff] == .item("ACME-2", .handoff), "at the handoff note")
        #expect(opened[.comment] == .item("ACME-3", .thread), "a comment opens the thread")
        #expect(opened[.evidence] == .item("ACME-4", .links), "at the links and evidence")
        #expect(opened[.decision] == .preview("decision:D-5"), "a settled decision reads in full")
        #expect(opened[.mistake] == .mistake("MK-6"), "the mistake itself")
        #expect(opened[.pr] == .link(URL(string: "https://github.com/acme/app/pull/7")!))
        #expect(opened[.commit] == .item("ACME-1", .links), "a commit opens at its item's PRs")
        #expect(opened[.message] == .message("M-9"), "the room at the message")
        #expect(opened[.session] == .session("s-1"))
        #expect(opened[.prompt] == .moment(session: "s-1", line: 31), "the owner's words open at their moment")
        #expect(opened[.answer] == .moment(session: "s-1", line: 40))
        #expect(opened[.report] == .preview("report:a1b2"))
        #expect(opened[.doc] == .preview("doc:/notes/plan.md#scope"))
        let open = SearchHit(Self.row("decision:D-8", "decision", group: "items", target: "/decisions/D-8", state: "open"))
        #expect(open.map(SearchOpening.of) == .ask("D-8"), "an open ask waits on Today")
        let onItem = SearchHit(Self.row("msg:M-10", "message", group: "messages", target: "/room?m=M-10", work: "ACME-1"))
        #expect(onItem.map(SearchOpening.of) == .item("ACME-1", .thread), "a message on an item is in its thread")
        let prompt = SearchHit(Self.row("prompt:s-1:2", "prompt", group: "sessions", refs: ["D-4", "M-2", "ACME-7"]))
        #expect(prompt?.ledTo == "ACME-7", "⌥Return opens the item a prompt led to, not an ask or a message")
    }

    @Test func aFilterTheWordsHoldComesOffWithItsWords() {
        let chip = SearchChip(.object(["kind": "repo", "label": "loom", "token": "repo:loom"]))
        #expect(chip?.removed(from: "resume repo:loom after reboot") == "resume after reboot")
    }

    @Test func recentOpensAreNewestFirstOnceAndKept() throws {
        let hits = Self.answer().results
        var recents = SearchRecents()
        for hit in hits { recents.remember(hit) }
        recents.remember(hits[2])
        #expect(recents.opened.count == SearchRecents.limit)
        #expect(recents.opened.first?.id == hits[2].id)
        #expect(Set(recents.opened.map(\.id)).count == recents.opened.count, "each once")
        let defaults = try #require(UserDefaults(suiteName: "loom.tests.search-recents"))
        defaults.removePersistentDomain(forName: "loom.tests.search-recents")
        recents.save(defaults)
        #expect(SearchRecents.load(defaults) == recents)
        #expect(SearchRecents.load(defaults).opened.first?.hit?.id == hits[2].id, "a recent opens as it did")
    }

    @Test func aRecentOpensWhereItDidThen() {
        var recents = SearchRecents()
        let ask = SearchHit(Self.row("decision:D-8", "decision", group: "items", target: "/decisions/D-8", state: "open"))!
        let onItem = SearchHit(Self.row("msg:M-10", "message", group: "messages", target: "/room?m=M-10", work: "ACME-1"))!
        recents.remember(ask)
        recents.remember(onItem)
        let back = recents.opened.compactMap(\.hit).map(SearchOpening.of)
        #expect(back == [.item("ACME-1", .thread), .ask("D-8")], "state and item kept: \(back)")
    }

    @Test func commandReturnListsEveryRowHeld() {
        let answer = Self.answer()
        let shown = SearchSections.build(answer, filter: .everything).flatMap(\.hits).count
        let every = SearchSections.build(answer, filter: .everything, all: true)
        #expect(every.flatMap(\.hits).count == answer.results.count, "every row, docs too")
        #expect(shown < answer.results.count)
    }

    @Test func theFootSaysWhatIsNotUpToDate() {
        var index = SearchIndex()
        index.lagSeconds = 0
        #expect(index.line == nil, "caught up and meaning on: nothing to say")
        index.behind = 12
        #expect(index.line == "12 changes not in search yet")
        index.behind = 0
        index.filesLagSeconds = 7200
        #expect(index.line == "Conversations last read 2 h ago")
        index.filesLagSeconds = 30
        index.semantic = "no_model"
        #expect(index.line?.hasPrefix("Exact words only") == true)
        index.lagSeconds = nil
        #expect(index.line == "Search is being built")
    }
}

/// loom's core as the app has it: one call at a time, in order. A call whose caller moved on before its turn is
/// dropped at the door, as `DesktopClient` drops it; one past the door runs to its end.
private actor FakeCore: SearchClient {
    struct Call: Sendable {
        let operation: String
        let q: String
        let quick: Bool
        let exact: Bool
    }

    private var queue: [(call: Call, turn: CheckedContinuation<Void, Never>)] = []
    private(set) var ran: [Call] = []
    var failing = false
    private let answer: @Sendable (Call) -> JSON

    init(answer: @escaping @Sendable (Call) -> JSON) {
        self.answer = answer
    }

    func search(_ operation: LoomOp, _ args: JSON) async throws -> JSON {
        let call = Call(operation: operation.rawValue, q: args["q"].string ?? "", quick: args["quick"].bool, exact: args["exact"].bool)
        await withCheckedContinuation { queue.append((call, $0)) }
        try Task.checkCancellation()
        ran.append(call)
        if failing && operation == .searchQuery { throw URLError(.cannotConnectToHost) }
        return answer(call)
    }

    var waiting: [Call] { queue.map(\.call) }

    func setFailing(_ on: Bool) { failing = on }

    /// Lets the oldest waiting call that `matches` take its turn.
    func serve(_ matches: @Sendable (Call) -> Bool = { _ in true }) {
        guard let at = queue.firstIndex(where: { matches($0.call) }) else { return }
        queue.remove(at: at).turn.resume()
    }
}

/// Each search answers with its words and its pass, so a test can tell which answer shows.
private func answered(_ call: FakeCore.Call) -> JSON {
    let total = call.q == "quokkka" && !call.exact ? 1 : (call.exact ? 0 : 1)
    let rows: [JSON] = total == 0 ? [] : [SearchPaletteTests.row("work:ACME-1", "item", group: "items", target: "/work/ACME-1")]
    return .object([
        "query": .string(call.q == "quokkka" && !call.exact ? "quokka" : "\(call.q) \(call.quick ? "quick" : "full")"),
        "corrected_from": call.q == "quokkka" && !call.exact ? "quokkka" : .null,
        "results": .array(rows), "groups": .array([]), "total": .number(Double(total)),
        "index": .object(["behind": 0, "lag_s": 0, "semantic": "on"]),
    ])
}

/// The palette's search against a core that answers when the test says: a burst of keys, answers out of order,
/// a word loom spelled differently, and a core that fails.
@MainActor @Suite struct PaletteSearchTests {
    /// Lets every waiting call in, oldest first, until both passes are idle and `done`.
    private func drain(_ core: FakeCore, _ search: PaletteSearch, until done: () -> Bool = { true }) async {
        for _ in 0..<10_000 {
            if await !core.waiting.isEmpty { await core.serve() }
            else if search.isIdle && done() { return }
            await Task.yield()
        }
        Issue.record("the search never settled")
    }

    /// Serves waiting calls, oldest first, until one that `stop` matches waits.
    private func serve(_ core: FakeCore, until stop: (FakeCore.Call) -> Bool) async {
        for _ in 0..<10_000 {
            let waiting = await core.waiting
            if waiting.contains(where: stop) { return }
            if !waiting.isEmpty { await core.serve() }
            await Task.yield()
        }
        Issue.record("the call never came")
    }

    @Test func aBurstOfKeysLeavesTheCoreFreeForOtherPages() async {
        let core = FakeCore(answer: answered)
        let search = PaletteSearch(settle: .zero) { core }
        let words = "release notes"
        for n in 1...words.count { search.ask(String(words.prefix(n))) }
        var otherDone = false
        // Another page reads the room while the owner types.
        Task {
            _ = try? await core.search(.roomRead, .object([:]))
            otherDone = true
        }
        await drain(core, search) { otherDone }
        let ran = await core.ran
        let searches = ran.filter { $0.operation == "search.query" }
        #expect(searches.map(\.q) == [words, words], "one quick and one full search, both for the newest words: \(searches.map(\.q))")
        #expect(ran.prefix { $0.operation != "room.read" }.count <= 1, "the room waited for at most one search: \(ran.map(\.operation))")
        #expect(search.answer?.query == "\(words) full")
        #expect(!search.pending)
    }

    @Test func anAnswerToOlderWordsNeverShows() async {
        let core = FakeCore(answer: answered)
        let search = PaletteSearch(settle: .zero) { core }
        search.ask("plan")
        await serve(core) { !$0.quick && $0.q == "plan" }
        #expect(search.answer?.query == "plan quick")
        search.ask("plans")
        // The older full search is past waiting for its words; it answers after the newer key.
        await core.serve { !$0.quick && $0.q == "plan" }
        for _ in 0..<50 { await Task.yield() }
        #expect(search.answer?.query != "plan full", "an answer to older words never shows")
        #expect(search.pending, "the newest words are still coming")
        await drain(core, search)
        #expect(search.answer?.query == "plans full")
        #expect(!search.pending)
    }

    @Test func wordsLoomSpelledDifferentlyCanBeSearchedAsTyped() async {
        let core = FakeCore(answer: answered)
        let search = PaletteSearch(settle: .zero) { core }
        search.ask("quokkka")
        await drain(core, search)
        #expect(search.answer?.correctedFrom == "quokkka" && search.answer?.query == "quokka", "loom's own correction, in one call")
        search.searchTyped()
        await drain(core, search)
        let last = await core.ran.last
        #expect(last?.q == "quokkka" && last?.exact == true, "the words as typed, at the owner's word")
        #expect(search.answer?.correctedFrom == nil && search.answer?.total == 0)
        #expect(search.exact)
        search.ask("quokkkas")
        #expect(!search.exact, "new words are corrected again")
    }

    @Test func aFailedSearchClearsRowsForOtherWords() async {
        let core = FakeCore(answer: answered)
        let search = PaletteSearch(settle: .zero) { core }
        search.ask("alpha")
        await drain(core, search)
        #expect(search.answer?.query == "alpha full")
        await core.setFailing(true)
        search.ask("beta")
        await drain(core, search)
        #expect(search.failure != nil && search.answer == nil, "no rows for alpha under beta")
        #expect(!search.pending)
        await core.setFailing(false)
        search.ask("gamma")
        await drain(core, search)
        #expect(search.failure == nil && search.answer?.query == "gamma full")
        search.ask("")
        #expect(search.answer == nil && search.failure == nil && !search.pending, "an empty field clears it all")
    }
}

/// Which line Return opens: the best result, never a line that changes the search unless it is picked.
@MainActor @Suite struct PaletteLinesTests {
    private static func answer(corrected: String? = nil, suggestion: String? = nil, total: Int = 2, relax: Bool = false) -> SearchAnswer {
        let rows = total == 0 ? [] : (1...total).map { SearchPaletteTests.row("work:ACME-\($0)", "item", group: "items", target: "/work/ACME-\($0)") }
        return SearchAnswer(.object([
            "query": "quokka", "corrected_from": corrected.map(JSON.string) ?? .null, "suggestion": suggestion.map(JSON.string) ?? .null,
            "top": rows.first ?? .null, "results": .array(rows), "total": .number(Double(total)),
            "groups": .array([.object(["group": "items", "label": "Items", "total": .number(Double(total)), "rows": .array(rows), "shown": true])]),
            "relax": relax ? .object(["kind": "repo", "label": "loom", "token": "repo:loom"]) : .null,
        ]))
    }

    private static func opened(_ lines: [PaletteLine], picked: String? = nil) -> String? {
        PaletteLines.current(in: lines, picked: picked).map { lines[$0].id }
    }

    @Test func returnOnACorrectedTypoOpensTheTopHit() {
        let lines = PaletteLines.build(query: "quokkka", answer: Self.answer(corrected: "quokkka"), filter: .everything, entries: [])
        #expect(lines.first?.id == "typed", "the correction leads the list")
        #expect(Self.opened(lines) == "h-work:ACME-1", "Return opens the top hit, not the words as typed")
        #expect(Self.opened(lines, picked: "typed") == "typed", "picked, it searches as typed")
    }

    @Test func returnWithADidYouMeanOpensTheTopHit() {
        let lines = PaletteLines.build(query: "quokka", answer: Self.answer(suggestion: "quokkas"), filter: .everything, entries: [])
        #expect(lines.first?.isLink == true)
        #expect(Self.opened(lines) == "h-work:ACME-1", "Return opens the top hit, not the spelling nearby")
        let up = PaletteLines.step(in: lines, from: PaletteLines.current(in: lines, picked: nil), by: -1)
        #expect(up.map { lines[$0].id } == "suggestion", "the arrows reach it")
    }

    @Test func aFilterToDropIsTheDefaultOnlyWhenNothingElseIs() {
        let alone = PaletteLines.build(query: "x repo:loom", answer: Self.answer(total: 0, relax: true), filter: .everything, entries: [])
        #expect(Self.opened(alone) == "relax")
        let place = PaletteEntry(kind: .place, title: "Room", mark: .symbol("bubble")) {}
        let withPlace = PaletteLines.build(query: "room repo:loom", answer: Self.answer(total: 0, relax: true), filter: .everything, entries: [place])
        #expect(Self.opened(withPlace)?.hasPrefix("e-") == true, "a place named this opens before the filter comes off")
        #expect(PaletteLines.current(in: [], picked: nil) == nil)
    }

    @Test func aPickGoneFromTheListFallsBackToTheBest() {
        let lines = PaletteLines.build(query: "quokka", answer: Self.answer(), filter: .everything, entries: [])
        #expect(Self.opened(lines, picked: "h-work:ACME-2") == "h-work:ACME-2", "the pick stays on its row")
        #expect(Self.opened(lines, picked: "h-work:ACME-9") == "h-work:ACME-1")
    }
}

/// A search's landing lives for one navigation, and the room's everyone conversation takes a message once its first
/// page is in, whether that page holds it or not.
@MainActor @Suite struct OpenAtTests {
    @Test func theRoomTakesAMessageOnceItsPageIsIn() {
        let model = TodayModel()
        model.openAt = .message("M-9")
        #expect(model.takeMessage(channel: "all", loaded: false) == nil, "not before the page is in")
        #expect(model.takeMessage(channel: "repo:loom", loaded: true) == nil, "another channel leaves it")
        #expect(model.openAt == .message("M-9"))
        #expect(model.takeMessage(channel: "all", loaded: true) == "M-9", "a reply or an old message opens by id")
        #expect(model.openAt == nil && model.takeMessage(channel: "all", loaded: true) == nil, "taken once")
    }

    @Test func aLandingNoViewTookIsDroppedOnTheNextPage() {
        let model = TodayModel()
        let hit = SearchHit(SearchPaletteTests.row("msg:M-9", "message", group: "messages", target: "/room?m=M-9"))!
        model.open(hit)
        #expect(model.page == .room && model.openAt == .message("M-9"), "its own page change keeps it")
        model.page = .work
        #expect(model.openAt == nil, "the next navigation drops it")
    }
}
