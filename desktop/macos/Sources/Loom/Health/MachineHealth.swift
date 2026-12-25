import Foundation

/// How close a reading is to the limit loom holds it to: calm, near (worth a look) or over (heavy runs wait, or an
/// account stopped).
nonisolated enum HealthLevel: Int, Comparable, Sendable {
    case calm, near, over

    static func < (a: HealthLevel, b: HealthLevel) -> Bool { a.rawValue < b.rawValue }

    /// The word VoiceOver says for it, so state never rests on colour alone.
    var word: String {
        switch self {
        case .calm: "fine"
        case .near: "near its limit"
        case .over: "over its limit"
        }
    }
}

/// One reading on the strip: what it is, its value in words, how full it is against its limit, and its level.
nonisolated struct HealthReading: Identifiable, Equatable, Sendable {
    let id: String
    let title: String
    let value: String
    /// What the limit is, in words: "builds wait under 10 GB".
    let limit: String
    /// How much of the limit is used, 0 to 1 and past it; nil for a reading with no meter.
    let share: Double?
    let level: HealthLevel

    /// The whole reading as one sentence, for VoiceOver and the tooltip.
    var sentence: String { "\(title): \(value), \(level.word). \(limit.prefix(1).uppercased() + limit.dropFirst())." }
}

/// The strip's facts from loom's `health.get`, and when each counts as near its limit. A reading turns near well
/// before loom holds anything back, so the owner can act while it is still cheap.
nonisolated struct MachineHealth: Equatable, Sendable {
    /// Disk is near its floor under one and a half times the floor.
    static let diskNear = 1.5
    /// Free memory is near its floor within this many points of it.
    static let memoryNearPoints = 10.0
    /// Load is near its limit past this share of it.
    static let loadNear = 0.8
    /// An account is near its stop within this many points of it.
    static let accountNearPoints = 10.0

    let readings: [HealthReading]
    /// loom's own processes left running with nobody waiting on them.
    let idle: Int
    /// Whether a heavy run may start now, and if not, why.
    let heavyOK: Bool
    let why: String
    let diskFree: Double?
    let diskFloor: Double

    var level: HealthLevel { readings.map(\.level).max() ?? .calm }
    /// The reading most in need of attention, when one is.
    var worst: HealthReading? { readings.filter { $0.level > .calm }.max { $0.level < $1.level } }
    var disk: HealthReading? { readings.first { $0.id == "disk" } }

    /// On the main actor: an account's name comes from the app's plain words.
    @MainActor init(_ json: JSON, people: [String: String] = [:]) {
        var readings: [HealthReading] = []
        let disk = json["disk"]
        let floor = disk["floor_bytes"].double ?? 0
        diskFree = disk["free_bytes"].double
        diskFloor = floor
        if let free = diskFree {
            readings.append(HealthReading(
                id: "disk", title: "Disk", value: "\(Self.bytes(free)) free",
                limit: "builds wait under \(Self.bytes(floor))",
                share: free > 0 ? min(2, floor / free) : 2, level: Self.diskLevel(free: free, floor: floor)))
        }
        let memory = json["memory"]
        if let free = memory["free_pct"].double {
            let least = memory["min_free_pct"].double ?? 0
            readings.append(HealthReading(
                id: "memory", title: "Memory", value: "\(Int(free.rounded()))% free",
                limit: "builds wait under \(Int(least))% free",
                share: (100 - free) / max(1, 100 - least), level: Self.memoryLevel(free: free, least: least)))
        }
        if let swap = memory["swap_used_bytes"].double, let most = memory["max_swap_bytes"].double {
            readings.append(HealthReading(
                id: "swap", title: "Swap", value: Self.bytes(swap),
                limit: "counts past \(Self.bytes(most)) while memory is short",
                share: most > 0 ? swap / most : nil, level: swap > most ? .near : .calm))
        }
        let load = json["load"]
        if let now = load["one_minute"].double, let most = load["max"].double {
            readings.append(HealthReading(
                id: "load", title: "Load", value: String(format: "%.1f", now),
                limit: "builds wait past \(Int(most))",
                share: most > 0 ? now / most : nil, level: Self.loadLevel(now, max: most)))
        }
        let stop = json["weekly_stop_pct"].double ?? 100
        for account in json["accounts"].array {
            let pct = account["pct"].double ?? 0
            let folder = account["account"].string ?? ""
            let stale = !account["fresh"].bool
            readings.append(HealthReading(
                id: "account:\(folder)", title: PlainWords.account(folder, people: people),
                value: "\(Int(pct.rounded()))% this week" + (stale ? ", read a while ago" : ""),
                limit: "loom stops starting work on it at \(Int(stop))%",
                share: pct / 100, level: stale ? .calm : Self.accountLevel(pct, stop: stop)))
        }
        let heavy = json["heavy"]
        if let held = heavy["held"].int, let slots = heavy["slots"].int {
            readings.append(HealthReading(
                id: "heavy", title: "Heavy runs", value: "\(held) of \(slots)",
                limit: "\(slots) run at once; more wait for a slot", share: slots > 0 ? Double(held) / Double(slots) : nil,
                level: slots > 0 && held >= slots ? .near : .calm))
        }
        self.readings = readings
        idle = json["idle"].int ?? 0
        heavyOK = json["ok"].isNull ? true : json["ok"].bool
        why = json["why"].string ?? ""
    }

    static func diskLevel(free: Double, floor: Double) -> HealthLevel {
        if free < floor { return .over }
        return free < floor * diskNear ? .near : .calm
    }

    static func memoryLevel(free: Double, least: Double) -> HealthLevel {
        if free < least { return .over }
        return free < least + memoryNearPoints ? .near : .calm
    }

    static func loadLevel(_ load: Double, max: Double) -> HealthLevel {
        if load > max { return .over }
        return load > max * loadNear ? .near : .calm
    }

    static func accountLevel(_ pct: Double, stop: Double) -> HealthLevel {
        if pct >= stop { return .over }
        return pct >= stop - accountNearPoints ? .near : .calm
    }

    /// "3.7 GB", "640 MB": binary units, as Finder's disk sizes read in loom's limits.
    static func bytes(_ value: Double) -> String {
        let gib = value / 1_073_741_824
        if gib >= 10 { return "\(Int(gib.rounded())) GB" }
        if gib >= 1 { return String(format: "%.1f GB", gib) }
        return "\(Int((value / 1_048_576).rounded())) MB"
    }
}
