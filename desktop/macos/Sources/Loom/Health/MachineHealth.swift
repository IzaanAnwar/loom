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
    /// The value alone, for the one-line summary of a calm Mac.
    let short: String
    /// What the limit is, in words: "builds wait under 10 GB".
    let limit: String
    /// How much of the limit is used, 0 to 1 and past it; nil for a reading with no meter.
    let share: Double?
    let level: HealthLevel

    /// The whole reading as one sentence, for VoiceOver and the tooltip.
    var sentence: String { "\(title): \(value), \(level.word). \(limit.prefix(1).uppercased() + limit.dropFirst())." }
}

/// The strip's facts from loom's `health.get`. Whether a reading is over its limit is loom's own check (the one that
/// holds heavy runs back); the app only adds a near band before it, so the owner can act while it is still cheap.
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
    /// The other readings in one quiet line, for a Mac with nothing near a limit.
    var summary: String {
        readings.map { "\($0.title) \($0.short)" }.joined(separator: " · ")
    }

    var level: HealthLevel { readings.map(\.level).max() ?? .calm }
    /// The reading most in need of attention, when one is.
    var worst: HealthReading? { readings.filter { $0.level > .calm }.max { $0.level < $1.level } }
    var disk: HealthReading? { readings.first { $0.id == "disk" } }

    /// On the main actor: an account's name comes from the app's plain words.
    @MainActor init(_ json: JSON, people: [String: String] = [:]) {
        var readings: [HealthReading] = []
        // loom's check per reading; an older loom sends none, and then the app's own limits stand in.
        var checks: [String: JSON] = [:]
        for check in json["checks"].array { if let name = check["name"].string { checks[name] = check } }
        let over = { (name: String, own: Bool) -> Bool in checks[name].map { !$0["ok"].bool } ?? own }
        let disk = json["disk"]
        let floor = disk["floor_bytes"].double ?? 0
        diskFree = disk["free_bytes"].double
        diskFloor = floor
        if let free = diskFree {
            // loom prices the next build, and any going, against free disk: over the floor can still mean it waits.
            let reserved = over("disk", false) && free >= floor
            let because = checks["disk"]?["text"].string
                ?? "free disk less what the builds need, this one included, falls under \(Self.bytes(floor))"
            readings.append(HealthReading(
                id: "disk", title: "Disk", value: "\(Self.bytes(free)) free", short: "\(Self.bytes(free)) free",
                limit: reserved ? because : "builds wait under \(Self.bytes(floor))",
                share: free > 0 ? min(2, floor / free) : 2,
                level: Self.level(over: over("disk", free < floor), near: free < floor * Self.diskNear)))
        }
        let memory = json["memory"]
        if let free = memory["free_pct"].double {
            let least = memory["min_free_pct"].double ?? 0
            readings.append(HealthReading(
                id: "memory", title: "Memory", value: "\(Int(free.rounded()))% free", short: "\(Int(free.rounded()))% free",
                limit: "builds wait under \(Int(least))% free",
                share: (100 - free) / max(1, 100 - least),
                level: Self.level(over: over("memory", free < least), near: free < least + Self.memoryNearPoints)))
        }
        if let swap = memory["swap_used_bytes"].double, let most = memory["max_swap_bytes"].double {
            readings.append(HealthReading(
                id: "swap", title: "Swap", value: "\(Self.bytes(swap)) of \(Self.bytes(most))", short: Self.bytes(swap),
                limit: "builds wait past \(Self.bytes(most)) while memory is short",
                share: most > 0 ? swap / most : nil, level: Self.level(over: over("swap", false), near: swap > most)))
        }
        let load = json["load"]
        if let now = load["one_minute"].double, let set = load["max"].double {
            // With a heavy run going, loom holds a second one to the core count: its check names the limit in force.
            let most = checks["load"]?["limit"].double ?? set
            let limit = most.rounded() == most ? "\(Int(most))" : String(format: "%.1f", most)
            readings.append(HealthReading(
                id: "load", title: "Load", value: String(format: "%.1f of %@", now, limit), short: String(format: "%.1f", now),
                limit: "builds wait past \(limit)",
                share: most > 0 ? now / most : nil,
                level: Self.level(over: over("load", now > most), near: now > most * Self.loadNear)))
        }
        let stop = json["weekly_stop_pct"].double ?? 100
        for account in json["accounts"].array {
            let pct = account["pct"].double ?? 0
            let folder = account["account"].string ?? ""
            let stale = !account["fresh"].bool
            // An account at its stop is full, as Capacity shows it (orange): loom starts nothing new on it.
            let stopped = account["stopped"].bool || (!stale && pct >= stop)
            let level = stopped ? .near : stale ? .calm : min(.near, Self.accountLevel(pct, stop: stop))
            readings.append(HealthReading(
                id: "account:\(folder)", title: PlainWords.account(folder, people: people),
                value: "\(Int(pct.rounded()))% this week" + (stopped ? ", stopped" : stale ? ", read a while ago" : ""),
                short: "\(Int(pct.rounded()))%",
                limit: "loom stops starting work on it at \(Int(stop))%",
                share: pct / 100, level: level))
        }
        let heavy = json["heavy"]
        if let held = heavy["held"].int, let slots = heavy["slots"].int {
            readings.append(HealthReading(
                id: "heavy", title: "Heavy runs", value: "\(held) of \(slots)", short: "\(held) of \(slots)",
                limit: "\(slots) run at once; more wait for a slot", share: slots > 0 ? Double(held) / Double(slots) : nil,
                level: slots > 0 && held >= slots ? .near : .calm))
        }
        self.readings = readings
        idle = json["idle"].int ?? 0
        heavyOK = json["ok"].isNull ? true : json["ok"].bool
        why = json["why"].string ?? ""
    }

    /// Over when loom's check fails, near inside the app's band, calm otherwise.
    static func level(over: Bool, near: Bool) -> HealthLevel { over ? .over : near ? .near : .calm }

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

    /// "3.7 GB", "640 MB": decimal units, as Finder and `loom clean` show sizes.
    static func bytes(_ value: Double) -> String {
        let gb = value / 1e9
        if gb >= 10 { return "\(Int(gb.rounded())) GB" }
        if gb >= 0.1 { return String(format: "%.1f GB", gb) }
        return "\(Int((value / 1e6).rounded())) MB"
    }
}
