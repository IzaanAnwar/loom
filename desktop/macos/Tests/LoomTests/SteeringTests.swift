import AppKit
import Foundation
import Testing
@testable import Loom

/// Picking items on Work, moving over the board with the keys, and what the owner's levers send and say.
@MainActor @Suite struct SteeringTests {
    private let order = ["A", "B", "C", "D", "E"]

    @Test func commandClickPicksAndUnpicksOne() {
        var picks = WorkPicks()
        picks.toggle("B")
        picks.toggle("D")
        #expect(picks.ordered(order) == ["B", "D"])
        picks.toggle("B")
        #expect(picks.ordered(order) == ["D"])
    }

    @Test func shiftClickTakesTheRunFromTheLastPickInEitherDirection() {
        var picks = WorkPicks()
        picks.toggle("B")
        picks.extend(to: "D", in: order)
        #expect(picks.ordered(order) == ["B", "C", "D"])
        picks.restart(at: "D")
        picks.extend(to: "A", in: order)
        #expect(picks.ordered(order) == ["A", "B", "C", "D"], "a plain click anchors the run without picking")
    }

    @Test func shiftClickWithNoAnchorShownPicksJustThatOne() {
        var picks = WorkPicks()
        picks.toggle("Z")
        picks.extend(to: "C", in: order)
        #expect(picks.ordered(order) == ["C"])
    }

    @Test func picksOutOfSightAreDropped() {
        var picks = WorkPicks()
        picks.toggle("A")
        picks.toggle("C")
        picks.keep(only: ["A", "B"])
        #expect(picks.ordered(order) == ["A"])
        picks.extend(to: "B", in: order)
        #expect(picks.ordered(order) == ["A", "B"], "the anchor was cut, so the run starts again")
        picks.clear()
        #expect(picks.isEmpty)
    }

    @Test func modifierKeysChooseWhatAClickDoes() {
        #expect(PickClick([]) == .open)
        #expect(PickClick(.command) == .toggle)
        #expect(PickClick(.shift) == .extend)
        #expect(PickClick([.command, .shift]) == .toggle)
    }

    @Test func archivingPickedSharedItemsIsOneActThatCountsEachRefusal() {
        let act = OwnerAct.archive(["shared:1", "shared:2"])
        #expect(act.operation == .sharedArchiveMany)
        #expect(act.args == ["ids": ["shared:1", "shared:2"], "archived": true])
        let answer: JSON = ["done": ["shared:1"], "failed": [["id": "shared:2", "why": "the hub said no"]]]
        #expect(BulkWords.line(answer, done: act.done) == "Archived 1 item. Not shared:2: the hub said no")
        #expect(BulkBar.most == 50, "the bar offers no act on more than loom takes at once")
    }

    @Test func arrowsMoveOverTheBoardsColumns() {
        let columns = [["A", "B", "C"], [], ["D"], ["E", "F"]]
        #expect(BoardKeys.move(from: nil, .down, columns: columns) == "A", "nothing focused starts at the first card")
        #expect(BoardKeys.move(from: "A", .down, columns: columns) == "B")
        #expect(BoardKeys.move(from: "C", .down, columns: columns) == "C", "stops at the column's end")
        #expect(BoardKeys.move(from: "A", .up, columns: columns) == "A")
        #expect(BoardKeys.move(from: "C", .right, columns: columns) == "D", "skips an empty column, to its last card")
        #expect(BoardKeys.move(from: "D", .right, columns: columns) == "E")
        #expect(BoardKeys.move(from: "F", .right, columns: columns) == "F", "stops at the last column")
        #expect(BoardKeys.move(from: "F", .left, columns: columns) == "D")
        #expect(BoardKeys.move(from: "gone", .left, columns: columns) == "A")
        #expect(BoardKeys.move(from: nil, .left, columns: [[], []]) == nil)
    }

    @Test func aBulkActSaysWhatChangedAndWhatLoomRefused() {
        #expect(BulkWords.line(["done": ["A", "B"], "failed": []], done: "Cancelled") == "Cancelled 2 items")
        #expect(BulkWords.line(["done": ["A"], "failed": [["id": "B", "why": "B is done already"]]], done: "Snoozed")
            == "Snoozed 1 item. Not B: B is done already")
        #expect(BulkWords.line(["done": [], "failed": [["id": "A", "why": "x"], ["id": "B", "why": "y"]]], done: "Planned for Later")
            == "Nothing planned for later. Not A: x and 1 more")
    }

    @Test func leversSendLoomsArguments() {
        #expect(OwnerAct.cancel(["A", "B"], why: " stale ").args == ["ids": ["A", "B"], "reason": "stale"])
        #expect(OwnerAct.plan(["A"], for: .later).args == ["ids": ["A"], "horizon": "later"])
        let give = OwnerAct.give("ITEM-7", short: "Billing", to: "6f1c2d3e", name: "Kai", note: "")
        #expect(give.args == ["to": "6f1c2d3e", "kind": "handoff", "work": "ITEM-7", "text": "Please take Billing (ITEM-7) from here."],
                "the handoff goes to the session's id, since two can share a name")
        #expect(give.done == "Gave “Billing” to Kai")
        #expect(OwnerAct.stop(session: "s1", name: "Kai").operation == .sessionStop)
        #expect(OwnerAct.stop(helper: "r1", name: "builder-1").operation == .runStop)
        let draft = LocalDraft(title: " Faster sign-in ", body: "", repo: nil)
        #expect(OwnerAct.newItem(draft).args == ["title": "Faster sign-in", "type": "feature", "horizon": "next", "priority": "medium"],
                "an empty description and no repo send nothing")
        let check = QACheck(passed: false, environment: "qa", checks: "signed in", result: "500")
        #expect(OwnerAct.qaCheck("ITEM-7", QACheck()) == nil, "nothing is recorded before Passed or Failed is picked")
        #expect(OwnerAct.qaCheck("ITEM-7", check)?.args
            == ["id": "ITEM-7", "ok": false, "environment": "qa", "checks": "signed in", "result": "500"])
    }

    @Test func aQACheckSaysWhatItStillNeeds() {
        var check = QACheck()
        #expect(check.missing == "Pick Passed or Failed", "the form starts with no answer")
        check.passed = true
        #expect(check.missing == "Say where you checked it")
        check.environment = "qa"
        #expect(check.missing == "Say what you checked")
        check.checks = "signed in"
        #expect(check.missing == "Say what you saw")
        check.result = "works"
        #expect(check.missing == nil)
    }

    @Test func snoozeDaysAreThisMacsCalendarDays() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try #require(TimeZone(identifier: "Asia/Kolkata"))
        // Thursday 24 December 2026, 23:30 in Kolkata: still the 24th there.
        let now = try Date("2026-12-24T23:30:00+05:30", strategy: .iso8601)
        let choices = SnoozeDay.choices(from: now, calendar: calendar).map { ($0.title, SnoozeDay.wire($0.day, calendar: calendar)) }
        #expect(choices.map(\.0) == ["Tomorrow", "Next Monday", "In a Week", "In a Month"])
        #expect(choices.map(\.1) == ["2026-12-25", "2026-12-28", "2026-12-31", "2027-01-24"])
    }

    @Test func theStaleFilterKeepsOnlyStaleItems() {
        let shell = Shell(defaults: UserDefaults(suiteName: "steering-\(UUID())")!)
        #expect(!shell.hasFilters)
        shell.staleOnly = true
        #expect(shell.hasFilters)
        #expect(shell.filterSummary.contains("1 filter"))
        shell.clearFilters()
        #expect(!shell.staleOnly)
    }

    @Test func theRosterPutsRunningAgentsFirstWithTheirHelpers() {
        let sessions: [JSON] = [
            ["session_id": "s1", "name": "Kai", "running": 4242],
            ["session_id": "s2", "name": "Moss", "restore": true],
            ["session_id": "s3", "name": "Aki"],
        ]
        let runs: [JSON] = [
            ["id": "r1", "session_id": "s1", "kind": "builder", "exec_state": "running"],
            ["id": "r0", "session_id": "s1", "kind": "session", "exec_state": "running"],
            ["id": "r2", "session_id": "s2", "kind": "reviewer", "exec_state": "lost"],
        ]
        let roster = AgentRoster(sessions: sessions, runs: runs, live: [])
        #expect(roster.running.map { $0["session_id"].text } == ["s1"])
        #expect(roster.recent.map { $0["session_id"].text } == ["s2", "s3"])
        #expect(roster.helpers(of: sessions[0]).map { $0["id"].text } == ["r1"], "a session's own run is not its helper")
        #expect(roster.helpers(of: sessions[1]).map { $0["id"].text } == ["r2"])
        #expect(roster.headline == "1 session cut off, ready to restore")
    }

    @Test func aChangeOfStateOrActivityNeverMovesARow() {
        let ids = { (roster: AgentRoster) in roster.running.map { $0["session_id"].text } }
        let helpers = { (roster: AgentRoster) in roster.helpers(of: ["session_id": "s1"]).map { $0["id"].text } }
        // loom lists sessions by last activity, which changes every few seconds.
        let before = AgentRoster(sessions: [
            ["session_id": "s3", "name": "Kai", "running": 3, "started_at": "2026-12-25T10:00:00Z", "last_seen_at": "2026-12-25T12:03:00Z"],
            ["session_id": "s1", "name": "Kaze", "running": 1, "started_at": "2026-12-25T08:00:00Z", "last_seen_at": "2026-12-25T12:02:00Z"],
            ["session_id": "s2", "name": "Shiro", "running": 2, "started_at": "2026-12-25T09:00:00Z", "last_seen_at": "2026-12-25T12:01:00Z"],
        ], runs: [
            ["id": "r2", "session_id": "s1", "kind": "reviewer", "exec_state": "awaiting_owner", "started_at": "2026-12-25T11:00:00Z"],
            ["id": "r1", "session_id": "s1", "kind": "builder", "exec_state": "running", "started_at": "2026-12-25T10:30:00Z"],
        ], live: [])
        let after = AgentRoster(sessions: [
            ["session_id": "s2", "name": "Shiro", "running": 2, "started_at": "2026-12-25T09:00:00Z", "last_seen_at": "2026-12-25T12:09:00Z"],
            ["session_id": "s3", "name": "Kai", "running": 3, "started_at": "2026-12-25T10:00:00Z", "last_seen_at": "2026-12-25T12:08:00Z"],
            ["session_id": "s1", "name": "Kaze", "running": 1, "started_at": "2026-12-25T08:00:00Z", "last_seen_at": "2026-12-25T12:07:00Z"],
        ], runs: [
            ["id": "r1", "session_id": "s1", "kind": "builder", "exec_state": "stalled", "started_at": "2026-12-25T10:30:00Z"],
            ["id": "r2", "session_id": "s1", "kind": "reviewer", "exec_state": "running", "started_at": "2026-12-25T11:00:00Z"],
        ], live: [])
        #expect(ids(before) == ["s1", "s2", "s3"], "oldest first")
        #expect(ids(after) == ids(before))
        #expect(helpers(before) == ["r1", "r2"])
        #expect(helpers(after) == helpers(before))
    }

    @Test func whileHeldRowsStayWhereTheyStood() {
        let shown = AgentRoster(sessions: [
            ["session_id": "s1", "name": "Kaze", "running": 1, "started_at": "2026-12-25T08:00:00Z"],
            ["session_id": "s2", "name": "Shiro", "running": 2, "started_at": "2026-12-25T09:00:00Z"],
        ], runs: [["id": "r1", "session_id": "s2", "kind": "builder", "exec_state": "running"]], live: [])
        // Kaze ended, Kai started and Shiro's helper finished, all under the pointer.
        let next = AgentRoster(sessions: [
            ["session_id": "s0", "name": "Kai", "running": 3, "started_at": "2026-12-25T07:00:00Z"],
            ["session_id": "s2", "name": "Shiro", "running": 2, "started_at": "2026-12-25T09:00:00Z", "name_note": "fresh"],
            ["session_id": "s1", "name": "Kaze", "started_at": "2026-12-25T08:00:00Z"],
        ], runs: [], live: [])
        let held = next.held(as: shown)
        #expect(held.running.map { $0["session_id"].text } == ["s1", "s2", "s0"], "nothing shown moves; the new one joins at the end")
        #expect(held.running[1]["name_note"].string == "fresh", "a row still listed takes its new state in place")
        #expect(held.recent.isEmpty, "an ended row stays where it stood until the hold lets go")
        #expect(held.helpers(of: ["session_id": "s2"]).map { $0["id"].text } == ["r1"])
        #expect(next.running.map { $0["session_id"].text } == ["s0", "s2"], "let go, the list is current")
    }

    @Test func theStopQuestionSaysWhatTheAgentIsWorkingOn() {
        let model = TodayModel()
        model.askToStop(session: "s1", name: "Kai", doing: "Fixing the login redirect")
        #expect(model.shell.stopping?.message.contains("Kai is working on: Fixing the login redirect") == true)
        model.askToStop(helper: "r1", name: "builder-1 on Login", doing: "Fix the login redirect")
        #expect(model.shell.stopping?.message.contains("working on: Fix the login redirect") == true)
        model.askToStop(session: "s2", name: "Moss")
        #expect(model.shell.stopping?.message.contains("working on") == false)
    }

    @Test func stoppingAsksFirstAndSaysWhatIsLost() {
        let model = TodayModel()
        model.askToStop(session: "s1", name: "Kai")
        let request = model.shell.stopping
        #expect(request?.title == "Stop Kai?")
        #expect(request?.message.contains("Touch ID") == true)
        #expect(request?.act.operation == .sessionStop)
        model.askToStop(helper: "r1", name: "builder-1")
        #expect(model.shell.stopping?.act == .stop(helper: "r1", name: "builder-1"))
    }
}
