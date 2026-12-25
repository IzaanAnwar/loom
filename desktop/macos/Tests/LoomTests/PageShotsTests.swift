import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Where the page pictures go, if anywhere.
private let shotsFolder = ProcessInfo.processInfo.environment["LOOM_SHOTS"] ?? ProcessInfo.processInfo.environment["HEALTH_SHOTS"]

/// Pictures of the restored pages, drawn off screen from stand-in answers, for the owner's review of the design.
/// Runs only when `LOOM_SHOTS` (or `HEALTH_SHOTS`) names the folder to write them to.
@MainActor @Suite(.enabled(if: shotsFolder != nil))
struct PageShotsTests {
    private let folder = URL(filePath: shotsFolder ?? NSTemporaryDirectory())
    private static let now = Date()

    private static func iso(_ minutesAgo: Double) -> JSON {
        .string(now.addingTimeInterval(-minutesAgo * 60).formatted(.iso8601))
    }

    private static func decode<T: Decodable>(_ json: JSON) throws -> T {
        try JSONDecoder().decode(T.self, from: JSONEncoder().encode(json))
    }

    /// An answer as a page's read would get it from loom.
    private static func answer(_ model: TodayModel, _ read: PageRead, _ value: JSON) {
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
    private static func digestLine(_ section: String, _ id: String, minutesAgo: Double) throws -> JSON {
        let url = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appending(path: "loom/fixtures/contract/digest-words.json")
        let words = try JSONDecoder().decode(JSON.self, from: Data(contentsOf: url))[section].object
        return .object(words.merging(["id": .string(id), "at": iso(minutesAgo)]) { _, picture in picture })
    }

    private static func card(_ id: String, _ title: String, stage: String, horizon: String, parent: String? = nil, short: String? = nil) -> JSON {
        JSON.args([
            "id": .string(id), "title": .string(title), "stage": .string(stage), "horizon": .string(horizon),
            "repo": "acme-app", "type": "feature", "priority": "normal", "risk": "low", "state": "active",
            "created_at": iso(9000), "created_by": "agent:main", "stage_since": iso(600), "state_since": iso(600),
            "accountable_id": "owner", "areas": [], "blocked": false, "blocked_reasons": [], "overridden": false,
            "parent_id": parent.map(JSON.string), "short": short.map(JSON.string),
        ])
    }

    /// A board with work in each place, as the page shots and the keyboard tests use.
    static func model() throws -> TodayModel {
        let model = TodayModel()
        model.agents = try decode([
            card("ITEM-130", "Certificate expiry alerts", stage: "building", horizon: "now", short: "Expiry alerts"),
            card("ITEM-131", "Expiry email 14 days ahead", stage: "in_review", horizon: "now", parent: "ITEM-130", short: "Expiry email"),
            card("ITEM-132", "Expiry banner in the dashboard", stage: "planned", horizon: "next", parent: "ITEM-130", short: "Expiry banner"),
            card("ITEM-140", "Invoice export to CSV", stage: "planned", horizon: "later", short: "Invoice export"),
        ])
        return model
    }

    @Test func today() throws {
        let model = try Self.model()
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
        Self.answer(model, .health, HealthStripTests.answer(accounts: [(".claude", 40), (".claude-second", 22)]))
        Self.answer(model, .digest, [
            "reached_prod": [try Self.digestLine("reached_prod", "ITEM-120", minutesAgo: 200)],
            "verified_waiting": [try Self.digestLine("verified_waiting", "ITEM-131", minutesAgo: 300)],
            "blocked": [try Self.digestLine("blocked", "ITEM-125", minutesAgo: 2000)],
            "aging_decisions": [try Self.digestLine("aging_decisions", "D-77", minutesAgo: 3000)],
            "stale_owned": [try Self.digestLine("stale_owned", "ITEM-99", minutesAgo: 13000)],
            "decided_for_you": [],
        ])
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

    /// A card with some fields of the picture's own.
    private static func card(_ base: JSON, _ extra: [String: JSON]) -> JSON {
        .object(base.object.merging(extra) { _, picture in picture })
    }

    private static func liveSessions() throws -> [AgentBoard.LiveSession] {
        try decode([
            ["id": "6f1c2d3e", "name": "Kai", "state": "working", "minutes": 12, "line": "Writing the expiry email",
             "work": ["id": "ITEM-131", "title": "Expiry email 14 days ahead", "short": "Expiry email", "stage": "in_review"]],
            ["id": "7a2b3c4d", "name": "Moss", "state": "quiet", "minutes": 95, "line": "Waiting on CI", "resting": true],
        ])
    }

    @Test func agentsPlace() throws {
        let model = try Self.model()
        model.liveSessions = try Self.liveSessions()
        Self.answer(model, PageRead(.sessionsList), [
            ["session_id": "6f1c2d3e", "name": "Kai", "running": 4242, "runtime": "claude", "account": "work",
             "cwd": "/Users/sam/code/acme-app", "command": "claude --resume 6f1c2d3e", "last_seen_at": Self.iso(1),
             "description": ["text": "Building the certificate expiry email and its QA"]],
            ["session_id": "7a2b3c4d", "name": "Moss", "running": 5150, "runtime": "claude", "cwd": "/Users/sam/code/acme-api",
             "command": "claude --resume 7a2b3c4d", "last_seen_at": Self.iso(95), "description": ["text": "Reviewing the invoice export"]],
            ["session_id": "8c9d0e1f", "name": "Aki", "runtime": "claude", "cwd": "/Users/sam/code/acme-app",
             "command": "claude --resume 8c9d0e1f", "last_seen_at": Self.iso(600), "restore": true,
             "description": ["text": "Was planning the dashboard banner"]],
            ["session_id": "9d0e1f2a", "name": "Rin", "runtime": "claude", "cwd": "/Users/sam/code/acme-old",
             "last_seen_at": Self.iso(1400), "why": "left on purpose (stopped)",
             "missing": "its folder /Users/sam/code/acme-old is gone", "description": ["text": "Tidied the old billing code"]],
        ])
        Self.answer(model, PageRead(.agentsList), [
            ["id": "01RUNA", "session_id": "6f1c2d3e", "kind": "builder", "name": "Kai/builder-1", "exec_state": "running",
             "work": ["id": "ITEM-131", "title": "Expiry email 14 days ahead"]],
            ["id": "01RUNB", "session_id": "6f1c2d3e", "kind": "reviewer", "name": "Kai/reviewer-1", "exec_state": "lost",
             "work": ["id": "ITEM-130", "title": "Certificate expiry alerts"]],
        ])
        try shoot(AgentsPlace(model: model), "1010-agents", width: 1000, height: 760)
        try shoot(AgentsPlace(model: model), "1010-agents-dark", width: 1000, height: 760, dark: true)
    }

    @Test func agentPageControls() throws {
        let model = try Self.model()
        model.liveSessions = try Self.liveSessions()
        Self.answer(model, PageRead(.sessionGet, AgentPage.args("6f1c2d3e")), ["session": ["id": "6f1c2d3e", "name": "Kai"], "messages": []])
        Self.answer(model, PageRead(.agentsList), [
            ["id": "01RUNA", "session_id": "6f1c2d3e", "kind": "builder", "name": "Kai/builder-1", "exec_state": "running",
             "work": ["id": "ITEM-131", "title": "Expiry email 14 days ahead"]],
        ])
        try shoot(AgentPage(model: model, id: "6f1c2d3e"), "1010-agent-page", width: 900, height: 600)
        try shoot(AgentPage(model: model, id: "6f1c2d3e"), "1010-agent-page-dark", width: 900, height: 600, dark: true)
    }

    @Test func itemLevers() throws {
        let model = try Self.model()
        model.liveSessions = try Self.liveSessions()
        let item = try #require(model.agentItems.first { $0.id == "ITEM-130" })
        let view = ItemLevers(model: model, item: item).padding(20)
        try shoot(view, "1010-item-levers", width: 480, height: 120)
        try shoot(view, "1010-item-levers-dark", width: 480, height: 120, dark: true)
        let give = ItemSheetView(model: model, sheet: .give(item))
        try shoot(give, "1010-give-to", width: 460, height: 300)
        let qa = ItemSheetView(model: model, sheet: .qa(item))
        try shoot(qa, "1010-qa-check", width: 460, height: 560)
        try shoot(qa, "1010-qa-check-dark", width: 460, height: 560, dark: true)
        let cancel = ItemSheetView(model: model, sheet: .cancel(["ITEM-130"]))
        try shoot(cancel, "1010-cancel", width: 460, height: 220)
        let offer = CommandOffer(title: "Resume Kai in a terminal", why: "Terminal isn’t allowed to be controlled by loom",
                                 command: "cd /Users/sam/code/acme-app && claude --resume 6f1c2d3e", button: "Copy Resume Command")
        try shoot(ItemSheetView(model: model, sheet: .command(offer)), "1010-copy-command", width: 460, height: 240)
    }

    @Test func workPicks() throws {
        let model = try Self.model()
        model.shell.grouping = .plan
        model.shell.layout = .board
        model.shell.picks.toggle("ITEM-130")
        model.shell.picks.toggle("ITEM-140")
        model.shell.focus = "ITEM-132"
        try shoot(WorkView(model: model), "1010-work-picks", width: 1100, height: 640)
        try shoot(WorkView(model: model), "1010-work-picks-dark", width: 1100, height: 640, dark: true)
        let stale = try Self.model()
        stale.agents = try Self.decode([
            Self.card(Self.card("ITEM-90", "Retry failed webhook deliveries", stage: "building", horizon: "now", short: "Webhook retries"),
                      ["stale": true, "stage_since": Self.iso(20000), "place": "not_moving"]),
            Self.card(Self.card("ITEM-91", "Audit log export", stage: "building", horizon: "now", short: "Audit export"),
                      ["stale": true, "stage_since": Self.iso(15000), "place": "not_moving"]),
        ])
        stale.shell.grouping = .status
        stale.shell.layout = .list
        stale.shell.staleOnly = true
        try shoot(WorkView(model: stale), "1010-work-stale", width: 1000, height: 420)
        try shoot(NewLocalItemView(model: stale), "1010-new-item", width: 460, height: 460)
    }
}
