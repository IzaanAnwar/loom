import Foundation
import Testing
@testable import Loom

/// The health strip stays calm until a reading nears the limit loom holds it to, and says each level in words.
@MainActor @Suite struct HealthStripTests {
    nonisolated private static let gib = 1e9

    /// A `health.get` answer: 10 GB floor, 15% memory floor, 6 GB swap, load 20, stop at 85%. `failing` names the
    /// readings loom's own checks find past their limit.
    nonisolated static func answer(diskFree: Double = 60 * gib, memoryFree: Double = 50, swap: Double = 1 * gib, load: Double = 4,
                       accounts: [(String, Double)] = [(".claude", 40)], held: Int = 0, idle: Int = 0, ok: Bool = true,
                       failing: Set<String> = [], loadLimit: Double = 20) -> JSON {
        let failing = ok ? failing : failing.union(["disk"])
        let checks: [JSON] = ["memory", "swap", "disk", "load"].map { name in
            ["name": .string(name), "ok": .bool(!failing.contains(name)), "limit": .number(name == "load" ? loadLimit : 0), "text": ""]
        }
        return [
            "disk": ["free_bytes": .number(diskFree), "total_bytes": .number(500 * gib), "floor_bytes": .number(10 * gib), "path": "/Users/x"],
            "memory": ["free_pct": .number(memoryFree), "min_free_pct": 15, "total_bytes": .number(32 * gib),
                       "swap_used_bytes": .number(swap), "max_swap_bytes": .number(6 * gib)],
            "load": ["one_minute": .number(load), "max": 20, "cpus": 10],
            "accounts": .array(accounts.map { ["account": .string($0.0), "pct": .number($0.1), "fresh": true, "window": "7d"] }),
            "weekly_stop_pct": 85,
            "heavy": ["held": .number(Double(held)), "slots": 2],
            "ok": .bool(ok), "why": ok ? "" : "free disk 3 GB (needs 10 GB)",
            "idle": .number(Double(idle)),
            "checks": .array(checks),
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

    /// An account at its stop is full, as Capacity shows it, and says it stopped; one near it is worth a look; an old
    /// reading never raises the alarm.
    @Test func eachAccountHasItsOwnBar() {
        let health = MachineHealth(Self.answer(accounts: [(".claude-work", 100), (".claude", 78)]))
        let accounts = health.readings.filter { $0.id.hasPrefix("account:") }
        #expect(accounts.map(\.level) == [.near, .near])
        #expect(accounts[0].value == "100% this week, stopped")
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

    /// Over is loom's call, the check that holds heavy runs back: swap past its limit while memory is short, and a
    /// second run held to the core count, read over though the app's own limits would not say so.
    @Test func loomsOwnChecksDecideWhatIsOver() throws {
        let swapped = MachineHealth(Self.answer(swap: 7 * Self.gib, ok: true, failing: ["swap"]))
        #expect(swapped.readings.first { $0.id == "swap" }?.level == .over)
        let joining = MachineHealth(Self.answer(load: 12, held: 1, failing: ["load"], loadLimit: 10))
        let load = try #require(joining.readings.first { $0.id == "load" })
        #expect(load.level == .over)
        #expect(load.value == "12.0 of 10")
        let roomy = MachineHealth(Self.answer(memoryFree: 14))
        #expect(roomy.readings.first { $0.id == "memory" }?.level == .near, "loom's check passed: near, not over")
    }

    /// A Mac with nothing near a limit is one line of values.
    @Test func aCalmMacReadsAsOneLine() {
        let health = MachineHealth(Self.answer())
        #expect(health.summary == "Disk 60 GB free · Memory 50% free · Swap 1.0 GB · Load 4.0 · Main account 40% · Heavy runs 0 of 2")
    }

    /// VoiceOver hears the level in words, never colour alone.
    @Test func eachReadingSaysItsLevelInWords() throws {
        let disk = try #require(MachineHealth(Self.answer(diskFree: 12 * Self.gib)).disk)
        #expect(disk.sentence == "Disk: 12 GB free, near its limit. Builds wait under 10 GB.")
    }

    /// Decimal units, as Finder and `loom clean` show them.
    @Test func sizesReadAsFinderShowsThem() {
        #expect(MachineHealth.bytes(3_700_000_000) == "3.7 GB")
        #expect(MachineHealth.bytes(120_000_000_000) == "120 GB")
        #expect(MachineHealth.bytes(512_000_000) == "0.5 GB")
        #expect(MachineHealth.bytes(51_000_000) == "51 MB")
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
        #expect(CleanItem(["kind": "worktree", "what": "/x/wt/a", "why": "billing-export merged"]).detail == "billing-export merged")
    }

    /// Build output says whose it is, and each row is named by loom's id, so two rows of one worktree stay apart.
    @Test func buildOutputRowsKeepTheirWorktree() {
        let superseded = CleanItem(["id": "units /t/shared /w/loom-1011 superseded", "kind": "units",
                                    "what": "/w/loom-1011 in /t/shared", "why": "3 build units: superseded"])
        let cache = CleanItem(["id": "units /t/shared /w/loom-1011 compiler cache", "kind": "units",
                               "what": "/w/loom-1011 in /t/shared", "why": "1 folder: compiler cache"])
        #expect(superseded.title == "Build output of loom-1011 (shared)")
        #expect(superseded.id != cache.id)
        #expect(CleanItem(["kind": "units", "what": "shared /t/loom-0a1b", "why": "the whole folder"]).title == "Shared build folder loom-0a1b")
        let kept = CleanItem(["kind": "kept", "what": "x", "why": "it changed", "skipped": "no longer safe to remove; kept"])
        #expect(kept.title == "No longer safe to remove")
        #expect(kept.freedWords == "kept")
    }
}
