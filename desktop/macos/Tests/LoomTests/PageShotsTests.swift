import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Pictures of the restored pages, drawn off screen from stand-in answers, for the owner's review of the design.
/// Runs only when `LOOM_SHOTS` names the folder to write them to.
@MainActor @Suite(.enabled(if: ProcessInfo.processInfo.environment["LOOM_SHOTS"] != nil))
struct PageShotsTests {
    private let folder = URL(filePath: ProcessInfo.processInfo.environment["LOOM_SHOTS"] ?? NSTemporaryDirectory())
    static let now = Date()

    static func iso(_ minutesAgo: Double) -> JSON {
        .string(now.addingTimeInterval(-minutesAgo * 60).formatted(.iso8601))
    }

    static func decode<T: Decodable>(_ json: JSON) throws -> T {
        try JSONDecoder().decode(T.self, from: JSONEncoder().encode(json))
    }

    /// An answer as a page's read would get it from loom.
    static func answer(_ model: TodayModel, _ read: PageRead, _ value: JSON) {
        model.answers[["operation": .string(read.operation.rawValue), "args": read.args]] = value
    }

    /// Draws a view in a window that is never put on screen, after SwiftUI has settled, and writes it as a PNG.
    private func shoot(_ view: some View, _ name: String, width: CGFloat, height: CGFloat, dark: Bool = false) throws {
        let host = NSHostingView(rootView: view.frame(width: width, height: height, alignment: .topLeading).background(Ink.window))
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: width, height: height), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.6))
        host.layoutSubtreeIfNeeded()
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let png = try #require(bitmap.representation(using: .png, properties: [:]))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try png.write(to: folder.appending(path: "\(name).png"))
        window.contentView = nil
    }

    /// One line of each digest section in loom's own words (loom/fixtures/contract/digest-words.json, which loom's
    /// digest test writes), at an id and an age of the picture's.
    static func digestLine(_ section: String, _ id: String, minutesAgo: Double) throws -> JSON {
        let url = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appending(path: "loom/fixtures/contract/digest-words.json")
        let words = try JSONDecoder().decode(JSON.self, from: Data(contentsOf: url))[section].object
        return .object(words.merging(["id": .string(id), "at": iso(minutesAgo)]) { _, picture in picture })
    }

    static func card(_ id: String, _ title: String, stage: String, horizon: String, parent: String? = nil, short: String? = nil) -> JSON {
        JSON.args([
            "id": .string(id), "title": .string(title), "stage": .string(stage), "horizon": .string(horizon),
            "repo": "acme-app", "type": "feature", "priority": "normal", "risk": "low", "state": "active",
            "created_at": iso(9000), "created_by": "agent:main", "stage_since": iso(600), "state_since": iso(600),
            "accountable_id": "owner", "areas": [], "blocked": false, "blocked_reasons": [], "overridden": false,
            "parent_id": parent.map(JSON.string), "short": short.map(JSON.string),
        ])
    }

    static func model(client: (any LoomCalls)? = nil) throws -> TodayModel {
        let model = TodayModel(client: client)
        model.agents = try decode([
            card("ITEM-130", "Certificate expiry alerts", stage: "building", horizon: "now", short: "Expiry alerts"),
            card("ITEM-131", "Expiry email 14 days ahead", stage: "in_review", horizon: "now", parent: "ITEM-130", short: "Expiry email"),
            card("ITEM-132", "Expiry banner in the dashboard", stage: "planned", horizon: "next", parent: "ITEM-130", short: "Expiry banner"),
            card("ITEM-140", "Invoice export to CSV", stage: "planned", horizon: "later", short: "Invoice export"),
        ])
        return model
    }

    /// Today with one release to approve, the throttle on, and one line in each digest section.
    static func todayModel(client: (any LoomCalls)? = nil) throws -> TodayModel {
        let model = try Self.model(client: client)
        model.snapshot = try Self.decode([
            "date": "2026-12-24", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "owner", "name": "Sam"],
            "throttle": ["line": "Agents merge their own ready PRs and deploy to QA in your repos without asking you. Prod, money, secrets, deletes, access and failing checks still wait for you.",
                         "until": .string(Self.now.addingTimeInterval(6 * 3600).formatted(.iso8601))],
            "presence": ["away": true, "away_until": .string(Self.now.addingTimeInterval(3 * 3600).formatted(.iso8601))],
            "decided_for_you": [try Self.digestLine("decided_for_you", "D-88", minutesAgo: 90)],
            "cards": [[
                "id": "D-91", "kind": "approval", "gate_for": "release", "what": "Release acme-app 2.14 to prod",
                "headline": "Release acme-app 2.14 to prod", "ask": "Approve the release of acme-app 2.14: expiry email and the invoice fix.",
                "options": ["Approve", "Reject"], "session_name": "Builder", "opened_at": Self.iso(40),
                "work": ["id": "ITEM-131", "title": "Expiry email 14 days ahead"],
                "needs_proof": ["approve": true, "drop": true],
            ]],
        ])
        Self.answer(model, .digest, [
            "reached_prod": [try Self.digestLine("reached_prod", "ITEM-120", minutesAgo: 200)],
            "verified_waiting": [try Self.digestLine("verified_waiting", "ITEM-131", minutesAgo: 300)],
            "blocked": [try Self.digestLine("blocked", "ITEM-125", minutesAgo: 2000)],
            "aging_decisions": [try Self.digestLine("aging_decisions", "D-77", minutesAgo: 3000)],
            "stale_owned": [try Self.digestLine("stale_owned", "ITEM-99", minutesAgo: 13000)],
            "decided_for_you": [],
        ])
        return model
    }

    @Test func today() throws {
        let model = try Self.todayModel()
        try shoot(TodayView(model: model), "850-today", width: 1240, height: 980)
        try shoot(TodayView(model: model), "850-today-dark", width: 1240, height: 980, dark: true)
    }

    @Test func itemPanel() throws {
        let model = try Self.model()
        let detail: AgentDetail = try Self.decode([
            "detail": [
                "work": ["id": "ITEM-130", "title": "Certificate expiry alerts", "stage": "building", "repo": "acme-app", "horizon": "now",
                         "body_md": "Owners hear about a certificate before it expires, by email and in the dashboard."],
                "prs": [], "evidence": [],
                "comments": [["id": "C-3", "actor_id": "ana", "body_md": "QA on the example tenant passed; the email lands in the right inbox.", "created_at": Self.iso(95)],
                             ["id": "C-4", "actor_id": "owner", "body_md": "Thanks. Ship it with the next release.", "created_at": Self.iso(30)]],
                "children": [["id": "ITEM-131", "title": "Expiry email 14 days ahead", "stage": "in_review"],
                             ["id": "ITEM-132", "title": "Expiry banner in the dashboard", "stage": "planned"]],
                "proposed_prs": [["url": "https://github.com/acme/acme-app/pull/418", "repo": "acme-app", "number": 418, "author": "ana",
                                  "title": "Show the expiry date on the certificate list"]],
            ],
            "short": "Expiry alerts", "timeline": [],
            "handoff": ["body_md": "Email part is in review on #412. Next: the dashboard banner, then QA on the example tenant.",
                        "updated_at": Self.iso(120), "updated_by": "agent:main"],
            "mirror_to": "https://github.com/acme/acme-app/pull/412",
        ])
        Self.answer(model, .livePlan("ITEM-130"), [
            "decision_id": "D-60", "outcome": "Owners hear before a certificate expires", "ask": "",
            "items": [["key": "a", "title": "Email", "kind": "feature", "stage": "in_review"],
                      ["key": "b", "title": "Banner", "kind": "feature", "stage": "planned"]],
            "phases": [["key": "p1", "title": "Email reaches QA", "exit": "One owner gets the email on QA", "checkpoints": [["core", true], ["mail", false]]],
                       ["key": "p2", "title": "Banner and rollout", "exit": "Every tenant sees it", "checkpoints": [["banner", false]]]],
            "report": "", "slip": 1.0, "item_slips": [],
        ])
        let item = BoardItem(detail: detail)
        let overview = ScrollView {
            ItemOverview(model: model, item: item, card: nil, detail: detail, links: [], open: { _ in }).padding(20)
        }
        try shoot(overview, "850-item-overview", width: 480, height: 1000)
        try shoot(ItemThread(model: model, item: item, card: nil, detail: detail).padding(20), "850-item-thread", width: 480, height: 640)
    }

    @Test func agentPage() throws {
        let model = try Self.model()
        let session: AgentBoard.LiveSession = try Self.decode([
            "id": "6f1c2d3e", "name": "Builder", "state": "working", "minutes": 42, "line": "Writing the expiry email",
            "work": ["id": "ITEM-131", "title": "Expiry email 14 days ahead", "short": "Expiry email", "stage": "in_review"],
        ])
        model.liveSessions = [session]
        Self.answer(model, PageRead(.sessionGet, AgentPage.args("6f1c2d3e")), [
            "session": ["id": "6f1c2d3e", "name": "Builder"], "messages": [],
            "claims": [["kind": "pr", "target": "https://github.com/acme/acme-app/pull/412", "session_id": "6f1c2d3e", "how": "explicit", "claimed_at": Self.iso(180)],
                       ["kind": "work", "target": "ITEM-131", "session_id": "6f1c2d3e", "how": "explicit", "claimed_at": Self.iso(200)]],
            "areas": [["repo": "acme-app", "glob": "src/notifications/**", "session_id": "6f1c2d3e", "claimed_at": Self.iso(200), "live": true, "lapses_at": Self.iso(-1440)]],
        ])
        try shoot(AgentPage(model: model, id: "6f1c2d3e"), "850-agent-page", width: 900, height: 760)
    }

    @Test func workPlan() throws {
        let model = try Self.model()
        model.shell.grouping = .plan
        model.shell.layout = .list
        Self.answer(model, .roadmap, [
            "seq": 4200, "seen_seq": 4100, "epics": [],
            "changes": [["type": "work.planned", "work_id": "ITEM-132", "actor_id": "agent:main", "ts": Self.iso(50), "data": ["to": "next"]],
                        ["type": "work.created", "work_id": "ITEM-140", "actor_id": "kai", "ts": Self.iso(300), "data": [:]]],
        ])
        Self.answer(model, .planned, [
            "issues": [["ref": "acme/acme-app#57", "url": "https://github.com/acme/acme-app/issues/57", "title": "Export fails for invoices over 10 MB"],
                       ["ref": "acme/acme-app#61", "url": "https://github.com/acme/acme-app/issues/61", "title": "Typo on the billing page"]],
            "stale_issues": ["acme/acme-app#61"], "next": [], "later": [], "now_off_board": [],
        ])
        try shoot(WorkView(model: model), "850-work-plan", width: 1000, height: 820)
    }
}
