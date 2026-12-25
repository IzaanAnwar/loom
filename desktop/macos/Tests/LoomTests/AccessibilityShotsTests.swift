import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Each main page beside the sidebar at 1280x800, in light and dark, drawn off screen from stand-in
/// answers. Runs only when `APP_A11Y_SHOTS` names the folder; `APP_A11Y_PHASE` prefixes the names.
@MainActor @Suite(.enabled(if: ProcessInfo.processInfo.environment["APP_A11Y_SHOTS"] != nil), .serialized)
struct AccessibilityShotsTests {
    private let folder = URL(filePath: ProcessInfo.processInfo.environment["APP_A11Y_SHOTS"] ?? NSTemporaryDirectory())
    private let phase = ProcessInfo.processInfo.environment["APP_A11Y_PHASE"] ?? "after"
    private static let size = CGSize(width: 1280, height: 800)

    enum Look: String, CaseIterable { case light, dark }

    /// The window as the app lays it out: the sidebar, the page, and the item panel when one is open.
    private struct Window: View {
        let model: TodayModel

        var body: some View {
            HStack(spacing: 0) {
                SidebarView(model: model).frame(width: Metrics.sidebar)
                Rectangle().fill(Ink.line).frame(width: 1)
                model.page.view(model: model).frame(maxWidth: .infinity, maxHeight: .infinity)
                // The panel's content, without the slide it arrives with, which a window off screen never runs.
                if let selection = model.selection {
                    Rectangle().fill(Ink.line).frame(width: 1)
                    ItemDetail(model: model, selection: selection, isPanel: true).frame(width: Metrics.panel).background(Ink.window)
                }
            }
            .background(Ink.window)
            .overlay { SearchPalette(model: model) }
        }
    }

    /// Renders `model`'s window after its reads have settled and writes `<phase>-<name>-<look>.png`. ImageRenderer
    /// leaves every scroll view blank on the Mac, so the view is drawn in a window that is never put on screen.
    private func shoot(_ model: TodayModel, _ name: String, look: Look, contrast: Bool = false) throws {
        // Increase Contrast as the app reads it: the setting for colours, and SwiftUI's own for edges and quiet words.
        Swatch.Look.contrastOverride = contrast
        defer { Swatch.Look.contrastOverride = nil }
        let view = Window(model: model)
            .frame(width: Self.size.width, height: Self.size.height)
            .environment(\._colorSchemeContrast, contrast ? .increased : .standard)
        let host = NSHostingView(rootView: view)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: Self.size), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: look == .dark ? .darkAqua : .aqua)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        // The page's reads answer from the stand-in on the next turns of the run loop.
        RunLoop.main.run(until: Date().addingTimeInterval(0.8))
        host.layoutSubtreeIfNeeded()
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let png = try #require(bitmap.representation(using: .png, properties: [:]))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let suffix = contrast ? "\(look.rawValue)-more-contrast" : look.rawValue
        try png.write(to: folder.appending(path: "\(phase)-\(name)-\(suffix).png"))
        window.contentView = nil
    }

    private func model() throws -> TodayModel {
        let model = try PageShotsTests.todayModel(client: ShotLoom())
        model.liveSessions = try PageShotsTests.decode([
            ["id": "6f1c2d3e", "name": "Builder", "state": "working", "minutes": 42, "line": "Writing the expiry email",
             "work": ["id": "ITEM-131", "title": "Expiry email 14 days ahead", "short": "Expiry email", "stage": "in_review"]],
            ["id": "7a2b3c4d", "name": "Reviewer", "state": "waits", "minutes": 95, "line": "Approve the release of acme-app 2.14"],
            ["id": "8b3c4d5e", "name": "Docs writer", "state": "quiet", "minutes": 300, "line": "Quiet"],
        ])
        model.shell.layout = .list
        return model
    }

    @Test(arguments: Look.allCases) func pages(look: Look) throws {
        for page in Destination.places {
            let model = try model()
            model.page = page
            try shoot(model, page.rawValue, look: look)
        }
    }

    @Test(arguments: Look.allCases) func boardPanelAgentAndSearch(look: Look) throws {
        let board = try model()
        board.page = .work
        board.shell.layout = .board
        try shoot(board, "work-board", look: look)

        let panel = try model()
        panel.page = .work
        panel.select(.agent("ITEM-130"))
        try shoot(panel, "item-panel", look: look)

        let agent = try model()
        agent.shownAgent = "6f1c2d3e"
        agent.page = .agent
        try shoot(agent, "agent", look: look)

        let search = try model()
        search.query = "exp"
        search.search = true
        try shoot(search, "search", look: look)
    }

    /// Increase Contrast, in both looks.
    @Test(arguments: Look.allCases) func moreContrast(look: Look) throws {
        for page in [Destination.today, .work, .room] {
            let model = try model()
            model.page = page
            try shoot(model, page.rawValue, look: look, contrast: true)
        }
    }
}

/// loom's core for the pictures: a fixed answer per operation, and a refusal for anything else.
actor ShotLoom: LoomCalls {
    private static func iso(_ minutesAgo: Double) -> JSON {
        .string(Date().addingTimeInterval(-minutesAgo * 60).formatted(.iso8601))
    }

    private let answers: [String: JSON] = [
        "room.who": ["members": [
            ["session_id": "6f1c2d3e", "handle": "Builder", "status": "working", "work": ["ITEM-131"], "address": "builder", "since": iso(240)],
            ["session_id": "7a2b3c4d", "handle": "Reviewer", "status": "waits", "work": [], "address": "reviewer", "unread": 2, "since": iso(120)],
        ]],
        "room.channels": ["channels": [
            ["id": "all", "kind": "channel", "label": "Everyone", "unread": 0, "last_at": iso(12)],
            ["id": "ITEM-130", "kind": "work", "label": "Certificate expiry alerts", "unread": 3, "last_at": iso(30)],
        ]],
        "room.stream": ["posts": [
            ["id": "M-1", "at": iso(60), "kind": "fyi", "text": "The expiry email is in review on #412.", "from_actor": "agent:main", "from_name": "Builder"],
            ["id": "M-2", "at": iso(30), "kind": "request", "open": true, "text": "Can you approve the release of acme-app 2.14 today?",
             "from_actor": "agent:main", "from_name": "Reviewer"],
            ["id": "M-3", "at": iso(12), "kind": "fyi", "via": "board", "text": "Yes, after the QA run.", "from_actor": "owner", "from_name": "Sam"],
        ]],
        "secret.waiting": ["secrets": []],
        "docs.recent": ["roots": ["/Users/sam/acme-app/docs"], "docs": [
            ["path": "/Users/sam/acme-app/docs/expiry-alerts.md", "by": "Builder", "opened_at": iso(45)],
            ["path": "/Users/sam/acme-app/docs/release-checklist.md", "by": "Reviewer", "opened_at": iso(300)],
            ["path": "/Users/sam/acme-app/README.md", "by": "Sam", "opened_at": iso(2000)],
        ]],
        "agent.get": [
            "detail": [
                "work": ["id": "ITEM-130", "title": "Certificate expiry alerts", "stage": "building", "repo": "acme-app", "horizon": "now",
                         "body_md": "Owners hear about a certificate before it expires, by email and in the dashboard."],
                "prs": [], "evidence": [],
                "comments": [["id": "C-3", "actor_id": "ana", "body_md": "QA on the example tenant passed.", "created_at": iso(95)]],
                "children": [["id": "ITEM-131", "title": "Expiry email 14 days ahead", "stage": "in_review"],
                             ["id": "ITEM-132", "title": "Expiry banner in the dashboard", "stage": "planned"]],
            ],
            "short": "Expiry alerts", "timeline": [],
            "handoff": ["body_md": "Email part is in review on #412. Next: the dashboard banner.", "updated_at": iso(120), "updated_by": "agent:main"],
        ],
        "sessions.list": [
            ["session_id": "6f1c2d3e", "name": "Builder", "runtime": "claude", "running": 4242, "cwd": "~/acme-app", "last_seen_at": iso(2)],
            ["session_id": "9c4d5e6f", "name": "Docs writer", "runtime": "codex", "restore": true, "command": "codex resume 9c4d",
             "cwd": "~/acme-app/docs", "last_seen_at": iso(400), "why": "the laptop restarted"],
        ],
    ]

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        guard let answer = answers[op.rawValue] else { throw StandInRefusal(op: op) }
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(answer))
    }

    func poll(after cursor: Int64) throws -> ChangePage {
        throw StandInRefusal(op: .changesPoll)
    }
}
