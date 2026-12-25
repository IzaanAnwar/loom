import Foundation
import Testing
@testable import Loom

/// The health strip stays calm until a reading nears the limit loom holds it to, and says each level in words.
@MainActor @Suite struct HealthStripTests {
    nonisolated private static let gib = 1_073_741_824.0

    /// A `health.get` answer: 10 GB floor, 15% memory floor, 6 GB swap, load 20, stop at 85%.
    nonisolated static func answer(diskFree: Double = 60 * gib, memoryFree: Double = 50, swap: Double = 1 * gib, load: Double = 4,
                       accounts: [(String, Double)] = [(".claude", 40)], held: Int = 0, idle: Int = 0, ok: Bool = true) -> JSON {
        [
            "disk": ["free_bytes": .number(diskFree), "total_bytes": .number(500 * gib), "floor_bytes": .number(10 * gib), "path": "/Users/x"],
            "memory": ["free_pct": .number(memoryFree), "min_free_pct": 15, "total_bytes": .number(32 * gib),
                       "swap_used_bytes": .number(swap), "max_swap_bytes": .number(6 * gib)],
            "load": ["one_minute": .number(load), "max": 20, "cpus": 10],
            "accounts": .array(accounts.map { ["account": .string($0.0), "pct": .number($0.1), "fresh": true, "window": "7d"] }),
            "weekly_stop_pct": 85,
            "heavy": ["held": .number(Double(held)), "slots": 2],
            "ok": .bool(ok), "why": ok ? "" : "free disk 3 GB (needs 10 GB)",
            "idle": .number(Double(idle)),
        ]
    }

    @Test func aHealthyMacIsCalm() {
        let health = MachineHealth(Self.answer())
        #expect(health.level == .calm)
        #expect(health.worst == nil)
        #expect(health.readings.map(\.id) == ["disk", "memory", "swap", "load", "account:.claude", "heavy"])
    }

    @Test func diskNearsItsFloorAtOneAndAHalfTimesIt() {
        #expect(MachineHealth.diskLevel(free: 15.1 * Self.gib, floor: 10 * Self.gib) == .calm)
        #expect(MachineHealth.diskLevel(free: 14.9 * Self.gib, floor: 10 * Self.gib) == .near)
        #expect(MachineHealth.diskLevel(free: 9.9 * Self.gib, floor: 10 * Self.gib) == .over)
        let health = MachineHealth(Self.answer(diskFree: 3 * Self.gib, ok: false))
        #expect(health.worst?.id == "disk")
        #expect(health.level == .over)
        #expect(!health.heavyOK)
    }

    @Test func memoryLoadAndAccountsNearTheirLimits() {
        #expect(MachineHealth.memoryLevel(free: 26, least: 15) == .calm)
        #expect(MachineHealth.memoryLevel(free: 24, least: 15) == .near)
        #expect(MachineHealth.memoryLevel(free: 14, least: 15) == .over)
        #expect(MachineHealth.loadLevel(16, max: 20) == .calm)
        #expect(MachineHealth.loadLevel(17, max: 20) == .near)
        #expect(MachineHealth.loadLevel(21, max: 20) == .over)
        #expect(MachineHealth.accountLevel(74, stop: 85) == .calm)
        #expect(MachineHealth.accountLevel(75, stop: 85) == .near)
        #expect(MachineHealth.accountLevel(85, stop: 85) == .over)
    }

    /// An account at its stop is red, the one near it orange; an old reading never raises the alarm.
    @Test func eachAccountHasItsOwnBar() {
        let health = MachineHealth(Self.answer(accounts: [(".claude-work", 100), (".claude", 83)]))
        let levels = health.readings.filter { $0.id.hasPrefix("account:") }.map(\.level)
        #expect(levels == [.over, .near])
        var stale = Self.answer(accounts: [(".claude-work", 100)])
        if case .object(var fields) = stale, case .array(var rows) = fields["accounts"], case .object(var row) = rows[0] {
            row["fresh"] = false
            rows[0] = .object(row)
            fields["accounts"] = .array(rows)
            stale = .object(fields)
        }
        #expect(MachineHealth(stale).level == .calm)
    }

    @Test func swapAndFullSlotsAreOnlyWorthALook() {
        #expect(MachineHealth(Self.answer(swap: 7 * Self.gib)).level == .near)
        #expect(MachineHealth(Self.answer(held: 2)).level == .near)
        #expect(MachineHealth(Self.answer(held: 1)).level == .calm)
    }

    /// VoiceOver hears the level in words, never colour alone.
    @Test func eachReadingSaysItsLevelInWords() throws {
        let disk = try #require(MachineHealth(Self.answer(diskFree: 12 * Self.gib)).disk)
        #expect(disk.sentence == "Disk: 12 GB free, near its limit. Builds wait under 10 GB.")
    }

    @Test func sizesReadAsFinderShowsThem() {
        #expect(MachineHealth.bytes(3.7 * Self.gib) == "3.7 GB")
        #expect(MachineHealth.bytes(120 * Self.gib) == "120 GB")
        #expect(MachineHealth.bytes(512 * 1_048_576) == "512 MB")
    }

    /// A clean report's items read with their size before and what they freed after.
    @Test func cleanItemsSayTheirSize() {
        let store = CleanItem(["kind": "cache", "what": "pnpm store", "bytes": .number(3 * Self.gib), "at_most": true, "why": "packages no project uses"])
        #expect(store.title == "Pnpm store")
        #expect(store.sizeWords == "up to 3.0 GB")
        let gone = CleanItem(["kind": "worktree", "what": "/x/wt/feature-a", "bytes": 1024, "why": "merged", "freed_bytes": .number(2 * Self.gib)])
        #expect(gone.title == "Worktree feature-a")
        #expect(gone.freedWords == "freed 2.0 GB")
        let skipped = CleanItem(["kind": "cache", "what": "docker build cache", "bytes": 0, "why": "old", "skipped": "a build is going"])
        #expect(!skipped.canGo)
        #expect(skipped.detail == "Left alone now: a build is going")
    }
}
