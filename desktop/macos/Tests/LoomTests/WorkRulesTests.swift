import Foundation
import SwiftUI
import Testing
@testable import Loom

/// The rules Work sorts, marks and words its lines by.
@MainActor @Suite struct WorkRulesTests {
    /// A Kolkata calendar and a clock fixed at 19 Dec 2026, 10:00 there.
    private static let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Kolkata")!
        calendar.locale = Locale(identifier: "en_GB")
        return calendar
    }()
    private static let now = date("2026-12-19T10:00:00+05:30")

    private static func date(_ text: String) -> Date { try! Date(text, strategy: .iso8601) }

    /// One of loom's contract answers, which its own tests check the core against.
    private static func fixture(_ name: String) -> URL {
        URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appending(path: "loom/fixtures/contract/\(name)")
    }

    private func item(_ fields: String, id: String = "ITEM-1") throws -> BoardItem {
        let json = "{\"id\": \"\(id)\", \"title\": \"A long title\", \"short\": \"Short\", \(fields)}"
        return BoardItem(try JSONDecoder().decode(AgentCard.self, from: Data(json.utf8)))
    }

    // MARK: Finished

    @Test(arguments: [
        ("2026-12-19T00:01:00+05:30", "Today", "00:01"),
        ("2026-12-18T23:59:00+05:30", "Yesterday", "23:59"),
        ("2026-12-13T12:00:00+05:30", "Sunday", "12:00"),
        ("2026-12-12T23:59:00+05:30", "Earlier", "12 Dec"),
        ("2026-12-19T15:00:00+05:30", "Today", "15:00"),
        ("2026-12-20T09:00:00+05:30", "Today", "09:00"),
    ])
    func aFinishedItemSitsUnderItsDayAndSaysWhen(_ at: String, _ day: String, _ when: String) {
        let date = Self.date(at)
        #expect(FinishedDay.name(date, now: Self.now, calendar: Self.calendar) == day)
        #expect(FinishedDay.when(date, now: Self.now, calendar: Self.calendar) == when)
    }

    /// Day first and a 24-hour clock, whatever the region's default.
    @Test func timesReadDayFirstOnATwentyFourHourClock() {
        var calendar = Self.calendar
        calendar.locale = Locale(identifier: "en_US")
        let date = Self.date("2026-12-17T14:32:00+05:30")
        #expect(Clock.dayAndTime(date, calendar: calendar) == "17 Dec, 14:32")
    }

    @Test func aFinishedItemWithNoTimeIsEarlier() {
        #expect(FinishedDay.name(nil, now: Self.now, calendar: Self.calendar) == FinishedDay.earlier)
    }

    /// loom's own agent card: the app reads when it finished from loom rather than working it out again.
    @Test func anAgentCardSaysWhenItFinished() throws {
        let card = try JSONDecoder().decode(AgentCard.self, from: Data(contentsOf: Self.fixture("agent-card.json")))
        #expect(card.finishedAt == Self.date("2026-12-10T09:00:00Z") && card.isDone)
        let open = try item(#""stage": "in_prod", "state": "in_review", "finished_at": null"#)
        #expect(open.finishedAt == nil && !open.isDone)
    }

    // MARK: Since you looked

    /// loom's answer: ITEM-12 merged, ITEM-14's CI failed and is red, ITEM-15 is quiet, ITEM-16 waits on ITEM-15. ITEM-12 also
    /// asks the owner: the ask is its chip, so it sits with what moved.
    @Test func eachOpenItemGoesToTheFirstGroupThatHolds() throws {
        let report = try JSONDecoder().decode(WorkSince.self, from: Data(contentsOf: Self.fixture("work-since.json")))
        let open = #""stage": "building", "place": "worked_on", "stage_since": "2026-12-18T05:00:00Z""#
        let items = try [
            item(#""stage": "in_pr", "place": "in_review", "ask": "decision", "stage_since": "2026-12-18T05:00:00Z""#, id: "ITEM-12"),
            item(open, id: "ITEM-14"), item(open, id: "ITEM-15"), item(open, id: "ITEM-16"), item(open, id: "ITEM-17"),
            item(#""stage": "in_prod", "state": "done", "finished_at": "2026-12-19T09:00:00Z""#, id: "ITEM-18"),
        ]
        let split = SinceYouLooked(items, report: report)
        #expect(split.moved.map(\.id) == ["ITEM-12", "ITEM-14"])
        #expect(split.stuck[.silent]?.map(\.id) == ["ITEM-15"])
        #expect(split.stuck[.waitingOn]?.map(\.id) == ["ITEM-16"])
        #expect(split.rest.map(\.id) == ["ITEM-17"])
        let notes = report.notes
        #expect(notes["ITEM-14"] == WorkSince.Note(line: "CI failed · 2h", isBad: true))
        #expect(notes["ITEM-16"] == WorkSince.Note(line: "Waiting on ITEM-15, stuck for 26h", isBad: false))
    }

    /// Moves keep loom's order, newest first; an item both moved and stuck says its move.
    @Test func movesKeepLoomsOrder() throws {
        let report = try JSONDecoder().decode(WorkSince.self, from: Data(#"""
            {"since": "2026-12-19T07:00:00.000Z",
             "moved": [{"id": "ITEM-3", "at": "2026-12-19T08:00:00.000Z", "tone": "merged", "line": "a"},
                       {"id": "ITEM-2", "at": "2026-12-19T09:00:00.000Z", "tone": "bad", "line": "b"}],
             "stuck": [{"id": "ITEM-2", "reason": "checks_failing", "since": "2026-12-15T09:00:00.000Z", "tone": "bad", "line": "CI red on #9 for 4d"},
                       {"id": "ITEM-4", "reason": "a_new_reason", "since": "2026-12-15T09:00:00.000Z", "tone": "bad", "line": "d"}]}
            """#.utf8))
        let split = SinceYouLooked(try ["ITEM-2", "ITEM-3", "ITEM-4"].map { try item(#""stage": "building""#, id: $0) }, report: report)
        #expect(split.moved.map(\.id) == ["ITEM-3", "ITEM-2"])
        #expect(split.stuck[.other]?.map(\.id) == ["ITEM-4"])
        let notes = report.notes
        #expect(notes["ITEM-2"] == WorkSince.Note(line: "b", isBad: true))
        #expect(notes["ITEM-4"] == WorkSince.Note(line: "d", isBad: true), "loom says when stuck turns red")
    }

    /// An answer read from an older look is not applied: the owner has looked again since it was asked.
    @Test func anAnswerFromAnOlderLookIsStale() throws {
        let looked = Self.date("2026-12-19T07:00:00Z")
        let report = try JSONDecoder().decode(WorkSince.self, from: Data(#"{"since": "2026-12-19T07:00:00.000Z", "moved": [], "stuck": []}"#.utf8))
        #expect(report.reads(from: looked))
        #expect(report.reads(from: looked.addingTimeInterval(0.4)), "loom reads the look to the second")
        #expect(!report.reads(from: looked.addingTimeInterval(60)))
    }

    /// The query loom gets is the one its fixture holds.
    @Test func theQueryIsLoomsShape() throws {
        let sent = try JSONEncoder().encode(WorkSinceQuery(lookedAt: Self.date("2026-12-19T08:00:00Z")))
        let fixture = try JSONSerialization.jsonObject(with: Data(contentsOf: Self.fixture("work-since-args.json"))) as? [String: String]
        let ours = try JSONSerialization.jsonObject(with: sent) as? [String: String]
        #expect(ours.map { Set($0.keys) } == fixture.map { Set($0.keys) })
    }

    // MARK: Marks and words

    /// A card's edge marks only what waits on you or is wrong: an ask first, then failed checks on an open PR.
    @Test func anEdgeMarksOnlyAnAskOrAFailure() throws {
        let ask = try item(#""stage": "in_pr", "place": "in_review", "ask": "decision", "pr": {"number": 7, "url": "https://x/7", "state": "open", "ci": "failure"}"#)
        let failing = try item(#""stage": "in_pr", "place": "in_review", "pr": {"number": 7, "url": "https://x/7", "state": "open", "ci": "failure"}"#)
        let mergedFailed = try item(#""stage": "merged", "pr": {"number": 8, "url": "https://x/8", "state": "merged", "ci": "failure"}"#)
        #expect(ask.exceptionHue == Ink.ask)
        #expect(failing.exceptionHue == Ink.bad)
        #expect(mergedFailed.exceptionHue == nil)
    }

    @Test func aTooltipSaysTheTitleThenWhatTheMarksStandFor() throws {
        let open = try item(#""stage": "in_pr", "repo": "loom", "stage_since": "2026-12-18T04:30:00Z", "pr": {"number": 7, "url": "https://x/7", "state": "open", "ci": "success"}"#)
        let lines = open.tooltip.split(separator: "\n").map(String.init)
        #expect(lines.count == 4)
        #expect(lines[0] == "A long title")
        #expect(lines[1] == "Pull request #7, checks passed")
        #expect(lines[2] == "Repo: loom")
        #expect(lines[3].hasPrefix("In this step since "))
        let finished = try item(#""stage": "in_prod", "state": "done", "finished_at": "2026-12-18T04:30:00Z""#)
        #expect(finished.tooltip.split(separator: "\n").last?.hasPrefix("Finished ") == true)
    }

    /// What VoiceOver reads: how long an open item has been in its step, when a finished one finished, and who is on it
    /// only where the line shows them.
    @Test(arguments: [
        (#""stage": "in_pr", "place": "in_review", "stage_since": "2026-12-16T04:30:00Z""#, false, true,
         "Short, In review, in this step for 3 days"),
        (#""stage": "in_pr", "place": "in_review", "stage_since": "2026-12-16T04:30:00Z", "health": {"session": "Kaze", "state": "working", "minutes": 0}"#,
         false, true, "Short, In review, Kaze is working, in this step for 3 days"),
        (#""stage": "in_pr", "place": "in_review", "stage_since": "2026-12-16T04:30:00Z", "health": {"session": "Kaze", "state": "working", "minutes": 0}"#,
         false, false, "Short, In review, in this step for 3 days"),
        (#""stage": "in_prod", "state": "done", "stage_since": "2026-12-16T04:30:00Z", "finished_at": null"#, true, true, "Short"),
    ])
    func aLineSpeaksForHowLongNotSince(_ fields: String, _ finished: Bool, _ showsAgent: Bool, _ spoken: String) throws {
        #expect(try item(fields).spoken(finished: finished, showsAgent: showsAgent, now: Self.date("2026-12-19T04:30:00Z")) == spoken)
    }

    @Test func aFinishedLineSaysWhenItFinished() throws {
        let line = try item(#""stage": "in_prod", "state": "done", "stage_since": "2026-12-16T04:30:00Z", "finished_at": "2026-12-18T09:00:00Z""#)
        let spoken = line.spoken(finished: true, showsAgent: true, now: Self.date("2026-12-19T04:30:00Z"))
        #expect(spoken.hasPrefix("Short, ") && spoken.contains("finished ") && !spoken.contains("in this step"))
    }

    @Test(arguments: [("planned", 0), ("building", 1), ("in_pr", 2), ("merged", 3), ("qa_verified", 4), ("in_prod", 4), ("unknown", 0)])
    func aStageIsOneOfFiveSteps(_ stage: String, _ step: Int) {
        #expect(Steps.step(stage) == step)
    }

    /// Every age by loom's rule (`clock::span`), so the app's ages and loom's lines agree.
    @Test(arguments: [(0, "1m"), (59, "59m"), (60, "1h"), (2879, "47h"), (2880, "2d"), (53_280, "37d")])
    func anAgeReadsAsLoomWritesIt(_ minutes: Int, _ words: String) {
        #expect(age(minutes: minutes) == words)
    }

    /// A handoff note's byline names its writer as a person reads them, and leaves out a time it cannot read.
    @Test func aHandoffBylineSaysWhoWroteIt() {
        #expect(HandoffNote(body: "", updatedAt: "not a time", updatedBy: "ana").byline == "Ana")
        #expect(HandoffNote(body: "", updatedAt: "", updatedBy: "agent:main").byline == "A session")
    }

    /// Since You Looked shows a report only when it reads from the current look and the last read worked.
    @Test func onlyACurrentReportIsShown() {
        let looked = Self.date("2026-12-19T09:00:00Z"), before = Self.date("2026-12-18T09:00:00Z")
        let report = WorkSince(since: WorkSinceQuery(lookedAt: looked).since, moved: [], stuck: [])
        #expect(SinceYouLooked.current(nil, failure: nil, lookedAt: looked) == nil)
        #expect(SinceYouLooked.current(report, failure: "busy", lookedAt: looked) == nil)
        #expect(SinceYouLooked.current(report, failure: nil, lookedAt: before) == nil, "asked before he looked again")
        #expect(SinceYouLooked.current(report, failure: nil, lookedAt: looked) == report)
    }

    /// The room's catch-up says where it starts by calendar days, not by 24-hour spans.
    @Test func aCatchUpStartsTodayYesterdayOnAWeekdayOrADate() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        calendar.locale = Locale(identifier: "en_GB")
        let now = Self.date("2026-12-19T08:00:00Z")
        let starts = ["2026-12-19T07:30:00Z", "2026-12-18T23:30:00Z", "2026-12-14T09:00:00Z", "2026-12-01T09:00:00Z"]
            .map { RoomCatchUp.start(Self.date($0), now: now, calendar: calendar) }
        #expect(starts == ["07:30", "yesterday at 23:30", "Monday at 09:00", "1 Dec"])
    }

    @Test func anAgeIsSpokenByTheSameRule() {
        #expect([0, 59, 2879, 2880].map { spokenAge(minutes: $0) } == ["1 minute", "59 minutes", "47 hours", "2 days"])
    }

    /// A board column shows as many cards as the window is tall, and never fewer than six.
    @Test(arguments: [(0, 6), (600, 6), (900, 9), (1200, 13)] as [(CGFloat, Int)])
    func aColumnShowsWhatFits(_ height: CGFloat, _ cards: Int) {
        #expect(WorkBoard.fits(height: height) == cards)
    }

    // MARK: Agents

    private static func session(_ state: String, _ minutes: Int, name: String = "Kaze", work: String? = nil,
                                line: String = "Working, no item linked", ended: Bool = false) throws -> AgentBoard.LiveSession {
        let on = work.map { #", "work": {"id": "ITEM-868", "title": "loom vcs", "short": "\#($0)", "stage": "building"}"# } ?? ""
        let end = ended ? #", "ended_at": "2026-12-18T10:00:00Z""# : ""
        let json = #"{"id": "\#(name)", "name": "\#(name)", "state": "\#(state)", "minutes": \#(minutes), "line": "\#(line)"\#(on)\#(end)}"#
        return try JSONDecoder().decode(AgentBoard.LiveSession.self, from: Data(json.utf8))
    }

    /// loom's session as the sidebar reads it, from the contract's own fixture.
    @Test func aStoppedAskerDecodesWithWhenItEnded() throws {
        let session = try JSONDecoder().decode(AgentBoard.LiveSession.self, from: Data(contentsOf: Self.fixture("live-session.json")))
        #expect((session.state, session.askID, session.work?.short) == (.waits, "D-1", "loom vcs"))
        #expect(session.endedAt?.loomDate == Self.date("2026-12-18T22:00:00Z"))
    }

    /// What it waits for and for how long, apart, so agents that all wait read differently; quiet is loom's state.
    @Test func anAgentsSidebarLineSaysWhatItWaitsForAndHowLong() throws {
        typealias Line = AgentBoard.LiveSession.SidebarLine
        let now = Self.date("2026-12-19T10:00:00Z")
        func line(_ session: AgentBoard.LiveSession, asked: String? = nil) -> Line {
            session.sidebarLine(oldestAsk: asked.map { Need.Open(title: "Run the restore drill?", at: Self.date($0)) }, now: now)
        }
        #expect(try line(Self.session("waits", 900, line: "Restore drill")) == Line(title: "Restore drill", age: "15h"))
        #expect(try line(Self.session("waits", 2, line: "Restore drill"), asked: "2026-12-16T10:00:00Z")
                == Line(title: "Run the restore drill?", age: "3d"), "an open ask says its own title and age")
        #expect(try line(Self.session("working", 2, work: "loom vcs"), asked: "2026-12-16T10:00:00Z")
                == Line(title: "Run the restore drill?", age: "3d"), "an agent at work with an open ask names the ask")
        #expect(try line(Self.session("waits", 2, line: "Restore drill", ended: true), asked: "2026-12-16T10:00:00Z")
                == Line(title: "Run the restore drill?", age: "3d", isStopped: true), "a stopped agent's ask still waits, and says it stopped")
        #expect(try line(Self.session("working", 2, work: "loom vcs")) == Line(title: "loom vcs", age: nil))
        #expect(try line(Self.session("working", 2)) == Line(title: "Working, no item linked", age: nil))
        #expect(try line(Self.session("quiet", 900, work: "loom vcs")) == Line(title: "Quiet 15h", age: nil))
        #expect(Line(title: "Restore drill", age: "3d").spoken == "Restore drill, waiting 3d")
        let stopped = Line(title: "Restore drill", age: "3d", isStopped: true)
        #expect((stopped.shown, stopped.spoken) == ("Stopped · Restore drill", "Stopped, Restore drill, waiting 3d"))
    }

    /// One read of the open asks gives each asker's and each item's oldest: two asks from one asker in mixed case
    /// count once, at the older; an ask with no time counts for nothing.
    @Test func theOldestAskIsReadOncePerAskerAndItem() {
        func ask(_ id: String, _ from: String, _ work: String, _ at: String?) -> Need {
            var card: [String: JSON] = ["id": .string(id), "session_name": .string(from), "work_id": .string(work)]
            if let at { card["opened_at"] = .string(at) }
            return Need(kind: .ask(Ask(card: .object(card))))
        }
        let needs = [ask("D-1", "Kai", "ITEM-1", "2026-12-18T10:00:00Z"), ask("D-2", "kai", "ITEM-2", "2026-12-16T10:00:00Z"),
                     ask("D-3", "Aki", "ITEM-1", nil)]
        #expect(Need.oldest(needs) { $0.from.map(Need.asker) } == ["kai": Need.Open(title: needs[1].short, at: Self.date("2026-12-16T10:00:00Z"))])
        #expect(needs[1].isFrom("Kai") && !needs[1].isFrom("Aki") && !needs[1].isFrom(nil), "an asker is matched in any case")
        #expect(Need.oldest(needs, by: \.work).mapValues(\.at) == ["ITEM-1": Self.date("2026-12-18T10:00:00Z"), "ITEM-2": Self.date("2026-12-16T10:00:00Z")])
    }

    /// An ask names its session as it was written: a stopped "Kai" is found by an ask from "kai".
    @Test func anAskFindsItsSessionInAnyCase() throws {
        let kai = try Self.session("waits", 2, name: "Kai", ended: true)
        #expect(AgentBoard.LiveSession.byAsker([kai])[Need.asker("kai")]?.endedAt != nil)
    }

    /// Need order: waits by oldest ask, then at work, then quiet, each the most recently active first, then stopped.
    @Test func agentsThatWaitComeFirstLongestWaitingAtTheTop() throws {
        let asked = ["Moss": Self.date("2026-12-18T10:00:00Z"), "Kai": Self.date("2026-12-16T10:00:00Z")]
        let sessions = try [Self.session("quiet", 900, name: "Aki"), Self.session("working", 2, name: "Kai"),
                            Self.session("quiet", 60, name: "Asahi"), Self.session("working", 9, name: "Kaze"),
                            Self.session("waits", 2, name: "Rin", ended: true), Self.session("working", 3, name: "Umi"),
                            Self.session("working", 2, name: "Moss"), Self.session("waits", 30, name: "Sora")]
        let now = Self.date("2026-12-18T12:00:00Z")
        let order = AgentBoard.LiveSession.ordered(sessions, now: now) { asked[$0] }.map(\.name)
        #expect(order == ["Kai", "Moss", "Sora", "Umi", "Kaze", "Asahi", "Aki", "Rin"], "one that waits with no ask, by its wait")
    }

    /// The board's columns: what moves. Finished items stay in the list, except when finished is the grouping, and so do
    /// what is not moving and what no one started.
    @Test func theBoardShowsOnlyWhatMoves() {
        func group(_ id: String, finished: Bool = false) -> Loom.WorkGroup { Loom.WorkGroup(id: id, title: id, items: [], isFinished: finished) }
        #expect(group(Place.inReview.rawValue).isOnBoard(.status))
        #expect(!group(Loom.WorkGroup.sharedDone, finished: true).isOnBoard(.shared))
        #expect(group("Today", finished: true).isOnBoard(.finished))
        #expect(!group(Place.notMoving.rawValue).isOnBoard(.status) && !group(Loom.WorkGroup.notStarted).isOnBoard(.status))
    }

    // MARK: Filters

    @Test func theFiltersSayWhatNarrowsThePage() throws {
        let suite = "WorkRulesTests.filters"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        defer { defaults.removePersistentDomain(forName: suite) }
        let shell = Shell(defaults: defaults)
        #expect(shell.filterWords.isEmpty)
        shell.labelFilter = ["vcs"]
        shell.assigneeFilter = ["kai"]
        shell.moduleFilter = "ITEM-868"
        shell.stageFilter = ["in_pr"]
        #expect(shell.filterWords == ["label “vcs”", "assigned to kai", "module ITEM-868", "in In review"])
        shell.labelFilter = ["vcs", "app"]
        #expect(shell.filterWords.first == "labels “app”, “vcs”")
        shell.assigneeFilter = []; shell.moduleFilter = nil; shell.stageFilter = []
        shell.showsArchived = true
        #expect(shell.filterSummary.hasSuffix(" · 2 filters"))
        #expect(shell.nothingMatches.hasPrefix("No archived item") && shell.nothingMatches.hasSuffix(" matches labels “app”, “vcs”."))
        shell.asksOnly = true
        #expect(shell.hasFilters && shell.filterSummary.hasSuffix(" · 3 filters"))
        let asking = try item(#""stage": "in_pr", "place": "in_review", "areas": ["app"], "ask": "decision""#)
        let quiet = try item(#""stage": "in_pr", "place": "in_review", "areas": ["app"]"#, id: "ITEM-2")
        shell.showsArchived = false
        #expect(shell.matches(asking) && !shell.matches(quiet), "Asks You keeps only items that ask")
        shell.showsArchived = true
        #expect(shell.nothingMatches.hasSuffix(" asks you and matches labels “app”, “vcs”."))
        shell.labelFilter = []; shell.showsArchived = false
        #expect(shell.nothingMatches.hasPrefix("No open item") && shell.nothingMatches.hasSuffix(" asks you."))
        shell.clearFilters()
        #expect(!shell.asksOnly && !shell.hasFilters)
    }
}

/// Arrow keys on the board move within a column and across columns, skipping empty ones.
@Suite struct BoardStepTests {
    private let columns = [["a1", "a2", "a3"], [], ["c1"], ["d1", "d2"]]

    @Test func startsAtTheFirstCard() {
        #expect(BoardStep.down.next(from: nil, in: columns) == "a1")
    }

    @Test func movesWithinAColumnAndStopsAtItsEnds() {
        #expect(BoardStep.down.next(from: "a1", in: columns) == "a2")
        #expect(BoardStep.down.next(from: "a3", in: columns) == "a3")
        #expect(BoardStep.up.next(from: "a1", in: columns) == "a1")
    }

    @Test func movesAcrossColumnsKeepingTheRowWhereItCan() {
        #expect(BoardStep.right.next(from: "a3", in: columns) == "c1")
        #expect(BoardStep.right.next(from: "c1", in: columns) == "d1")
        #expect(BoardStep.left.next(from: "d2", in: columns) == "c1")
        #expect(BoardStep.right.next(from: "d2", in: columns) == "d2")
    }
}

/// Help > Keyboard Shortcuts lists every key the app answers: each menu command, and each key a page or sheet sets.
@MainActor @Suite struct ShortcutsListTests {
    /// Every key the list shows, one chord at a time ("⌥↑ ⌥↓" is two).
    static func listed(_ model: TodayModel) -> Set<String> {
        let rows = ShortcutsView.menus(model.actions).flatMap(\.rows) + ShortcutsView.pageKeys
        return Set(rows.flatMap { $0.keys.split(separator: " ").map(String.init) })
    }

    /// The keys a `.keyboardShortcut(` call sets, as the list writes them; nil for one it can't read.
    static func keys(_ call: String) -> String? {
        let known: [(String, String)] = [
            (".cancelAction", "esc"), (".defaultAction", "↩"), (".return, modifiers: .command", "⌘↩"),
            ("\"/\", modifiers: .command", "⌘/"), (".upArrow, modifiers: .option", "⌥↑"),
            (".downArrow, modifiers: .option", "⌥↓"),
        ]
        return known.first { call.hasPrefix($0.0) }?.1
    }

    @Test func everyMenuCommandIsListed() {
        let model = TodayModel()
        let titles = ShortcutsView.menus(model.actions).flatMap(\.rows).map(\.what)
        for action in model.actions where !action.shortcutText.isEmpty {
            #expect(titles.contains(action.title), "\(action.title) is missing from Keyboard Shortcuts")
        }
    }

    /// Reads the sources, so a key added by hand to a view or a menu can't be left off the list.
    @Test func everyKeyInTheSourcesIsListed() throws {
        let listed = Self.listed(TodayModel())
        var found = 0
        for (file, text) in try AccessibilityLintTests.files() {
            for part in text.components(separatedBy: ".keyboardShortcut(").dropFirst() {
                // The action list's own keys are checked against its titles above.
                if part.hasPrefix("action.key") { continue }
                found += 1
                let keys = try #require(Self.keys(part), "\(file): can't read the keys of .keyboardShortcut(\(part.prefix(40))")
                #expect(listed.contains(keys), "\(file): \(keys) is missing from Keyboard Shortcuts")
            }
        }
        #expect(found >= 10, "the scan found only \(found) keys")
    }

    @Test func theScanReadsTheFormsInUse() {
        #expect(Self.keys(".upArrow, modifiers: .option)") == "⌥↑")
        #expect(Self.keys(".cancelAction)") == "esc")
        #expect(Self.keys("\"k\", modifiers: .command)") == nil, "an unknown key fails the scan rather than passing")
    }
}
