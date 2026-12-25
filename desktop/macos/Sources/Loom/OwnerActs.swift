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

/// The reads the restored pages take, by loom's operation and arguments.
extension PageRead {
    static let digest = PageRead(.digestGet)
    static let roadmap = PageRead(.roadmapGet)
    static let planned = PageRead(.plannedGet)
    static let health = PageRead(.healthGet)
    static let freeable = PageRead(.cleanPreview)
    static let idle = PageRead(.idleList)

    static func livePlan(_ item: String) -> PageRead { PageRead(.workPlanLive, ["id": .string(item)]) }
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
}
