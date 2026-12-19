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

    private func item(_ fields: String, id: String = "CER-1") throws -> BoardItem {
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
    ])
    func aFinishedItemSitsUnderItsDayAndSaysWhen(_ at: String, _ day: String, _ when: String) {
        let date = Self.date(at)
        #expect(FinishedDay.name(date, now: Self.now, calendar: Self.calendar) == day)
        #expect(FinishedDay.when(date, now: Self.now, calendar: Self.calendar) == when)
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

    /// loom's answer: CER-12 merged, CER-14's CI failed and is red, CER-15 is quiet, CER-16 waits on CER-15.
    @Test func eachOpenItemGoesToTheFirstGroupThatHolds() throws {
        let report = try JSONDecoder().decode(WorkSince.self, from: Data(contentsOf: Self.fixture("work-since.json")))
        let open = #""stage": "building", "place": "worked_on", "stage_since": "2026-12-18T05:00:00Z""#
        let items = try [
            item(#""stage": "in_pr", "place": "needs_you", "stage_since": "2026-12-18T05:00:00Z""#, id: "CER-12"),
            item(open, id: "CER-14"), item(open, id: "CER-15"), item(open, id: "CER-16"), item(open, id: "CER-17"),
            item(#""stage": "in_prod", "state": "done", "finished_at": "2026-12-19T09:00:00Z""#, id: "CER-18"),
        ]
        let split = SinceYouLooked(items, report: report)
        #expect(split.needs.map(\.id) == ["CER-12"])
        #expect(split.moved.map(\.id) == ["CER-14"])
        #expect(split.stuck[.silent]?.map(\.id) == ["CER-15"])
        #expect(split.stuck[.waitingOn]?.map(\.id) == ["CER-16"])
        #expect(split.rest.map(\.id) == ["CER-17"])
        let notes = report.notes(now: Self.date("2026-12-19T10:00:00Z"))
        #expect(notes["CER-14"] == WorkSince.Note(line: "CI failed · 2h", isBad: true))
        #expect(notes["CER-16"] == WorkSince.Note(line: "Waiting on CER-15, stuck for 26h", isBad: false))
    }

    /// Moves keep loom's order, newest first; an item both moved and stuck says its move.
    @Test func movesKeepLoomsOrder() throws {
        let report = try JSONDecoder().decode(WorkSince.self, from: Data(#"""
            {"since": "2026-12-19T07:00:00.000Z",
             "moved": [{"id": "CER-3", "at": "2026-12-19T08:00:00.000Z", "tone": "merged", "line": "a"},
                       {"id": "CER-2", "at": "2026-12-19T09:00:00.000Z", "tone": "bad", "line": "b"}],
             "stuck": [{"id": "CER-2", "reason": "checks_failing", "since": "2026-12-15T09:00:00.000Z", "line": "CI red on #9 for 4d"},
                       {"id": "CER-4", "reason": "a_new_reason", "since": "2026-12-15T09:00:00.000Z", "line": "d"}]}
            """#.utf8))
        let split = SinceYouLooked(try ["CER-2", "CER-3", "CER-4"].map { try item(#""stage": "building""#, id: $0) }, report: report)
        #expect(split.moved.map(\.id) == ["CER-3", "CER-2"])
        #expect(split.stuck[.other]?.map(\.id) == ["CER-4"])
        let notes = report.notes(now: Self.date("2026-12-19T10:00:00Z"))
        #expect(notes["CER-2"] == WorkSince.Note(line: "b", isBad: true))
        #expect(notes["CER-4"] == WorkSince.Note(line: "d", isBad: true), "stuck over three days is red")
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

    @Test func anEdgeMarksOnlyWhatItsColumnDoesNotSay() throws {
        let ask = try item(#""stage": "in_pr", "place": "needs_you", "ask": "decision""#)
        let failing = try item(#""stage": "in_pr", "place": "in_review", "ask": "merge_gate", "pr": {"number": 7, "url": "https://x/7", "state": "open", "ci": "failure"}"#)
        let mergedFailed = try item(#""stage": "merged", "pr": {"number": 8, "url": "https://x/8", "state": "merged", "ci": "failure"}"#)
        #expect(ask.exceptionHue(inAskColumn: false) == Ink.ask)
        #expect(ask.exceptionHue(inAskColumn: true) == nil)
        #expect(failing.exceptionHue(inAskColumn: true) == Ink.bad)
        #expect(mergedFailed.exceptionHue(inAskColumn: false) == nil)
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

    @Test(arguments: [("planned", 0), ("building", 1), ("in_pr", 2), ("merged", 3), ("qa_verified", 3), ("in_prod", 4), ("unknown", 0)])
    func aStageIsOneOfFiveSteps(_ stage: String, _ step: Int) {
        #expect(Steps.step(stage) == step)
    }

    /// A board column shows as many cards as the window is tall, and never fewer than six.
    @Test(arguments: [(0, 6), (600, 6), (900, 9), (1200, 13)] as [(CGFloat, Int)])
    func aColumnShowsWhatFits(_ height: CGFloat, _ cards: Int) {
        #expect(WorkBoard.fits(height: height) == cards)
    }

    // MARK: Agents

    @Test func anAgentsSidebarLineSaysHowLongItWaits() throws {
        func session(_ state: String, _ minutes: Int, work: String?) throws -> AgentBoard.LiveSession {
            let on = work.map { #", "work": {"id": "CER-868", "title": "loom vcs", "short": "\#($0)", "stage": "building"}"# } ?? ""
            let json = #"{"id": "s1", "name": "Kaze", "state": "\#(state)", "minutes": \#(minutes), "line": "Working, no item linked"\#(on)}"#
            return try JSONDecoder().decode(AgentBoard.LiveSession.self, from: Data(json.utf8))
        }
        let now = Self.date("2026-12-19T10:00:00Z")
        func line(_ state: String, _ minutes: Int, work: String?, asked: String? = nil) throws -> String {
            try session(state, minutes, work: work).sidebarLine(oldestAsk: asked.map(Self.date), now: now)
        }
        #expect(try line("waits", 900, work: nil) == "Waits on you · 15h")
        #expect(try line("working", 2, work: "loom vcs", asked: "2026-12-16T10:00:00Z") == "Waits on you · 3d", "an open ask says its own age")
        #expect(try line("working", 2, work: "loom vcs") == "Working on loom vcs")
        #expect(try line("working", 2, work: nil) == "Working, no item linked")
        #expect(try line("quiet", 38, work: "loom vcs") == "Quiet 38m on loom vcs")
        #expect(try line("quiet", 4, work: "loom vcs") == "On loom vcs", "a short pause is not news")
    }

    // MARK: Filters

    @Test func theFiltersSayWhatNarrowsThePage() {
        let shell = Shell()
        #expect(shell.filterWords.isEmpty)
        shell.labelFilter = ["vcs"]
        shell.assigneeFilter = ["kai"]
        shell.moduleFilter = "CER-868"
        shell.stageFilter = ["in_pr"]
        #expect(shell.filterWords == ["label vcs", "assigned to kai", "module CER-868", "in In review"])
        shell.labelFilter = ["vcs", "app"]
        #expect(shell.filterWords.first == "labels app, vcs")
        shell.assigneeFilter = []; shell.moduleFilter = nil; shell.stageFilter = []
        shell.showsArchived = true
        #expect(shell.filterSummary.hasSuffix(" · 2 filters"))
        #expect(shell.nothingMatches.hasPrefix("No archived item") && shell.nothingMatches.hasSuffix(" matches labels app, vcs."))
    }
}
