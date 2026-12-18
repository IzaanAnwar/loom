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

    private func item(_ fields: String) throws -> BoardItem {
        let json = "{\"id\": \"CER-1\", \"title\": \"A long title\", \"short\": \"Short\", \(fields)}"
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

    @Test func itFinishedWhenItTurnedDoneOrReachedProd() throws {
        let done = try item(#""stage": "in_pr", "state": "done", "state_since": "2026-12-18T08:00:00Z", "stage_since": "2026-12-10T08:00:00Z""#)
        let shipped = try item(#""stage": "in_prod", "state": "in_review", "state_since": "2026-12-01T08:00:00Z", "stage_since": "2026-12-17T08:00:00Z""#)
        let open = try item(#""stage": "in_pr", "state": "in_review", "state_since": "2026-12-01T08:00:00Z""#)
        #expect(done.finishedAt == Self.date("2026-12-18T08:00:00Z"))
        #expect(shipped.finishedAt == Self.date("2026-12-17T08:00:00Z"))
        #expect(open.finishedAt == nil && !open.isDone)
    }

    // MARK: Since you looked

    @Test func eachOpenItemGoesToTheFirstGroupThatHolds() throws {
        let looked = Self.date("2026-12-18T00:00:00Z")
        let asks = try item(#""stage": "in_pr", "place": "needs_you", "stage_since": "2026-12-18T05:00:00Z""#)
        let moved = try item(#""stage": "in_pr", "place": "in_review", "stage_since": "2026-12-18T06:00:00Z""#)
        let stuckButMoved = try item(#""stage": "building", "place": "not_moving", "stage_since": "2026-12-18T07:00:00Z""#)
        let stuck = try item(#""stage": "building", "place": "not_moving", "stage_since": "2026-12-10T07:00:00Z""#)
        let atTheLook = try item(#""stage": "in_pr", "place": "in_review", "stage_since": "2026-12-18T00:00:00Z""#)
        let never = try item(#""stage": "planned""#)
        let done = try item(#""stage": "in_prod", "state": "done", "stage_since": "2026-12-18T09:00:00Z""#)
        let split = SinceYouLooked([asks, moved, stuckButMoved, stuck, atTheLook, never, done], lookedAt: looked)
        #expect(split.needs.map(\.stageSince) == [asks.stageSince])
        #expect(split.moved.map(\.stageSince) == [stuckButMoved.stageSince, moved.stageSince])
        #expect(split.stuck.map(\.stageSince) == [stuck.stageSince])
        #expect(split.rest.map(\.stageSince) == [atTheLook.stageSince, never.stageSince])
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
        let finished = try item(#""stage": "in_prod", "state": "done", "state_since": "2026-12-18T04:30:00Z""#)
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
