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

    enum Look: String { case light, dark, lightContrast = "light-increase-contrast", darkContrast = "dark-increase-contrast" }

    private static func appearance(_ look: Look) -> NSAppearance? {
        switch look {
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        // macOS builds no high-contrast appearance by name (it hands back the plain one), so Increase Contrast is
        // given to SwiftUI directly below.
        case .lightContrast: NSAppearance(named: .aqua)
        case .darkContrast: NSAppearance(named: .darkAqua)
        }
    }

    /// Draws a view in a window never put on screen, after SwiftUI has settled, and writes it as a PNG. The window
    /// reports itself key, so switches draw as they do in front, on or off, never greyed as inactive.
    private func shoot(_ view: some View, _ name: String, width: CGFloat, height: CGFloat? = nil, look: Look, caption: String? = nil) throws {
        let framed = VStack(spacing: 0) {
            view
            if let caption {
                Text(caption).font(.system(size: 11)).foregroundStyle(Ink.secondary).frame(maxWidth: .infinity).padding(8)
                    .background(Ink.fill)
            }
        }
        let sized = framed.frame(width: width).frame(height: height, alignment: .top).fixedSize(horizontal: false, vertical: height == nil)
        let increased = look == .lightContrast || look == .darkContrast
        let host = NSHostingView(rootView: sized.background(Ink.window).environment(\.controlActiveState, .key)
            .environment(\._colorSchemeContrast, increased ? .increased : .standard))
        let window = KeyLookingWindow(contentRect: CGRect(x: 0, y: 0, width: width, height: height ?? 200), styleMask: [.borderless],
                                      backing: .buffered, defer: false)
        window.appearance = Self.appearance(look)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.6))
        if height == nil { window.setContentSize(host.fittingSize) }
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let png = try #require(bitmap.representation(using: .png, properties: [:]))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try png.write(to: folder.appending(path: "\(name)-\(look.rawValue).png"))
        window.contentView = nil
    }

    /// Off screen the test process is never the active app, so macOS draws every switch grey, on or off.
    private static let switches = "Drawn off screen: macOS greys every switch here. A knob on the right is on."

    @Test func menuBarPanel() throws {
        let model = try Self.model()
        let calm = TodayModel()
        calm.snapshot = try Self.decode([
            "date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "owner", "name": "Sam"],
            "cards": [], "presence": ["away": true, "away_until": .string(Self.now.addingTimeInterval(3 * 3600).formatted(.iso8601))],
        ])
        for look in [Look.light, .dark, .lightContrast, .darkContrast] {
            try shoot(MenuBarPanel(model: model, free: 4_800_000_000, floor: 10), "menu-bar", width: MenuBarPanel.width, look: look)
            try shoot(MenuBarPanel(model: calm, free: 61_200_000_000, floor: 10), "menu-bar-empty", width: MenuBarPanel.width, look: look)
        }
    }

    @Test func menuBarMark() throws {
        let model = try Self.model()
        let calm = TodayModel()
        calm.snapshot = try Self.decode([
            "date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "owner", "name": "Sam"], "cards": [],
        ])
        let defaults = try #require(UserDefaults(suiteName: "loom.tests.shots.\(UUID().uuidString)"))
        for (name, shown) in [("menu-bar-mark-5", model), ("menu-bar-mark-0", calm)] {
            let attention = Attention(model: shown, outlet: RecordingOutlet(), defaults: defaults)
            let mark = MenuBarMark(model: shown, attention: attention).font(.system(size: 13)).padding(.horizontal, 10).padding(.vertical, 4)
            for look in [Look.light, .dark] { try shoot(mark, name, width: 64, height: 24, look: look) }
        }
    }

    @Test func notificationSettings() throws {
        let model = try Self.model()
        let defaults = try #require(UserDefaults(suiteName: "loom.tests.shots.\(UUID().uuidString)"))
        let attention = Attention(model: model, outlet: RecordingOutlet(), defaults: defaults)
        Attention.current = attention
        defer { Attention.current = nil }
        for look in [Look.light, .dark] {
            try shoot(NotificationSettings(), "settings-notifications", width: 720, height: 860, look: look, caption: Self.switches)
        }
        #expect(attention.permission == .allowed)
        let denied = RecordingOutlet()
        denied.answer = .denied
        // `current` is weak: the shot holds it.
        let refused = Attention(model: model, outlet: denied, defaults: defaults)
        Attention.current = refused
        try shoot(NotificationSettings(), "settings-notifications-denied", width: 720, height: 860, look: .light, caption: Self.switches)
        withExtendedLifetime(refused) {}
    }
}

/// A window that draws as the key one without ever being put on screen or taking the keyboard.
private final class KeyLookingWindow: NSWindow {
    override var isKeyWindow: Bool { true }
    override var isMainWindow: Bool { true }
}

