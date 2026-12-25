import Foundation
import Testing
@testable import Loom

/// The owner's acts and reads the pages offer, held to loom's contract, and the words the pages say about them.
@MainActor @Suite struct OwnerActsTests {
    /// loom's page arguments, one example per operation, which its own tests check against the core.
    private static let contract: JSON = {
        let url = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appending(path: "loom/fixtures/contract/page-args.json")
        return try! JSONDecoder().decode(JSON.self, from: Data(contentsOf: url))
    }()

    private static let acts: [OwnerAct] = [
        .away(.evening), .back,
        .comment(on: "ITEM-7", "QA passed", mirror: true),
        .handoff("ITEM-7", "Next: QA"),
        .linkPR("https://github.com/acme/app/pull/7", to: "ITEM-7"),
        .dismissPR("https://github.com/acme/app/pull/8", from: "ITEM-7"),
        .rename(session: "6f1c2d3e", to: "Builder"),
        .release(claim: "pr", "https://github.com/acme/app/pull/7"),
        .release(area: "app", glob: "src/billing/**"),
        .putOnNow("ITEM-7", short: "Billing"),
        .planSeen(upTo: 4200),
        .plan(issue: "acme/app#12", for: .later),
        .park(["acme/app#13"]),
        .rest(session: "6f1c2d3e", name: "Kai"), .wake(session: "6f1c2d3e", name: "Kai"),
        .stop(session: "6f1c2d3e", name: "Kai"), .stop(helper: "01RUN", name: "builder-1"),
        .resume(helper: "01RUN", name: "builder-1"),
        .give("ITEM-7", short: "Billing", to: "6f1c2d3e", name: "Kai", note: ""),
        .startBuilder("ITEM-7", short: "Billing"),
        .cancel(["ITEM-7", "ITEM-8"], why: "stale"), .block(["ITEM-7"], why: "waits on the bank"), .unblock("ITEM-7"),
        .snooze(["ITEM-7"], until: Date(timeIntervalSince1970: 1_800_000_000)),
        .plan(["ITEM-7"], for: .later),
        .markDone("ITEM-7", short: "Billing"),
        .archive(["shared:01JAAAAAAAAAAAAAAAAAAAAAAA"]),
        .newItem(LocalDraft(title: "Faster sign-in", body: "Why", repo: "app", kind: "bug", lane: .now, priority: "high")),
        .qaCheck("ITEM-7", QACheck(passed: true, revision: "3f2a1c9e", environment: "qa", checks: "signed in", result: "works",
                                   links: "https://example.com", notes: "Safari"))!,
        .freeSpace(["go build cache", "pnpm store"]),
        .stopIdle([8570]),
        .capacity(builders: 3, was: 2, heavy: 1, wasHeavy: 2, why: "short on memory"),
    ]

    private static let reads: [PageRead] = [
        .digest, .roadmap, .planned, .health, .freeable, .idle, .livePlan("ITEM-7"), .planReport("ITEM-7"), .decisions("answered"),
        .doneCheck("ITEM-7"), .why("ITEM-7"),
    ]

    /// The kind of a JSON value, as loom's contract types it.
    private static func kind(_ value: JSON) -> String {
        switch value {
        case .null: "null"
        case .bool: "bool"
        case .number: "number"
        case .string: "string"
        case .array: "array"
        case .object: "object"
        }
    }

    /// Each act and read names a page operation, and sends only fields its contract example has, of the same kind.
    @Test func eachCallFitsLoomsContract() {
        let calls = Self.acts.map { ($0.operation, $0.args) } + Self.reads.map { ($0.operation, $0.args) }
        for (operation, args) in calls {
            let example = Self.contract[operation.rawValue]
            #expect(!example.isNull, "\(operation) is a page operation")
            for (key, value) in args.object {
                #expect(!example[key].isNull, "\(operation) takes \(key)")
                #expect(Self.kind(example[key]) == Self.kind(value), "\(operation).\(key) is a \(Self.kind(example[key]))")
            }
        }
    }

    @Test func eachActSendsWhatItSays() {
        #expect(OwnerAct.away(.twoHours).args == ["away_for": "2h"])
        #expect(OwnerAct.back.args == [:], "no span: he is back")
        #expect(OwnerAct.comment(on: "ITEM-7", "hi", mirror: false).args == ["id": "ITEM-7", "body_md": "hi", "mirror": false])
        #expect(OwnerAct.comment(on: "ITEM-7", "hi", mirror: true).args["mirror"] == true)
        #expect(OwnerAct.handoff("ITEM-7", "Next").args == ["id": "ITEM-7", "body_md": "Next"])
        #expect(OwnerAct.linkPR("u", to: "ITEM-7").operation == .workPrLink)
        #expect(OwnerAct.dismissPR("u", from: "ITEM-7").operation == .workPrDismiss)
        #expect(OwnerAct.rename(session: "s1", to: "Builder").args == ["id": "s1", "name": "Builder"])
        #expect(OwnerAct.release(claim: "work", "ITEM-7").args == ["kind": "work", "target": "ITEM-7"])
        #expect(OwnerAct.release(area: "app", glob: nil).args == ["repo": "app"], "the whole repo sends no pattern")
        #expect(OwnerAct.putOnNow("ITEM-7", short: "Billing").args == ["id": "ITEM-7"])
        #expect(OwnerAct.planSeen(upTo: 42).args == ["seq": 42])
        #expect(OwnerAct.plan(issue: "acme/app#12", for: .next).args == ["issue": "acme/app#12", "horizon": "next"])
        #expect(OwnerAct.park([]).args == ["refs": []], "none named parks every stale one")
        #expect(PageRead.decisions("dropped").args == ["state": "dropped", "limit": 30])
        #expect(OwnerAct.freeSpace(["pnpm store"]).args == ["only": ["pnpm store"]], "only what the preview listed")
        #expect(OwnerAct.stopIdle([8570]).args == ["pids": [8570]])
        #expect(OwnerAct.capacity(builders: 0, was: 3, heavy: 2, wasHeavy: 2, why: "").args == ["clear_builders": true],
                "following the machine drops the ceiling and sends nothing unchanged")
        #expect(OwnerAct.capacity(builders: 4, was: nil, heavy: 1, wasHeavy: 2, why: "busy").args == ["builders": 4, "heavy": 1, "why": "busy"])
    }

    @Test func presenceSaysUntilWhenByThisMacsClock() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try #require(TimeZone(identifier: "Asia/Kolkata"))
        calendar.locale = Locale(identifier: "en_GB")
        let now = try Date("2026-12-19T10:00:00+05:30", strategy: .iso8601)
        let tonight = Presence(["away": true, "away_until": "2026-12-19T12:30:00Z"])
        #expect(tonight.words(now: now, calendar: calendar) == "Away until 18:00")
        let later = Presence(["away": true, "away_until": "2026-12-20T03:30:00Z"])
        #expect(later.words(now: now, calendar: calendar) == "Away until 20 Dec, 09:00")
        #expect(Presence(["away": true]).words(now: now) == "Away", "away by his silence names no time")
        #expect(!Presence(["away": false]).away && !Presence(nil).away)
    }

    @Test func throttleSaysWhenItEndsAndSpeaksToTheOwner() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try #require(TimeZone(identifier: "UTC"))
        let now = try Date("2026-12-16T12:00:00Z", strategy: .iso8601)
        let on: JSON = ["line": "Agents merge their own ready PRs without asking you.", "until": "2026-12-17T12:00:00Z"]
        #expect(ThrottleWords.line(on, now: now, calendar: calendar)?.hasPrefix("Full throttle until ") == true)
        #expect(ThrottleWords.line(["line": "x"]) == "Full throttle is on. x")
        #expect(ThrottleWords.line([:]) == nil)
    }

    @Test func theDigestListsItsSectionsInOrderAndNeverAnAskTodayShows() {
        let digest: JSON = [
            "reached_prod": [["id": "ITEM-1", "title": "Invoices", "note": "REL-4: prod checks not recorded yet (`loom release verify REL-4`)",
                              "owner_note": "REL-4: prod checks not recorded yet"]],
            "verified_waiting": [],
            "blocked": [["id": "ITEM-2", "title": "Export", "note": "waits on ana"]],
            "aging_decisions": [["id": "D-1", "title": "Keep columns?"], ["id": "D-2", "title": "Rename?"]],
            "stale_owned": [["id": "ITEM-3", "title": "Old idea"]],
        ]
        let sections = DigestSections.make(digest, shownAsks: ["D-1"])
        #expect(sections.map(\.title) == ["Reached prod today", "Blocked", "Asks waiting over a day", "Yours, untouched for a week"])
        #expect(sections[2].lines.map(\.["id"].text) == ["D-2"] && sections[2].isAsks)
        #expect(DigestSections.note(sections[0].lines[0]) == "REL-4: prod checks not recorded yet", "the owner's words, no command")
        #expect(DigestSections.note(sections[1].lines[0]) == "waits on ana")
        #expect(DigestSections.make(nil, shownAsks: []).isEmpty)
    }

    /// A gate's drop lets it through, so its menu item says so and carries the mark where loom asks for Touch ID.
    @Test func droppingAGateSaysItLetsItThrough() {
        let release = Ask(card: ["id": "D-1", "kind": "approval", "gate_for": "release", "needs_proof": ["approve": true, "drop": true]])
        #expect(release.dropTitle == "Let the Release Through Without Approval" && release.dropSymbol == "touchid")
        let merge = Ask(card: ["id": "D-2", "kind": "approval", "gate_for": "merge", "needs_proof": ["approve": false, "drop": false]])
        #expect(merge.dropTitle == "Let the Merge Through Without Approval" && merge.dropSymbol == nil)
        let plain = Ask(card: ["id": "D-3", "kind": "decision", "needs_proof": ["approve": false, "drop": false]])
        #expect(plain.dropTitle == "Drop This Ask" && plain.dropDone == "Ask dropped")
        let plan = Ask(card: ["id": "D-4", "kind": "approval", "needs_proof": ["approve": true, "drop": false]])
        #expect(plan.needsProof && plan.dropSymbol == nil, "approving a plan asks; dropping it never does")
    }

    @Test func holdsAndMirrorsReadAsTheOwnerSaysThem() {
        #expect(SessionHolds.claimTitle(["kind": "pr", "target": "https://github.com/acme/app/pull/7"]) == "Pull request #7")
        #expect(SessionHolds.claimTitle(["kind": "work", "target": "ITEM-7"], named: { _ in "Billing" }) == "Billing")
        #expect(SessionHolds.areaTitle(["repo": "acme-app", "glob": "src/**"]) == "acme-app · src/**")
        #expect(SessionHolds.releaseArea(["repo": "acme-app", "glob": .null]).args == ["repo": "acme-app"])
        #expect(SessionHolds.releaseClaim(["kind": "branch", "target": "item-7"]).args == ["kind": "branch", "target": "item-7"])
        #expect(SessionHolds(["claims": [["kind": "pr"]], "areas": []]).isEmpty == false)
        #expect(MirrorTarget.words("https://github.com/acme/app/pull/418") == "PR #418")
        #expect(MirrorTarget.words("acme/app#12") == "acme/app#12")
    }

    @Test func aLivePlanSaysWhatShippedAndEachPhasesCheckpoints() {
        let plan: JSON = [
            "items": [["stage": "in_prod"], ["stage": "building"], ["stage": "qa_verified"]],
            "slip": 2.4,
            "phases": [["title": "First reminder", "exit": "One reaches QA", "checkpoints": [["core", true], ["mail", false]]],
                       ["title": "Rollout", "exit": "All tenants", "checkpoints": [["all", true]]]],
        ]
        let summary = PlanSummary(plan)
        #expect(summary.headline == "2 of 3 items shipped or verified, 2 working days later than approved")
        #expect(summary.phases.map(\.progress) == ["1 of 2", "1 of 1"])
        #expect(summary.phases.map(\.isDone) == [false, true])
    }

    /// Earlier answers show loom's own words for who answered, from the decision row loom's contract sends.
    @Test func anEarlierAnswerShowsLoomsWords() throws {
        let url = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appending(path: "loom/fixtures/contract/decision-row.json")
        let row = try JSONDecoder().decode(JSON.self, from: Data(contentsOf: url))
        #expect(row["answered_words"].text == "Kaze answered under your grant “Merge”")
    }

    /// Planning an issue takes it off the list as soon as loom took it, so a second click can't plan it twice.
    @Test func planForTakesTheIssueOffTheListAtOnce() async {
        let loom = StandInLoom(issues: ["acme/app#12", "acme/app#13"])
        let model = TodayModel(client: loom)
        let list = PageData(PageRead.planned, answered: model)
        await list.load(model)
        #expect(list.value?["issues"].array.count == 2)
        #expect(await list.perform(.plan(issue: "acme/app#12", for: .next), model))
        #expect(list.value?["issues"].array.map(\.["ref"].text) == ["acme/app#13"])
        #expect(model.notice == "acme/app#12 planned for Next")
        #expect(await list.perform(.park(["acme/app#13"]), model))
        #expect(list.value?["issues"].array.isEmpty == true)
    }

    /// Mark Seen empties the plan changes at once.
    @Test func markSeenClearsThePlanChangesAtOnce() async {
        let loom = StandInLoom(issues: [])
        let model = TodayModel(client: loom)
        let roadmap = PageData(PageRead.roadmap, answered: model)
        await roadmap.load(model)
        #expect(roadmap.value?["changes"].array.count == 1)
        #expect(await roadmap.perform(.planSeen(upTo: 7), model))
        #expect(roadmap.value?["changes"].array.isEmpty == true)
    }

    @Test func planChangesReadAsWhatMoved() {
        let planned: JSON = ["type": "work.planned", "work_id": "ITEM-3", "data": ["to": "later"]]
        #expect(PlanChange.words(planned) == "ITEM-3 planned for Later")
        #expect(PlanChange.words(["type": "decision.asked", "work_id": "ITEM-9"]) == "A plan proposed for ITEM-9")
    }
}
