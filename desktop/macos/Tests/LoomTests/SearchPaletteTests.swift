import Foundation
import Testing
@testable import Loom

/// ⌘K over loom's search: rows grouped and narrowed as the board shows them, the words searched for marked, and
/// each kind opening where it matched.
@Suite struct SearchPaletteTests {
    private static func row(_ id: String, _ kind: String, group: String, target: String = "", why: String = "words",
                            snippet: String = "", marks: [[Int]] = [], session: String? = nil, work: String? = nil) -> JSON {
        .object([
            "id": .string(id), "kind": .string(kind), "group": .string(group), "title": .string("Title of \(id)"),
            "target": .string(target), "snippet": .string(snippet), "marks": .array(marks.map { .array($0.map { .number(Double($0)) }) }),
            "where": "body", "why": .string(why), "at": "2026-12-23T10:00:00.000Z",
            "session_id": session.map(JSON.string) ?? .null, "work_id": work.map(JSON.string) ?? .null, "more": 0,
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
        #expect(SearchSections.more(Self.answer(), shown: sections) > 0)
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
        #expect(opened[.handoff] == .item("ACME-2", .overview))
        #expect(opened[.comment] == .item("ACME-3", .thread), "a comment opens the thread")
        #expect(opened[.evidence] == .item("ACME-4", .overview))
        #expect(opened[.decision] == .decision("D-5"))
        #expect(opened[.mistake] == .mistakes)
        #expect(opened[.pr] == .link(URL(string: "https://github.com/acme/app/pull/7")!))
        #expect(opened[.commit] == .item("ACME-1", .overview))
        #expect(opened[.message] == .preview("msg:M-9"), "a room message opens on its words")
        #expect(opened[.session] == .session("s-1"))
        #expect(opened[.prompt] == .moment(session: "s-1", line: 31), "the owner's words open at their moment")
        #expect(opened[.answer] == .moment(session: "s-1", line: 40))
        #expect(opened[.report] == .preview("report:a1b2"))
        #expect(opened[.doc] == .preview("doc:/notes/plan.md#scope"))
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
