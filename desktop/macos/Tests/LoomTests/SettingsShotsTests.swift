import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Pictures of each Settings section and of Today's Full throttle bar, drawn off screen, for the owner's review.
/// Runs only when `SETTINGS_SHOTS` names the folder to write them to; `SETTINGS_SHOTS_LIST` may name a file holding
/// `loom setting list --json`, else a few stand-in settings are drawn.
@MainActor @Suite(.enabled(if: ProcessInfo.processInfo.environment["SETTINGS_SHOTS"] != nil), .serialized)
struct SettingsShotsTests {
    private let environment = ProcessInfo.processInfo.environment
    private var folder: URL { URL(filePath: environment["SETTINGS_SHOTS"] ?? NSTemporaryDirectory()) }

    private static let standIn: JSON = [
        ["key": "owner.unlock_for", "kind": "duration", "value": "8h", "default": "8h", "from": "default", "needs_proof": true],
        ["key": "self.github_logins", "kind": "text", "value": "sam, sam-work", "default": "", "from": "set", "set_by": "sam",
         "set_at": "2026-12-24T09:00:00Z", "needs_proof": true],
        ["key": "self.github_skip_orgs", "kind": "list", "value": "games-club", "default": "", "from": "set", "set_by": "sam",
         "set_at": "2026-12-25T09:00:00Z", "needs_proof": true],
        ["key": "decide.critical_only", "kind": "flag", "value": "on", "default": "on", "from": "default"],
        ["key": "merge.agent_repos", "kind": "list", "value": "app,tools", "default": "", "from": "set", "set_by": "sam",
         "set_at": "2026-12-23T12:00:00Z", "needs_proof": true],
        ["key": "principles.first_principles", "kind": "flag", "value": "on", "default": "off", "from": "set", "set_by": "sam"],
        ["key": "principles.no_self_limits", "kind": "flag", "value": "on", "default": "off", "from": "set", "set_by": "sam"],
        ["key": "capacity.laptop_builders", "kind": "count", "value": "0", "default": "0", "from": "default"],
        ["key": "clean.shared_keep_gb", "kind": "count", "value": "2", "default": "2", "from": "default"],
        ["key": "session.terminal", "kind": "text", "value": "", "default": "", "from": "default"],
        ["key": "cockpit.away_after", "kind": "duration", "value": "20m", "default": "20m", "from": "default"],
        ["key": "team.asks", "kind": "flag", "value": "on", "default": "on", "from": "default"],
        ["key": "team.secrets", "kind": "flag", "value": "off", "default": "on", "from": "set", "set_by": "sam"],
        ["key": "sync.gh_timeout", "kind": "duration", "value": "60s", "default": "60s", "from": "default"],
        ["key": "cockpit.distinct_words", "kind": "list", "value": "qa,prod,staging", "default": "qa,prod,staging", "from": "default"],
        ["key": "room.page", "kind": "count", "value": "50", "default": "50", "from": "default"],
    ]

    private static let info: JSON = [
        "config": "/Users/sam/code/app/loom.toml", "user_config": "/Users/sam/.config/loom/loom.toml", "version": "0.9.0",
        "guard": ["min_disk_gb": 8, "min_free_memory_pct": 15, "max_swap_gb": 4, "max_load_1m": 6, "wait": "20m"],
        "capacity": ["builders": .null, "builders_default": .null, "heavy": 2, "heavy_default": 2],
        "grant": .null, "yard": ["slots": 3, "used": 1, "spent": 40, "budget": 240],
    ]

    private func settings() throws -> JSON {
        guard let path = environment["SETTINGS_SHOTS_LIST"] else { return Self.standIn }
        return try JSONDecoder().decode(JSON.self, from: Data(contentsOf: URL(filePath: path)))
    }

    private func model(throttle: JSON) throws -> TodayModel {
        let model = TodayModel(client: SettingsStandIn(settings: try settings(), info: Self.info))
        model.shell.spaces = [Space(key: "app", repo: "sam/app", name: "app"), Space(key: "site", repo: "acme/site", name: "site")]
        model.snapshot = try JSONDecoder().decode(TodaySnapshot.self, from: JSONEncoder().encode([
            "date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
            "in_progress": [], "done_today": [], "warnings": [], "hidden": .null, "me": ["id": "sam", "name": "Sam"], "throttle": throttle,
            "presence": ["away": false], "cards": [],
        ] as JSON))
        let key = { (op: LoomOp) -> JSON in ["operation": .string(op.rawValue), "args": [:]] }
        model.answers[key(.settingsList)] = try settings()
        model.answers[key(.settingsGet)] = Self.info
        model.answers[key(.townLaws)] = [["id": "L-1", "label": "Naming questions", "kind": "routine:naming", "uses": 6,
                                          "made_at": "2026-12-20T10:00:00Z"]]
        return model
    }

    private static let reach: JSON = [
        "logins": ["sam", "sam-work"], "from": "setting", "orgs": ["acme"], "covers": ["acme/site", "sam/app"], "misses": [],
        "memberships": [["login": "sam", "checked_at": "2026-12-25T10:00:00Z", "orgs": []],
                        ["login": "sam-work", "checked_at": "2026-12-25T10:00:00Z",
                         "orgs": [["name": "acme", "on": true], ["name": "games-club", "on": false]]]]]
    private static let off: JSON = ["on": false, "reach": reach]
    private static let nowhere: JSON = ["on": false, "reach": ["logins": ["sam-work"], "from": "self", "covers": [], "misses": ["sam/app", "acme/site"]]]
    private static let staleLogins: JSON = [
        "on": true, "until": "2026-12-25T21:30:00Z", "line": "Agents merge.",
        "reach": ["logins": ["sam-work"], "from": "setting", "covers": [], "misses": ["sam/app", "acme/site"], "pending_logins": ["sam"]]]
    private static let on: JSON = [
        "on": true, "reach": reach,
        "line": "Agents merge their own ready PRs and deploy to QA in repos under sam, sam-work and acme without asking you. Prod, money, secrets, deletes, access and failing checks still wait for you.",
        "until": .string(Date().addingTimeInterval(4 * 3600 + 600).formatted(.iso8601)),
    ]

    private func shoot(_ view: some View, _ name: String, width: CGFloat, height: CGFloat, dark: Bool) throws {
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
        try png.write(to: folder.appending(path: "\(name)\(dark ? "-dark" : "").png"))
        window.contentView = nil
    }

    @Test(arguments: [false, true]) func eachSection(dark: Bool) throws {
        let model = try model(throttle: Self.on)
        let stored = UserDefaults.standard.string(forKey: Preference.settingsPane.rawValue)
        defer { UserDefaults.standard.set(stored, forKey: Preference.settingsPane.rawValue) }
        for section in SettingsSection.allCases {
            UserDefaults.standard.set(section.rawValue, forKey: Preference.settingsPane.rawValue)
            try shoot(SettingsView(model: model), "settings-\(section.rawValue)", width: 1000, height: 1100, dark: dark)
        }
    }

    @Test(arguments: [false, true]) func todaysBar(dark: Bool) throws {
        try shoot(ThrottleBar(model: try model(throttle: Self.off)).padding(.top, 20), "today-throttle-off", width: 900, height: 90, dark: dark)
        try shoot(ThrottleBar(model: try model(throttle: Self.on)).padding(.top, 20), "today-throttle-on", width: 900, height: 90, dark: dark)
        try shoot(ThrottleBar(model: try model(throttle: Self.nowhere)).padding(.top, 20), "today-throttle-covers-nothing",
                  width: 900, height: 170, dark: dark)
        try shoot(ThrottleBar(model: try model(throttle: Self.staleLogins)).padding(.top, 20), "today-throttle-new-logins",
                  width: 900, height: 170, dark: dark)
    }

    @Test(arguments: [false, true]) func autonomyOrganisations(dark: Bool) throws {
        let model = try model(throttle: Self.on)
        let stored = UserDefaults.standard.string(forKey: Preference.settingsPane.rawValue)
        defer { UserDefaults.standard.set(stored, forKey: Preference.settingsPane.rawValue) }
        UserDefaults.standard.set(SettingsSection.autonomy.rawValue, forKey: Preference.settingsPane.rawValue)
        try shoot(SettingsView(model: model), "settings-autonomy-orgs", width: 1000, height: 900, dark: dark)
    }

    @Test(arguments: [false, true]) func autonomyWhenItWouldCoverNothing(dark: Bool) throws {
        let model = try model(throttle: Self.nowhere)
        let stored = UserDefaults.standard.string(forKey: Preference.settingsPane.rawValue)
        defer { UserDefaults.standard.set(stored, forKey: Preference.settingsPane.rawValue) }
        UserDefaults.standard.set(SettingsSection.autonomy.rawValue, forKey: Preference.settingsPane.rawValue)
        try shoot(SettingsView(model: model), "settings-autonomy-covers-nothing", width: 1000, height: 700, dark: dark)
    }
}

/// loom's answers for the Settings window's reads: its settings, its setup, its laws and a signed-in GitHub.
private actor SettingsStandIn: LoomCalls {
    let settings: JSON
    let info: JSON

    init(settings: JSON, info: JSON) {
        self.settings = settings
        self.info = info
    }

    func call<T: Decodable & Sendable, Args: Encodable & Sendable>(_ op: LoomOp, arguments: Args) throws -> T {
        let answer: JSON
        switch op {
        case .settingsList: answer = settings
        case .settingsGet: answer = info
        case .townLaws: answer = [["id": "L-1", "label": "Naming questions", "kind": "routine:naming", "uses": 6, "made_at": "2026-12-20T10:00:00Z"]]
        case .githubStatus:
            answer = ["host": "github.com", "via": "api", "login": "sam", "error": .null, "client_id_set": true, "repos": ["sam/app", "acme/site"]]
        case .githubRepos:
            answer = [["full_name": "sam/app", "private": true, "archived": false, "key": "app"],
                      ["full_name": "acme/site", "private": false, "archived": false, "key": "site"],
                      ["full_name": "sam/notes", "private": true, "archived": false, "key": .null]]
        default: throw StandInRefusal(op: op)
        }
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(answer))
    }

    func poll(after cursor: Int64) throws -> ChangePage { throw StandInRefusal(op: .changesPoll) }
}

