import Foundation

/// One of the owner's acts a page offers besides answering asks: loom's operation, its arguments and what the window
/// says once loom took it. Each is built here, so one test holds every one to loom's contract.
nonisolated struct OwnerAct: Equatable, Sendable {
    let operation: LoomOp
    let args: JSON
    let done: String
}

/// How long the owner says he is away: loom's own spans.
nonisolated enum AwaySpan: String, CaseIterable, Identifiable, Sendable {
    case twoHours = "2h", evening = "12h", day = "1d", threeDays = "3d"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .twoHours: "For 2 Hours"
        case .evening: "For 12 Hours"
        case .day: "For a Day"
        case .threeDays: "For 3 Days"
        }
    }
}

@MainActor extension OwnerAct {
    /// Sessions ask the supervisor first until the span ends.
    static func away(_ span: AwaySpan) -> OwnerAct {
        OwnerAct(operation: .presenceSet, args: ["away_for": .string(span.rawValue)], done: "Away \(span.title.lowercased())")
    }

    static let back = OwnerAct(operation: .presenceSet, args: [:], done: "Welcome back")

    /// A comment on a local item; `mirror` also posts it on the item's linked issue or PR.
    static func comment(on item: String, _ text: String, mirror: Bool) -> OwnerAct {
        OwnerAct(operation: .workComment, args: ["id": .string(item), "body_md": .string(text), "mirror": .bool(mirror)],
                 done: mirror ? "Comment added, and posting on GitHub" : "Comment added")
    }

    static func handoff(_ item: String, _ text: String) -> OwnerAct {
        OwnerAct(operation: .workHandoffSet, args: ["id": .string(item), "body_md": .string(text)], done: "Handoff note saved")
    }

    static func linkPR(_ url: String, to item: String) -> OwnerAct {
        OwnerAct(operation: .workPrLink, args: ["id": .string(item), "pr": .string(url)], done: "Pull request linked")
    }

    static func dismissPR(_ url: String, from item: String) -> OwnerAct {
        OwnerAct(operation: .workPrDismiss, args: ["id": .string(item), "pr": .string(url)], done: "Suggestion dismissed")
    }

    static func rename(session id: String, to name: String) -> OwnerAct {
        OwnerAct(operation: .sessionName, args: ["id": .string(id), "name": .string(name)], done: "Renamed to \(name)")
    }

    /// Frees a session's claim on a PR, an item or a branch (`kind` pr, work or branch).
    static func release(claim kind: String, _ target: String) -> OwnerAct {
        OwnerAct(operation: .claimRelease, args: ["kind": .string(kind), "target": .string(target)], done: "Claim released")
    }

    /// Frees a session's area in a repo: one path pattern, or the whole repo.
    static func release(area repo: String, glob: String?) -> OwnerAct {
        OwnerAct(operation: .areaRelease, args: JSON.args(["repo": .string(repo), "glob": glob.map(JSON.string)]),
                 done: "Area released")
    }

    /// The item and its parts still waiting go on Now.
    static func putOnNow(_ item: String, short: String) -> OwnerAct {
        OwnerAct(operation: .roadmapPromote, args: ["id": .string(item)], done: "“\(short)” and its parts are on Now")
    }

    /// Every plan change up to `seq` counts as seen.
    static func planSeen(upTo seq: Int) -> OwnerAct {
        OwnerAct(operation: .roadmapSeen, args: ["seq": .number(Double(seq))], done: "Plan changes marked seen")
    }

    /// A new item for a GitHub issue, planned for `lane`; loom writes back to the issue as it moves.
    static func plan(issue ref: String, for lane: Lane) -> OwnerAct {
        OwnerAct(operation: .plannedIssue, args: ["issue": .string(ref), "horizon": .string(lane.rawValue)],
                 done: "\(ref) planned for \(lane.title)")
    }

    /// Removes the items a clean preview listed, by their `what`, and nothing else.
    static func freeSpace(_ items: [String]) -> OwnerAct {
        OwnerAct(operation: .cleanApply, args: ["only": .array(items.map(JSON.string))], done: "Space freed")
    }

    /// Stops these of loom's own leftover processes, each with what runs under it.
    static func stopIdle(_ pids: [Int]) -> OwnerAct {
        OwnerAct(operation: .idleStop, args: ["pids": .array(pids.map { .number(Double($0)) })],
                 done: pids.count == 1 ? "Process stopped" : "Processes stopped")
    }

    /// Builders at once (0: no ceiling, they follow the machine) and heavy runs at once; only what changed is sent.
    static func capacity(builders: Int, was: Int?, heavy: Int, wasHeavy: Int?, why: String) -> OwnerAct {
        OwnerAct(operation: .capacitySet, args: JSON.args([
            "builders": builders == 0 || builders == was ? nil : .number(Double(builders)),
            "clear_builders": builders == 0 && was != nil ? .bool(true) : nil,
            "heavy": heavy == wasHeavy ? nil : .number(Double(heavy)),
            "why": Optional(why).json,
        ]), done: "Capacity set")
    }

    /// Parks issues until they change on GitHub; none named parks every stale one.
    static func park(_ refs: [String]) -> OwnerAct {
        OwnerAct(operation: .plannedPark, args: ["refs": .array(refs.map(JSON.string))],
                 done: refs.count == 1 ? "\(refs[0]) parked" : "Stale issues parked")
    }
}

/// The owner's levers on agents and items: each sends one of loom's operations; bulk ones take many items at once.
@MainActor extension OwnerAct {
    static func rest(session id: String, name: String) -> OwnerAct {
        OwnerAct(operation: .sessionRest, args: ["id": .string(id)], done: "\(name) is resting")
    }

    static func wake(session id: String, name: String) -> OwnerAct {
        OwnerAct(operation: .sessionWake, args: ["id": .string(id)], done: "\(name) is awake")
    }

    /// Ends a session's process; loom asks for the owner's proof first.
    static func stop(session id: String, name: String) -> OwnerAct {
        OwnerAct(operation: .sessionStop, args: ["id": .string(id)], done: "\(name) stopped")
    }

    /// Ends a helper run; loom asks for the owner's proof first.
    static func stop(helper run: String, name: String) -> OwnerAct {
        OwnerAct(operation: .runStop, args: ["id": .string(run)], done: "\(name) stopped")
    }

    /// Asks the session a helper ran in to start it again from where it ended.
    static func resume(helper run: String, name: String) -> OwnerAct {
        OwnerAct(operation: .runResume, args: ["id": .string(run)], done: "Asked its session to resume \(name)")
    }

    /// Hands an item to a live session, with what to do first.
    /// Hands an item to the session with id `session`; its id, since two sessions can share a name.
    static func give(_ item: String, short: String, to session: String, name: String, note: String) -> OwnerAct {
        let text = note.trimmed.isEmpty ? "Please take \(short) (\(item)) from here." : note.trimmed
        return OwnerAct(operation: .roomPost, args: ["to": .string(session), "kind": "handoff", "work": .string(item), "text": .string(text)],
                        done: "Gave “\(short)” to \(name)")
    }

    static func startBuilder(_ item: String, short: String) -> OwnerAct {
        OwnerAct(operation: .workStart, args: ["id": .string(item)], done: "A builder is starting on “\(short)”")
    }

    static func cancel(_ items: [String], why: String) -> OwnerAct {
        OwnerAct(operation: .workCancel, args: ["ids": .array(items.map(JSON.string)), "reason": .string(why.trimmed)], done: "Cancelled")
    }

    static func block(_ items: [String], why: String) -> OwnerAct {
        OwnerAct(operation: .workBlock, args: ["ids": .array(items.map(JSON.string)), "reason": .string(why.trimmed)], done: "Blocked")
    }

    static func unblock(_ item: String) -> OwnerAct {
        OwnerAct(operation: .workUnblock, args: ["id": .string(item)], done: "Unblocked")
    }

    /// Out of Today and the Stale list until the morning of `day`, by this Mac's calendar.
    static func snooze(_ items: [String], until day: Date, calendar: Calendar = .current) -> OwnerAct {
        OwnerAct(operation: .workSnooze, args: ["ids": .array(items.map(JSON.string)), "until": .string(SnoozeDay.wire(day, calendar: calendar))],
                 done: "Snoozed")
    }

    static func plan(_ items: [String], for lane: Lane) -> OwnerAct {
        OwnerAct(operation: .workHorizon, args: ["ids": .array(items.map(JSON.string)), "horizon": .string(lane.rawValue)],
                 done: "Planned for \(lane.title)")
    }

    /// Archives the picked shared items on the hub, each in turn; the answer says which the hub refused.
    static func archive(_ items: [String]) -> OwnerAct {
        OwnerAct(operation: .sharedArchiveMany, args: ["ids": .array(items.map(JSON.string)), "archived": true], done: "Archived")
    }

    static func markDone(_ item: String, short: String) -> OwnerAct {
        OwnerAct(operation: .workDone, args: ["id": .string(item)], done: "“\(short)” is done")
    }

    /// A local item for agents.
    static func newItem(_ draft: LocalDraft) -> OwnerAct {
        OwnerAct(operation: .workNew, args: JSON.args([
            "title": .string(draft.title.trimmed), "body_md": Optional(draft.body).json, "repo": draft.repo.json,
            "type": .string(draft.kind), "horizon": .string(draft.lane.rawValue), "priority": .string(draft.priority),
        ]), done: "Created “\(draft.title.trimmed)”")
    }

    /// The owner's own QA check of an item, recorded as loom's QA-verified evidence.
    /// The owner's QA check; nil until he has picked Passed or Failed.
    static func qaCheck(_ item: String, _ check: QACheck) -> OwnerAct? {
        guard let passed = check.passed else { return nil }
        return OwnerAct(operation: .evidenceQa, args: JSON.args([
            "id": .string(item), "ok": .bool(passed), "revision": Optional(check.revision).json,
            "environment": .string(check.environment.trimmed), "checks": .string(check.checks.trimmed),
            "result": .string(check.result.trimmed), "links": Optional(check.links).json, "notes": Optional(check.notes).json,
        ]), done: passed ? "QA check recorded: passed, so the item is Done" : "QA check recorded: failed")
    }
}

/// A new local item as the sheet fills it in.
struct LocalDraft: Equatable {
    var title = ""
    var body = ""
    var repo: String?
    var kind = "feature"
    var lane = Lane.next
    var priority = "medium"

    static let kinds = ["feature", "bug", "chore", "test", "docs", "ops"]
    static let priorities = ["urgent", "high", "medium", "low"]
}

/// The owner's QA check, as the form fills it in: the fields of loom's verification template.
nonisolated struct QACheck: Equatable, Sendable {
    /// Passed or Failed; nothing until the owner picks, since Passed marks the item Done.
    var passed: Bool?
    var revision = ""
    var environment = ""
    var checks = ""
    var result = ""
    var links = ""
    var notes = ""

    /// What the form still needs before it can be recorded, in words; nil when it is complete.
    var missing: String? {
        let blank = { (text: String) in text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if passed == nil { return "Pick Passed or Failed" }
        if blank(environment) { return "Say where you checked it" }
        if blank(checks) { return "Say what you checked" }
        if blank(result) { return "Say what you saw" }
        return nil
    }
}

/// The day a snooze lasts until, as loom takes it.
nonisolated enum SnoozeDay {
    static func wire(_ day: Date, calendar: Calendar) -> String {
        let parts = calendar.dateComponents([.year, .month, .day], from: day)
        return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
    }

    /// The choices the snooze menu offers: tomorrow, next Monday, in a week, in a month.
    static func choices(from now: Date, calendar: Calendar) -> [(title: String, day: Date)] {
        let start = calendar.startOfDay(for: now)
        let day = { (days: Int) in calendar.date(byAdding: .day, value: days, to: start) ?? start }
        let monday = calendar.nextDate(after: start, matching: DateComponents(weekday: 2), matchingPolicy: .nextTime) ?? day(7)
        return [("Tomorrow", day(1)), ("Next Monday", monday), ("In a Week", day(7)),
                ("In a Month", calendar.date(byAdding: .month, value: 1, to: start) ?? day(30))]
    }
}

/// The reads the restored pages take, by loom's operation and arguments.
extension PageRead {
    static let digest = PageRead(.digestGet)
    static let roadmap = PageRead(.roadmapGet)
    static let planned = PageRead(.plannedGet)
    static let health = PageRead(.healthGet)
    static let freeable = PageRead(.cleanPreview)
    static let idle = PageRead(.idleList)

    static func livePlan(_ item: String) -> PageRead { PageRead(.workPlanLive, ["id": .string(item)]) }
    static func doneCheck(_ item: String) -> PageRead { PageRead(.workDoneCheck, ["id": .string(item)]) }
    static func why(_ item: String) -> PageRead { PageRead(.workWhy, ["id": .string(item)]) }
    static func planReport(_ item: String) -> PageRead { PageRead(.workPlanReport, ["id": .string(item)]) }

    /// How many earlier answers the history reads.
    static let answersShown = 30

    /// The latest asks in one state (answered, done, dropped), latest first.
    static func decisions(_ state: String, limit: Int = answersShown) -> PageRead {
        PageRead(.decisionList, ["state": .string(state), "limit": .number(Double(limit))])
    }
}

extension PageData {
    /// Runs one of the owner's acts from the page that shows its result; true once loom took it and the page read
    /// itself again.
    @discardableResult
    func perform(_ act: OwnerAct, _ model: TodayModel) async -> Bool {
        await self.act(model, act.operation, act.args, done: act.done)
    }
}

extension TodayModel {
    /// Runs one of the owner's acts; true once loom took it.
    @discardableResult
    func perform(_ act: OwnerAct) async -> Bool {
        await self.act(act.operation, act.args, done: act.done)
    }

    /// Runs an act on many items; the window says how many changed and which loom refused. True once loom took it.
    @discardableResult
    func performBulk(_ act: OwnerAct) async -> Bool {
        guard let answer: JSON = await run(act.operation, act.args, on: nil) else { return false }
        notice = BulkWords.line(answer, done: act.done)
        return true
    }

    /// Runs an act and hands back loom's answer, for one whose answer says more than done (a tab that didn't open).
    func answer(_ act: OwnerAct) async -> JSON? {
        let answer: JSON? = await run(act.operation, act.args, on: act.args["id"].string)
        if answer != nil { notice = act.done }
        return answer
    }
}
