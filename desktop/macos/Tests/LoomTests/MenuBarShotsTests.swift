import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Pictures of the menu bar panel and the notification settings, drawn off screen from stand-in answers. Runs only
/// when `LOOM_SHOTS` names the folder to write them to.
@MainActor @Suite(.enabled(if: ProcessInfo.processInfo.environment["LOOM_SHOTS"] != nil))
struct MenuBarShotsTests {
    private let folder = URL(filePath: ProcessInfo.processInfo.environment["LOOM_SHOTS"] ?? NSTemporaryDirectory())
    private static let now = Date()

    private static func iso(_ minutesAgo: Double) -> JSON {
        .string(now.addingTimeInterval(-minutesAgo * 60).formatted(.iso8601))
    }

    private static func decode<T: Decodable>(_ json: JSON) throws -> T {
        try JSONDecoder().decode(T.self, from: JSONEncoder().encode(json))
    }

    private static func model() throws -> TodayModel {
        let model = TodayModel()
        func ask(_ id: String, _ what: String, by: String, gate: String? = nil, proof: Bool = false, minutes: Double,
                 options: [String] = ["Approve", "Reject"], kind: String = "approval") -> JSON {
            JSON.args([
                "id": .string(id), "kind": .string(kind), "what": .string(what), "headline": .string(what), "ask": .string(what),
                "gate_for": gate.map(JSON.string), "options": .array(options.map(JSON.string)), "session_name": .string(by),
                "opened_at": iso(minutes), "needs_proof": ["approve": .bool(proof), "drop": .bool(proof)],
            ])
        }
        model.snapshot = try decode([
            "date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "owner", "name": "Sam"],
            "throttle": ["line": "Agents merge their own ready PRs.", "until": .string(now.addingTimeInterval(9 * 3600).formatted(.iso8601))],
            "presence": ["away": false],
            "cards": [
                ask("D-12", "Rename the billing module to invoices?", by: "Moss", minutes: 600, options: ["Rename", "Keep"], kind: "decision"),
                ask("D-14", "Release acme-app 2.14 to prod", by: "Builder", gate: "release", proof: true, minutes: 40),
                ask("D-15", "The QA login’s password shows in the CI logs: rotate it now?", by: "Kai", minutes: 25,
                    options: ["Rotate it now"], kind: "decision"),
                ask("D-16", "Ship the expiry banner to QA", by: "Fern", gate: "done", minutes: 15),
                ask("D-17", "Pick the empty state wording", by: "Ana", minutes: 5, options: ["A", "B"], kind: "decision"),
            ],
        ])
        model.liveSessions = try decode([
            ["id": "s1", "name": "Builder", "state": "working", "minutes": 4, "line": "Building"],
            ["id": "s2", "name": "Kai", "state": "waits", "minutes": 25, "line": "Waits on you"],
            ["id": "s3", "name": "Fern", "state": "working", "minutes": 2, "line": "Testing"],
        ])
        return model
    }

    /// Draws a view in a window never put on screen, after SwiftUI has settled, and writes it as a PNG.
    private func shoot(_ view: some View, _ name: String, width: CGFloat, dark: Bool) throws {
        let host = NSHostingView(rootView: view.frame(width: width).fixedSize(horizontal: false, vertical: true).background(Ink.window))
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: width, height: 200), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.6))
        window.setContentSize(host.fittingSize)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let png = try #require(bitmap.representation(using: .png, properties: [:]))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try png.write(to: folder.appending(path: "\(name).png"))
        window.contentView = nil
    }

    @Test func menuBarPanel() throws {
        let model = try Self.model()
        try shoot(MenuBarPanel(model: model), "menu-bar-light", width: MenuBarPanel.width, dark: false)
        try shoot(MenuBarPanel(model: model), "menu-bar-dark", width: MenuBarPanel.width, dark: true)
        let calm = TodayModel()
        calm.snapshot = try Self.decode([
            "date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "owner", "name": "Sam"],
            "cards": [], "presence": ["away": true, "away_until": .string(Self.now.addingTimeInterval(3 * 3600).formatted(.iso8601))],
        ])
        try shoot(MenuBarPanel(model: calm), "menu-bar-empty-light", width: MenuBarPanel.width, dark: false)
        try shoot(MenuBarPanel(model: calm), "menu-bar-empty-dark", width: MenuBarPanel.width, dark: true)
    }

    @Test func notificationSettings() throws {
        let model = try Self.model()
        let defaults = try #require(UserDefaults(suiteName: "loom.tests.shots.\(UUID().uuidString)"))
        let attention = Attention(model: model, outlet: RecordingOutlet(), defaults: defaults)
        Attention.current = attention
        defer { Attention.current = nil }
        let pane = SettingsPane(title: "General", lead: "How loom looks on this Mac.") { NotificationSettings() }
        try shoot(pane, "settings-notifications-light", width: 640, dark: false)
        try shoot(pane, "settings-notifications-dark", width: 640, dark: true)
    }
}
