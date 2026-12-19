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

    /// loom's answer: CER-12 merged, CER-14's CI failed and is failing, CER-15 is silent, CER-16 waits on CER-15.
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
        #expect(split.stuck.map(\.id) == ["CER-15", "CER-16"])
        #expect(split.rest.map(\.id) == ["CER-17"])
        #expect(report.notes["CER-14"]?.line == "CI failed · 2h")
        #expect(report.notes["CER-16"]?.line == "Waiting on CER-15, which is stuck")
    }

    @Test func movesAreNewestFirst() throws {
        let report = try JSONDecoder().decode(WorkSince.self, from: Data(#"{"moved": [{"id": "CER-2", "at": "2026-12-19T08:00:00Z", "line": "a"}, {"id": "CER-3", "at": "2026-12-19T09:00:00Z", "line": "b"}, {"id": "CER-2", "at": "2026-12-19T10:00:00Z", "line": "c"}], "stuck": []}"#.utf8))
        let split = SinceYouLooked(try ["CER-2", "CER-3"].map { try item(#""stage": "building""#, id: $0) }, report: report)
        #expect(split.moved.map(\.id) == ["CER-2", "CER-3"])
        #expect(report.notes["CER-2"]?.line == "c")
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

    @Test func aLineSpeaksForHowLongNotSince() throws {
        let line = try item(#""stage": "in_pr", "place": "in_review", "stage_since": "2026-12-16T04:30:00Z""#)
        #expect(line.spoken(finished: false, showsAgent: true, now: Self.date("2026-12-19T04:30:00Z")) == "Short, In review, in this step for 3 days")
    }

    @Test(arguments: [("planned", 0), ("building", 1), ("in_pr", 2), ("merged", 3), ("qa_verified", 3), ("in_prod", 4), ("unknown", 0)])
    func aStageIsOneOfFiveSteps(_ stage: String, _ step: Int) {
        #expect(Steps.step(stage) == step)
    }

    // MARK: Agents

    @Test func anAgentsSidebarLineSaysHowLongItWaits() throws {
        func session(_ state: String, _ minutes: Int, work: String?) throws -> AgentBoard.LiveSession {
            let on = work.map { #", "work": {"id": "CER-868", "title": "loom vcs", "short": "\#($0)", "stage": "building"}"# } ?? ""
            let json = #"{"id": "s1", "name": "Kaze", "state": "\#(state)", "minutes": \#(minutes), "line": "Working, no item linked"\#(on)}"#
            return try JSONDecoder().decode(AgentBoard.LiveSession.self, from: Data(json.utf8))
        }
        #expect(try session("waits", 900, work: nil).sidebarLine == "Waits on you · 15 h")
        #expect(try session("working", 2, work: "loom vcs").sidebarLine == "Working on loom vcs")
        #expect(try session("working", 2, work: nil).sidebarLine == "Working, no item linked")
        #expect(try session("quiet", 38, work: "loom vcs").sidebarLine == "Quiet for 38 min on loom vcs")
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
