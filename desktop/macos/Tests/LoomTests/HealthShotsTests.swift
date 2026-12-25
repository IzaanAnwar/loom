import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Pictures of the health strip, its sheets and the capacity editor, drawn off screen from stand-in answers. Runs
/// only when `HEALTH_SHOTS` names the folder to write them to.
@MainActor @Suite(.enabled(if: ProcessInfo.processInfo.environment["HEALTH_SHOTS"] != nil))
struct HealthShotsTests {
    private let folder = URL(filePath: ProcessInfo.processInfo.environment["HEALTH_SHOTS"] ?? NSTemporaryDirectory())
    private static let gib = 1e9

    private func shoot(_ view: some View, _ name: String, width: CGFloat, height: CGFloat) throws {
        for dark in [false, true] {
            let host = NSHostingView(rootView: view.frame(width: width, height: height, alignment: .topLeading).background(Ink.window))
            let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: width, height: height), styleMask: [.borderless],
                                  backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.contentView = host
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.8))
            host.layoutSubtreeIfNeeded()
            let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            let png = try #require(bitmap.representation(using: .png, properties: [:]))
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try png.write(to: folder.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            window.contentView = nil
        }
    }

    private func strips(_ cases: [(String, JSON)]) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            ForEach(cases, id: \.0) { title, answer in
                VStack(alignment: .leading, spacing: 6) {
                    Text(title).font(TextStyle.label).foregroundStyle(Ink.tertiary)
                    HealthStripBody(health: MachineHealth(answer), sheet: .constant(nil))
                }
            }
        }
        .padding(24)
    }

    @Test func strip() throws {
        let calm = HealthStripTests.answer(accounts: [(".claude", 40), (".claude-second", 22)])
        let near = HealthStripTests.answer(diskFree: 13 * Self.gib, accounts: [(".claude", 78), (".claude-second", 22)])
        let over = HealthStripTests.answer(diskFree: 2.9 * Self.gib, accounts: [(".claude-work", 100), (".claude-home", 83)],
                                           held: 2, idle: 2, ok: false)
        try shoot(strips([("Calm", calm), ("Near a limit", near), ("Over a limit", over)]), "strip", width: 820, height: 440)
    }

    /// A window that has every stand-in answer read already, so each view draws it in its first frame.
    private func model() async throws -> TodayModel {
        let loom = StandInHealth()
        let model = TodayModel(client: loom)
        for read in [PageRead.health, .freeable, .idle, PageRead(.capacityGet), PageRead(.settingsGet), PageRead(.teamGet)] {
            let answer: JSON = try await loom.call(read.operation, arguments: read.args)
            model.answers[["operation": .string(read.operation.rawValue), "args": read.args]] = answer
        }
        return model
    }

    @Test func sheets() async throws {
        let model = try await model()
        try shoot(CleanSheet(model: model) {}, "free-up-space", width: HealthSheetSize.width, height: HealthSheetSize.height)
        try shoot(IdleSheet(model: model) {}, "stop-idle", width: HealthSheetSize.width, height: HealthSheetSize.height)
    }

    @Test func capacity() async throws {
        let model = try await model()
        try shoot(AgentsCapacity(model: model), "agents-capacity", width: 900, height: 1300)
    }
}

/// loom's core for the pictures: the strip's, clean's, idle's, capacity's and settings' reads.
actor StandInHealth: LoomCalls {
    private static let gib = 1e9

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        let answer: JSON
        switch op {
        case .healthGet:
            answer = HealthStripTests.answer(diskFree: 2.9 * Self.gib, accounts: [(".claude-work", 100), (".claude", 46)], held: 1, idle: 2, ok: false)
        case .cleanPreview:
            answer = [
                "applied": false, "freed_bytes": .number(9.4 * Self.gib), "up_to_bytes": .number(4.1 * Self.gib),
                "items": [
                    ["kind": "worktree", "what": "/Users/sam/Work/wt/billing-export", "bytes": .number(1.2 * Self.gib), "why": "billing-export merged, no changes, nobody holds it"],
                    ["kind": "build", "what": "/Users/sam/Work/wt/.target/old-spike", "bytes": .number(3.1 * Self.gib), "why": "its worktree is gone (old-spike)"],
                    ["id": "units a", "kind": "units", "what": "/Users/sam/Work/wt/billing-export in /Users/sam/Work/wt/.target/shared", "bytes": .number(2.0 * Self.gib), "why": "212 build units: superseded by a newer build"],
                    ["id": "units b", "kind": "units", "what": "/Users/sam/Work/wt/billing-export in /Users/sam/Work/wt/.target/shared", "bytes": .number(0.6 * Self.gib), "why": "4 folders: compiler cache (incremental/) no current build uses"],
                    ["kind": "cache", "what": "go build cache", "bytes": .number(3.1 * Self.gib), "why": "rebuilt on demand by the next build", "path": "/Users/sam/Library/Caches/go-build"],
                    ["kind": "cache", "what": "pnpm store", "bytes": .number(4.1 * Self.gib), "at_most": true, "why": "packages no project uses"],
                    ["kind": "cache", "what": "docker build cache", "bytes": 0, "at_most": true, "why": "older than 3 days", "skipped": "a container build is going (pid 5120)"],
                ],
            ]
        case .idleList:
            answer = [
                ["pid": 8570, "kind": "heavy run", "command": "/Users/sam/Work/wt/.target/debug/loom lock run heavy -- sh -c while [ ! -e go ]; do sleep 0.05; done",
                 "running_secs": 2640, "rss_bytes": 18_000_000, "children": [["pid": 8571, "command": "sh -c while"]], "why": "a heavy run whose caller is gone, running 44m"],
                ["pid": 9120, "kind": "proof", "command": "loom pr prove loom#52", "running_secs": 144_000, "rss_bytes": 1_400_000_000,
                 "children": [["pid": 9121, "command": "cargo test"], ["pid": 9122, "command": "cli-3f2a"]], "why": "a proof whose caller is gone, running 40h"],
            ]
        case .capacityGet:
            answer = [
                "at": "2026-12-25T10:00:00Z", "line": "",
                "limits": [["name": "builders", "load": 3, "limit": 4, "status": "ok", "mode": "refuse"],
                           ["name": "heavy", "load": 1, "limit": 2, "status": "ok", "mode": "wait"]],
                "domains": [], "queued": [],
                "accounts": [["account": ".claude-work", "pct": 100, "window": "seven_day", "at": "2026-12-25T09:50:00Z", "fresh": true, "stopped": true],
                             ["account": ".claude", "pct": 46, "window": "seven_day", "at": "2026-12-25T09:50:00Z", "fresh": true, "stopped": false]],
            ]
        case .settingsGet:
            answer = [
                "config": "/Users/sam/.config/loom/loom.toml", "user_config": "/Users/sam/.config/loom/loom.toml", "version": "3.0.0",
                "guard": ["min_disk_gb": 10, "min_free_memory_pct": 15, "max_swap_gb": 6, "max_load_1m": 20, "wait": "20m"],
                "capacity": ["builders": 4, "heavy": 2, "builders_default": 4, "heavy_default": 1],
            ]
        case .teamGet:
            answer = ["people": []]
        default:
            throw StandInRefusal(op: op)
        }
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(answer))
    }

    func poll(after cursor: Int64) throws -> ChangePage {
        throw StandInRefusal(op: .changesPoll)
    }
}
