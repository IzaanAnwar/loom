import Foundation
import Testing
@testable import Loom

/// The Full throttle switch's words and acts, and the Settings rows loom's registry becomes.
@MainActor @Suite struct SettingsAndThrottleTests {
    private static var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Kolkata")!
        calendar.locale = Locale(identifier: "en_GB")
        return calendar
    }

    private static let now = try! Date("2026-12-25T18:00:00+05:30", strategy: .iso8601)

    private static func json(_ text: String) throws -> JSON {
        try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
    }

    @Test func offSaysSoInWordsAndOffersTurnOn() {
        let off = ThrottleState(nil)
        #expect(!off.isOn && ThrottleState(.null) == off)
        #expect(off.title(now: Self.now, calendar: Self.calendar) == "Full throttle")
        #expect(off.left(now: Self.now) == nil)
        #expect(off.spoken(now: Self.now, calendar: Self.calendar) == "Off. Agents ask you before merging.")
        #expect(ThrottleState.offLine.hasPrefix("Off. Turn it on to let agents"), "off reads as off")
        let reported = ThrottleState(["on": false, "reach": ["logins": ["sam"], "from": "setting", "covers": ["sam/app"], "misses": []]])
        #expect(!reported.isOn && reported.reach.warning == nil, "it would cover a repo, so nothing to warn about")
    }

    @Test func whileOnItSpeaksOfTheLoginsItWasTurnedOnFor() {
        let until = "2026-12-25T21:30:00Z"
        // Turned on for logins that cover nothing; the owner has since saved ones that would.
        let stale = ThrottleState(["on": true, "until": .string(until), "line": "Agents merge.",
                                   "reach": ["logins": ["sam-work"], "from": "setting", "covers": [], "misses": ["sam/app"],
                                             "pending_logins": ["sam", "sam-work"]]])
        #expect(stale.notice == "Full throttle is on for sam-work, which covers none of your repos. Your logins are now sam and sam-work.")
        #expect(stale.offersNewLogins && stale.untilText == until)
        let again = OwnerAct.fullThrottleAgain(until: until)
        #expect(again.operation == .throttleOn && again.args == ["until": .string(until)], "same end, new logins")
        #expect(stale.reach.inForce == nil && stale.reach.current == ["sam", "sam-work"])
        // The other way: it covers the repo, and the logins changed away since.
        let away = ThrottleState(["on": true, "until": .string(until),
                                  "reach": ["logins": ["sam"], "from": "self", "covers": ["sam/app"], "misses": [],
                                            "pending_logins": ["sam-work"]]])
        #expect(away.notice == "Full throttle is on for sam. Your logins are now sam-work.", "no false no-effect warning")
        #expect(away.reach.inForce == "Empty, so loom uses sam-work from [self] in loom.toml")
        // On and covering nothing, with no newer logins: add them first.
        let nothing = ThrottleState(["on": true, "until": .string(until),
                                     "reach": ["logins": ["sam-work"], "from": "self", "covers": [], "misses": ["sam/app"]]])
        #expect(nothing.notice?.hasPrefix("Full throttle is on for sam-work, which covers none of your repos.") == true)
        #expect(!nothing.offersNewLogins)
        let fine = ThrottleState(["on": true, "until": .string(until),
                                  "reach": ["logins": ["sam"], "from": "setting", "covers": ["sam/app"], "misses": []]])
        #expect(fine.notice == nil)
    }

    @Test func itCoversTheOrganisationsOfTheLoginsAndNamesThem() {
        let reach = ThrottleReach(["logins": ["sam", "sam-work"], "from": "setting", "orgs": ["acme"],
                                   "covers": ["acme/site", "sam/app", "sam/loom"], "misses": [],
                                   "memberships": [["login": "sam-work", "checked_at": "2026-12-25T10:00:00Z",
                                                    "orgs": [["name": "acme", "on": true], ["name": "games", "on": false]]],
                                                   ["login": "sam", "checked_at": .null, "orgs": []]]])
        #expect(reach.reposCovered == "3 repos in sam, sam-work and acme")
        #expect(reach.memberships.map(\.login) == ["sam-work", "sam"])
        #expect(reach.memberships[0].orgs == [ThrottleOrg(name: "acme", on: true), ThrottleOrg(name: "games", on: false)])
        #expect(reach.memberships[1].unchecked && ThrottleOrgs.detail(reach.memberships[1]).hasPrefix("loom asks GitHub"))
        #expect(ThrottleOrgs.skipList(["games"], "acme", on: false) == ["games", "acme"])
        #expect(ThrottleOrgs.skipList(["games", "ACME"], "acme", on: true) == ["games"])
        // On, with an organisation joined since: Use My New Logins picks it up.
        let joined = ThrottleState(["on": true, "until": "2026-12-25T21:30:00Z",
                                    "reach": ["logins": ["sam"], "from": "setting", "orgs": [], "covers": ["sam/app"],
                                              "misses": ["acme/site"], "pending_orgs": ["acme"]]])
        #expect(joined.offersNewLogins)
        #expect(joined.notice == "Full throttle is on for sam. Your logins’ organisations are now acme.")
    }

    @Test func aThrottleThatWouldCoverNothingSaysSoAndWhere() {
        let reach = ThrottleReach(["logins": ["sam-work"], "from": "self", "covers": [],
                                   "misses": ["sam/loom", "sam/app", "acme/site"]])
        #expect(reach.coversNothing)
        #expect(reach.warning == "Full throttle has no effect until you add your GitHub logins: none of your repos are under sam-work.")
        #expect(reach.hint == "Add your GitHub logins; the organisations they belong to count too.", "names no org")
        #expect(FullThrottleSwitch.turnOnHelp(reach).hasPrefix("Add your GitHub logins first"))
        #expect(reach.inForce == "Empty, so loom uses sam-work from [self] in loom.toml", "the value in force, not Not set")
        let state = ThrottleState(["on": false, "reach": ["logins": ["sam-work"], "from": "self", "covers": [], "misses": ["acme/site"]]])
        #expect(state.spoken(now: Self.now).hasSuffix("none of your repos are under sam-work."), "VoiceOver hears it too")
        let noRepos = ThrottleReach(["logins": ["sam"], "from": "setting", "covers": [], "misses": []])
        #expect(noRepos.warning?.contains("until loom follows a repo") == true && noRepos.inForce == nil)
        #expect(noRepos.hint == nil && FullThrottleSwitch.turnOnHelp(noRepos).hasPrefix("loom follows no repo yet"))
        #expect(!ThrottleReach(.null).coversNothing, "an older core says nothing, so nothing is claimed")
        let unknown = ThrottleReach(["logins": [], "from": "self", "covers": [], "misses": ["acme/site"]])
        #expect(unknown.warning?.hasSuffix("under no login loom knows.") == true)
    }

    @Test func onSaysUntilWhenAndTheTimeLeft() throws {
        let on = ThrottleState(try Self.json(#"{"line": "Agents merge.", "until": "2026-12-25T16:00:00Z"}"#))
        #expect(on.isOn && on.line == "Agents merge.", "an older core's line alone means on")
        #expect(on.title(now: Self.now, calendar: Self.calendar) == "Full throttle until 21:30")
        #expect(on.left(now: Self.now) == "3 h 30 min left")
        #expect(on.spoken(now: Self.now, calendar: Self.calendar) == "On, until 21:30, 3 h 30 min left.")
        let later = ThrottleState(try Self.json(#"{"line": "x", "until": "2026-12-27T12:30:00Z"}"#))
        #expect(later.title(now: Self.now, calendar: Self.calendar) == "Full throttle until 27 Dec, 18:00")
        #expect(later.left(now: Self.now) == "2 d left")
        #expect(ThrottleState(try Self.json(#"{"line": "x"}"#)).title(now: Self.now) == "Full throttle is on")
    }

    @Test func eachSpanSendsLoomsDurationWithinItsLongest() {
        #expect(ThrottleSpan.allCases.map(\.rawValue) == ["4h", "12h", "24h", "7d"], "7 days is loom's longest")
        #expect(ThrottleSpan.week.title == "For 7 Days (Longest)", "says what it does")
        #expect(OwnerAct.fullThrottle(.twelveHours).operation == .throttleOn)
        #expect(OwnerAct.fullThrottle(.twelveHours).args == ["for": "12h"])
        #expect(OwnerAct.fullThrottleOff.operation == .throttleOff && OwnerAct.fullThrottleOff.args == [:])
    }

    /// The acts send only fields loom's contract example has.
    @Test func throttleActsFitLoomsContract() throws {
        let url = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appending(path: "loom/fixtures/contract/page-args.json")
        let contract = try JSONDecoder().decode(JSON.self, from: Data(contentsOf: url))
        for act in [OwnerAct.fullThrottle(.day), .fullThrottleOff] {
            let example = contract[act.operation.rawValue]
            #expect(!example.isNull, "\(act.operation) is in the contract")
            for key in act.args.object.keys { #expect(!example[key].isNull, "\(act.operation) takes \(key)") }
        }
    }

    @Test func aRowSaysItsDefaultAndWhoChangedIt() throws {
        let set = SettingRowModel(try Self.json(#"""
            {"key": "room.page", "kind": "count", "value": "40", "default": "50", "about": "Messages per page",
             "from": "set", "set_by": "sam", "set_at": "2026-12-25T08:32:00Z", "why": "fewer", "needs_proof": false}
            """#))
        #expect(set.title == "Messages per page in Room", "the app's plain words")
        #expect(set.defaultLine == "Default: 50")
        #expect(set.changedLine(now: Self.now, calendar: Self.calendar) == "Changed by sam, 14:02: fewer · Default: 50")
        #expect(set.resetTitle == "Reset to 50")
        #expect(set.spokenValue == "40, changed from the default")
        #expect(set.section == .agents)
        let plain = SettingRowModel(try Self.json(#"{"key": "room.page", "kind": "count", "value": "50", "default": "50", "from": "default"}"#))
        #expect(plain.changedLine() == nil && plain.spokenValue == "50, the default", "a row at its default says no more")
    }

    @Test func aFlagSwitchesWithLoomsOnAndOff() throws {
        let flag = SettingRowModel(try Self.json(#"{"key": "team.asks", "kind": "flag", "value": "off", "default": "on", "from": "set"}"#))
        #expect(!flag.isOn && flag.spokenValue == "Off, changed from the default")
        #expect(SettingRowModel.flagValue(true) == "on" && SettingRowModel.flagValue(false) == "off", "loom refuses true and false")
        #expect(flag.section == .team)
    }

    @Test func aListReadsSpacedAndSavesTrimmed() throws {
        let list = SettingRowModel(try Self.json(#"{"key": "cockpit.distinct_words", "kind": "list", "value": "qa,prod", "default": "qa,prod,dev"}"#))
        #expect(list.shownValue == "qa, prod" && list.defaultLine == "Default: qa, prod, dev")
        #expect(list.stored(" qa , prod,, staging ") == "qa,prod,staging")
        let grant = SettingRowModel(try Self.json(#"{"key": "merge.agent_repos", "kind": "list", "value": "acme/app@1127797815,acme/loom@14496#b01c4af"}"#))
        #expect(grant.shownValue == "acme/app, acme/loom", "names only; loom keeps the ids")
        #expect(grant.editsAsList && grant.entries == ["acme/app", "acme/loom"])
        #expect(grant.matches("acme/loom"), "search finds a row by what it holds")
        let logins = SettingRowModel(["key": "self.github_logins", "kind": "text", "value": "sam, sam-work"])
        #expect(logins.editsAsList && logins.entries == ["sam", "sam-work"], "the logins are a list too")
        #expect(SettingList.adding("qa, dev ,qa", to: ["qa", "prod"]) == ["qa", "prod", "dev"], "each new one once")
        #expect(SettingList.joined(["qa", "prod"]) == "qa,prod")
    }

    @Test func everyKeyHasASectionAndNewOnesLandInAdvanced() {
        #expect(SettingsSection.of(key: "self.github_logins") == .autonomy)
        #expect(SettingsSection.of(key: "principles.no_self_limits") == .autonomy)
        #expect(SettingsSection.of(key: "merge.local_proof_repos") == .autonomy)
        #expect(SettingsSection.of(key: "capacity.laptop_builders") == .machine)
        #expect(SettingsSection.of(key: "owner.unlock_for") == .sessions)
        #expect(SettingsSection.of(key: "cockpit.away_after") == .sessions)
        #expect(SettingsSection.of(key: "cockpit.similar_pct") == .agents)
        #expect(SettingsSection.of(key: "sync.ci_settle") == .github)
        #expect(SettingsSection.of(key: "brand.new_setting") == .advanced, "a setting loom adds later still shows")
        let unknown = SettingRowModel(["key": "brand.new_setting", "kind": "duration", "about": "Something new"])
        #expect(unknown.title == "Brand new setting" && unknown.detail == "Something new", "loom's own words")
    }

    @Test func searchFindsASettingByAnyOfItsWords() throws {
        let row = SettingRowModel(try Self.json(#"{"key": "cockpit.away_after", "kind": "duration", "value": "20m"}"#))
        #expect(row.matches("away"))
        #expect(row.matches("AWAY terminal"), "every word, in any case")
        #expect(row.matches("cockpit.away"), "by its key too")
        #expect(!row.matches("away merge"))
        #expect(row.matches("  "), "no words match everything")
        #expect(SettingsPlace.all.contains { $0.title == "Full throttle" && $0.matches("throttle") })
        #expect(SettingsPlace.all.contains { $0.section == .machine && $0.matches("swap") })
    }

    @Test func registryRowsGroupByWhatTheyAreAbout() {
        let rows = ["delivery.reply_by", "session.terminal", "delivery.escalate_after"].map { SettingRowModel(["key": .string($0)]) }
        let groups = RegistryPane.groups(rows)
        #expect(groups.map(\.title) == ["Messages between agents", "Sessions"])
        #expect(groups[0].rows.map(\.key) == ["delivery.reply_by", "delivery.escalate_after"])
    }

    @Test func aLawSaysHowOftenItAnswered() throws {
        let law = try Self.json(#"{"id": "L-1", "label": "Naming", "uses": 1, "made_at": "2026-12-19T09:00:00Z"}"#)
        #expect(AutonomyPane.lawLine(law).hasPrefix("Answered 1 ask, made "))
        #expect(!AutonomyPane.lawLine(law).contains("Revoked"))
    }
}
