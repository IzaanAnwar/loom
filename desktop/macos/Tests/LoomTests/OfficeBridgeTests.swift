import Foundation
import Testing
@testable import Loom

/// The Room page asks loom for the town and the room through the `room` message handler: only the town's and the
/// office's operations and `room.open` go through, each with loom's own argument shape and limits, and the answer goes
/// back as JSON text.
@Suite struct OfficeBridgeTests {
    typealias Body = [String: Any]

    private func call(_ body: Body) throws -> OfficeCall { try OfficeBridge.read(body) }

    private func read(_ body: Any) -> Result<OfficeCall, OfficeRefusal> {
        do { return .success(try OfficeBridge.read(body)) } catch { return .failure(error) }
    }

    private func refused(_ body: Body) -> String? {
        if case .failure(let refusal) = read(body) { return refusal.message }
        return nil
    }

    @Test func readsEachOperation() throws {
        #expect(try call(["id": 1, "op": "room.snapshot", "args": Body()]) == OfficeCall(id: 1, op: .snapshot, args: [:]))
        #expect(try call(["id": 2, "op": "room.snapshot"]).op == .snapshot)
        #expect(try call(["id": 3, "op": "room.events", "args": ["since_seq": 41]]).args == ["since_seq": 41])
        #expect(try call(["id": 4, "op": "room.events", "args": ["since_seq": 0, "limit": 500] as Body]).args == ["since_seq": 0, "limit": 500])
        #expect(try call(["id": 5, "op": "room.desk.pin", "args": ["session": "Kai", "x": 6.6, "z": -13.2] as Body]).args
            == ["session": "Kai", "x": 6.6, "z": -13.2])
        #expect(try call(["id": 6, "op": "room.desk.unpin", "args": ["session": "Kai"]]).op == .unpin)
        #expect(try call(["id": 7, "op": "room.desk.hold", "args": ["secs": 60]]).args == ["secs": 60])
        #expect(try call(["id": 0, "op": "room.open", "args": ["session": "s-1"]]).op == .open)
    }

    @Test func readsTheTownsSettings() throws {
        #expect(try call(["id": 1, "op": "town.prefs.set", "args": ["look": "smooth", "tier": "low", "ambient": "off"]]).args
            == ["look": "smooth", "tier": "low", "ambient": "off"])
        #expect(try call(["id": 2, "op": "town.prefs.set", "args": ["tier": "auto"]]).args == ["tier": "auto"])
        #expect(refused(["id": 3, "op": "town.prefs.set", "args": ["tier": "ultra"]]) == "town.prefs.set: tier is one of auto, balanced, high, low")
        #expect(refused(["id": 4, "op": "town.prefs.set", "args": ["look": 1]]) != nil)
        #expect(refused(["id": 5, "op": "town.prefs.set", "args": Body()]) == "town.prefs.set: a setting is needed")
        #expect(refused(["id": 6, "op": "town.prefs.set", "args": ["theme": "dark"]]) == "town.prefs.set: unknown argument theme")
        #expect(!OfficeOp.prefs.writes)
    }

    @Test func keepsTheSettingsInThePreferences() throws {
        let store = try #require(UserDefaults(suiteName: "office-prefs-\(UUID().uuidString)"))
        #expect(OfficePrefs(store: store) == OfficePrefs())
        OfficePrefs.keep(["look": "smooth", "tier": "high"], in: store)
        let kept = OfficePrefs(store: store)
        #expect(kept.values == ["look": "smooth", "tier": "high", "ambient": "attended"])
        // a value the app no longer knows reads as the default
        store.set("neon", forKey: "town.look")
        #expect(OfficePrefs(store: store).values["look"] == "blocks")
    }

    @Test func onlyTheOwnersWritesReadAgain() {
        #expect(OfficeOp.allCases.filter(\.writes) == [.pin, .unpin, .hold, .homePin, .homeUnpin, .homeHold, .say, .lawMake, .lawRevoke, .answer])
    }

    @Test func eachLoomCallGoesOutUnderItsOwnName() {
        for op in OfficeOp.allCases {
            if let loom = op.loom {
                #expect(loom.rawValue == op.rawValue)
            } else {
                #expect([OfficeOp.open, .prefs, .reopen, .clear, .escape, .picked].contains(op))
            }
        }
    }

    @Test func anEscTheTownLeftCarriesNothing() throws {
        #expect(try call(["id": 9, "op": "town.escape"]) == OfficeCall(id: 9, op: .escape, args: [:]))
        #expect(refused(["id": 9, "op": "town.escape", "args": ["key": "x"]]) == "town.escape: unknown argument key")
    }

    @Test func thePickedResidentsFactsHeadTheDock() throws {
        let facts: Body = [
            "resident": "s_abc", "session": "abc", "name": "Kai", "about": "Session in pki-infra", "state": "busy",
            "now": "reading the plan · 2 min ago", "work": "PKI-412", "needs": 6, "lead": ["id": "s_lead", "name": "Haru"],
            "helpers": [["id": "s_abc/ilse0", "name": "Ilse", "role": "reviewer", "state": "busy"]], "pinned": true,
        ]
        let picked = try call(["id": 0, "op": "town.picked", "args": facts])
        guard case .object(let args) = picked.args, case .success(let pick?) = TownPick.read(args) else {
            Issue.record("the facts did not read back")
            return
        }
        #expect(pick.session == "abc" && pick.needs == 6 && pick.lead?.name == "Haru" && pick.pinned)
        #expect(pick.helpers == [TownPick.Helper(id: "s_abc/ilse0", name: "Ilse", role: "reviewer", state: "busy")])
        // nothing picked: no arguments
        #expect(try call(["id": 0, "op": "town.picked"]) == OfficeCall(id: 0, op: .picked, args: [:]))
        if case .success(let none) = TownPick.read([:]) { #expect(none == nil) } else { Issue.record("an empty pick is nothing picked") }
        var odd = facts
        odd["script"] = "x"
        #expect(refused(["id": 0, "op": "town.picked", "args": odd]) == "town.picked: unknown argument script")
        odd = facts
        odd["needs"] = -1
        #expect(refused(["id": 0, "op": "town.picked", "args": odd]) == "town.picked: needs is a count")
        odd = facts
        odd["helpers"] = [["id": "x"]]
        #expect(refused(["id": 0, "op": "town.picked", "args": odd]) == "town.picked: each helper is {id, name, role, state}")
        odd = facts
        odd.removeValue(forKey: "session")
        #expect(refused(["id": 0, "op": "town.picked", "args": odd]) == "town.picked: a picked resident has its resident, session, name, about, state and now")
    }

    @Test func readsTheTownsOperations() throws {
        #expect(try call(["id": 1, "op": "town.snapshot"]) == OfficeCall(id: 1, op: .town, args: [:]))
        #expect(try call(["id": 2, "op": "town.hold", "args": ["secs": 0]]).args == ["secs": 0])
        #expect(try call(["id": 3, "op": "town.pin", "args": ["resident": "s-kai", "district": "loom", "x": -38.25, "z": -14] as Body]).args
            == ["resident": "s-kai", "district": "loom", "x": -38.25, "z": -14])
        #expect(try call(["id": 4, "op": "town.unpin", "args": ["resident": "s-kai"]]).op == .homeUnpin)
        let ticked: Body = ["epoch": "e1", "seq": 41, "tick": 9, "v": 1]
        #expect(try call(["id": 5, "op": "town.next", "args": ["cursor": ticked]]).args == ["cursor": ["epoch": "e1", "seq": 41, "tick": 9, "v": 1]])
    }

    @Test func readsLettersLawsPlaquesAndTheYard() throws {
        #expect(try call(["id": 1, "op": "town.route", "args": ["to": "a_ag-1"]]).args == ["to": "a_ag-1"])
        #expect(try call(["id": 2, "op": "town.say", "args": ["to": "a_ag-1", "text": "check it"]]).args == ["to": "a_ag-1", "text": "check it"])
        #expect(try call(["id": 3, "op": "town.say", "args": ["to": "a_ag-1", "text": "yes", "reply_to": "M-4"]]).args["reply_to"] == "M-4")
        #expect(try call(["id": 4, "op": "town.receipts", "args": ["letter": "M-4"]]).op == .receipts)
        #expect(try call(["id": 5, "op": "town.plaque", "args": ["resident": "a_ag-1"]]).op == .plaque)
        #expect(try call(["id": 6, "op": "town.laws"]).op == .laws)
        #expect(try call(["id": 7, "op": "town.law.make", "args": ["kind": "config:guard.min_disk_gb"]]).args == ["kind": "config:guard.min_disk_gb"])
        #expect(try call(["id": 8, "op": "town.law.make", "args": ["kind": "config:gh.repos@weftco", "from": ["D-12", "D-13"]] as Body]).args
            == ["kind": "config:gh.repos@weftco", "from": ["D-12", "D-13"]])
        #expect(try call(["id": 9, "op": "town.law.revoke", "args": ["law": "L-1"]]).args == ["law": "L-1"])
        #expect(try call(["id": 10, "op": "town.yard"]).op == .yard)
    }

    /// The door reads Needs you as Today does and answers an ask with one of its options.
    @Test func theDoorReadsAndAnswersNeedsYou() throws {
        #expect(try call(["id": 1, "op": "needs_you.get"]) == OfficeCall(id: 1, op: .needs, args: [:]))
        #expect(try call(["id": 2, "op": "town.answer", "args": ["id": "D-12", "answer": "yes"]]).args == ["id": "D-12", "answer": "yes"])
        #expect(refused(["id": 3, "op": "needs_you.get", "args": ["all": true]]) == "needs_you.get: unknown argument all")
        #expect(refused(["id": 4, "op": "town.answer", "args": ["id": "D-12"]]) == "town.answer: the answer is 1 to 4000 characters")
        #expect(refused(["id": 5, "op": "town.answer", "args": ["id": "D-12", "answer": "yes", "touch_id": false] as Body]) == "town.answer: unknown argument touch_id")
    }

    @Test func holdsTheLettersAndLawsShapes() {
        #expect(refused(["id": 1, "op": "town.say", "args": ["to": "a_ag-1", "text": ""]]) == "town.say: the letter is 1 to 4000 characters")
        #expect(refused(["id": 1, "op": "town.say", "args": ["to": "a_ag-1", "text": String(repeating: "x", count: 4001)]]) != nil)
        #expect(refused(["id": 1, "op": "town.say", "args": ["text": "hi"]]) == "town.say: a recipient is needed")
        #expect(refused(["id": 1, "op": "town.say", "args": ["to": "a", "text": "hi", "kind": "ask"]]) == "town.say: unknown argument kind")
        #expect(refused(["id": 1, "op": "town.law.make", "args": ["kind": "x", "from": "D-1"] as Body]) == "town.law.make: from is a list of at most 50 ids")
        #expect(refused(["id": 1, "op": "town.law.make", "args": ["kind": "x", "from": Array(repeating: "D-1", count: 51)] as Body]) != nil)
        #expect(refused(["id": 1, "op": "town.law.make", "args": ["kind": "x", "from": [""]] as Body]) != nil)
        #expect(refused(["id": 1, "op": "town.law.revoke", "args": Body()]) == "town.law.revoke: a law id is needed")
        #expect(refused(["id": 1, "op": "town.yard", "args": ["all": true]]) == "town.yard: unknown argument all")
    }

    @Test func clearsOnlyWhatTheAppCarriesOut() throws {
        #expect(OfficeClear.read("decision.card", ["id": "D-12"]) == .success(.ask("D-12")))
        #expect(OfficeClear.read("work.get", ["id": "LM-12"]) == .success(.item("LM-12")))
        #expect(OfficeClear.read("work.get", ["id": "LM-12", "state": "done"]) == .failure(.init(why: "work.get takes the item's id")))
        #expect(OfficeClear.read("coord.get", [:]) == .success(.coordination))
        #expect(OfficeClear.read("settings.get", [:]) == .success(.settings))
        #expect(OfficeClear.read("needs_you.get", [:]) == .success(.needsYou))
        #expect(OfficeClear.read("capacity.set", ["builders": 7, "why": "queued"]) == .success(.builders(7, why: "queued")))
        #expect(OfficeClear.read("capacity.set", ["builders": 65]) == .failure(.init(why: "capacity.set takes builders, 1 to 64, and a why")))
        #expect(OfficeClear.read("capacity.set", ["builders": 7, "heavy": 9]) != .success(.builders(7, why: nil)))
        #expect(OfficeClear.read("decision.card", ["id": "D-12", "answer": "yes"]) == .failure(.init(why: "decision.card takes the ask's id")))
        #expect(OfficeClear.read("decision.answer", ["id": "D-12"]) == .failure(.init(why: "the town can't clear with decision.answer")))
        let call = try call(["id": 1, "op": "town.clear", "args": ["op": "decision.card", "args": ["id": "D-12"]] as Body])
        #expect(call.args == ["op": "decision.card", "args": ["id": "D-12"]])
        #expect(refused(["id": 1, "op": "town.clear", "args": ["op": "work.delete", "args": ["id": "X"]] as Body]) == "town.clear: the town can't clear with work.delete")
        #expect(refused(["id": 1, "op": "town.clear", "args": ["op": "coord.get", "args": "x"] as Body]) == "town.clear: a clear's arguments are an object")
    }

    @Test func holdsTheTownsShapes() {
        #expect(refused(["id": 1, "op": "town.snapshot", "args": ["all": true]]) == "town.snapshot: unknown argument all")
        #expect(refused(["id": 1, "op": "town.next", "args": Body()]) == "town.next: a cursor is needed")
        #expect(refused(["id": 1, "op": "town.next", "args": ["cursor": ["epoch": "e1", "seq": -1, "v": 1] as Body]]) != nil)
        #expect(refused(["id": 1, "op": "town.next", "args": ["cursor": ["epoch": "", "seq": 0, "v": 1] as Body]]) != nil)
        #expect(refused(["id": 1, "op": "town.next", "args": ["cursor": ["epoch": "e1", "seq": 0, "v": 1, "all": true] as Body]]) == "town.next: unknown cursor field all")
        #expect(refused(["id": 1, "op": "town.next", "args": ["cursor": ["epoch": "e1", "seq": 0.5, "v": 1] as Body]]) != nil)
        #expect(refused(["id": 1, "op": "town.next", "args": ["cursor": ["epoch": "e1", "seq": 0, "tick": -1, "v": 1] as Body]]) != nil)
        // the core's staleness check reads the tick, so a cursor without one is not the core's
        #expect(refused(["id": 1, "op": "town.next", "args": ["cursor": ["epoch": "e1", "seq": 41, "v": 1] as Body]]) == "town.next: the cursor is {epoch, seq, tick, v} as loom gave it")
        #expect(refused(["id": 1, "op": "town.hold", "args": ["secs": 601]]) == "town.hold: secs is 0 to 600")
        #expect(refused(["id": 1, "op": "town.pin", "args": ["resident": "s-kai", "x": 0, "z": 0] as Body]) == "town.pin: a district is needed")
        #expect(refused(["id": 1, "op": "town.pin", "args": ["resident": "s-kai", "district": "loom", "x": 0, "z": 250] as Body]) != nil)
        #expect(refused(["id": 1, "op": "town.pin", "args": ["resident": "s-kai", "district": String(repeating: "d", count: 65), "x": 0, "z": 0] as Body]) != nil)
        #expect(refused(["id": 1, "op": "town.pin", "args": ["resident": "s-kai", "district": "loom", "x": 0, "z": 0, "session": "Kai"] as Body]) == "town.pin: unknown argument session")
        #expect(refused(["id": 1, "op": "town.unpin", "args": ["resident": ""]]) == "town.unpin: a resident is needed")
    }

    @Test func keepsOneReadInFlight() {
        var flights = OfficeFlights()
        let first = flights.begin(.delta), second = flights.begin(.delta)
        #expect(first && !second)
        // another kind, and the owner's writes, are not held back
        let other = flights.begin(.events), pin = flights.begin(.homePin), pinAgain = flights.begin(.homePin)
        #expect(other && pin && pinAgain)
        flights.end(.delta)
        let after = flights.begin(.delta)
        #expect(after)
    }

    @Test func reloadsACrashedPageThreeTimesInTenMinutes() {
        var crashes = OfficeCrashes()
        let t0 = Date(timeIntervalSince1970: 1_000_000)
        let three = (0..<3).map { crashes.reload(at: t0.addingTimeInterval(Double($0) * 60)) }
        let fourth = crashes.reload(at: t0.addingTimeInterval(240))
        // ten minutes after the first crashes, the page may load again
        let later = crashes.reload(at: t0.addingTimeInterval(15 * 60))
        #expect(three == [true, true, true] && !fourth && later)
        crashes = OfficeCrashes()
        for i in 0..<4 { _ = crashes.reload(at: t0.addingTimeInterval(Double(i))) }
        crashes.reset()
        let afterReset = crashes.reload(at: t0.addingTimeInterval(5))
        #expect(afterReset)
    }

    @Test func aStoppedPageSaysSo() throws {
        #expect(OfficeFiles.page(night: false, reduced: false, stopped: true).absoluteString.hasSuffix("&stopped=1"))
        #expect(!OfficeFiles.page(night: false, reduced: false).absoluteString.contains("stopped"))
        #expect(try call(["id": 3, "op": "town.reopen"]).op == .reopen)
    }

    @Test func refusesOtherOperations() {
        #expect(refused(["id": 1, "op": "room.post", "args": ["text": "hi"]]) == "the office can't ask for room.post")
        #expect(refused(["id": 1, "op": "secret.open", "args": ["id": "S-1"]]) != nil)
        #expect(refused(["id": 1]) != nil)
        // the refusal still answers the call, so the page's promise settles
        if case .failure(let refusal) = read(["id": 9, "op": "work.delete"] as Body) { #expect(refusal.id == 9) } else { Issue.record("not refused") }
    }

    @Test func refusesACallWithoutAnId() {
        #expect(read(["op": "room.snapshot"] as Body) == .failure(OfficeRefusal(id: nil, message: "a call needs an id")))
        #expect(read(["id": -1, "op": "room.snapshot"] as Body) == .failure(OfficeRefusal(id: nil, message: "a call needs an id")))
        #expect(read(["id": 1.5, "op": "room.snapshot"] as Body) == .failure(OfficeRefusal(id: nil, message: "a call needs an id")))
        #expect(read("room.snapshot") == .failure(OfficeRefusal(id: nil, message: "not a call")))
    }

    @Test func refusesUnknownArguments() {
        #expect(refused(["id": 1, "op": "room.snapshot", "args": ["all": true]]) == "room.snapshot: unknown argument all")
        #expect(refused(["id": 1, "op": "room.desk.pin", "args": ["session": "Kai", "x": 0, "z": 0, "by": "Kai"] as Body]) == "room.desk.pin: unknown argument by")
        #expect(refused(["id": 1, "op": "room.events", "args": "since=0"]) == "room.events: arguments must be an object")
    }

    @Test func holdsLoomsLimits() {
        #expect(refused(["id": 1, "op": "room.events", "args": Body()]) != nil)
        #expect(refused(["id": 1, "op": "room.events", "args": ["since_seq": -1]]) != nil)
        #expect(refused(["id": 1, "op": "room.events", "args": ["since_seq": 0, "limit": 501] as Body]) == "room.events: limit is 1 to 500")
        #expect(refused(["id": 1, "op": "room.events", "args": ["since_seq": 0, "limit": 0] as Body]) != nil)
        #expect(refused(["id": 1, "op": "room.desk.hold", "args": ["secs": 601]]) == "room.desk.hold: secs is 1 to 600")
        #expect(refused(["id": 1, "op": "room.desk.hold", "args": ["secs": 0]]) != nil)
        #expect(refused(["id": 1, "op": "room.desk.pin", "args": ["session": "Kai", "x": 200.5, "z": 0] as Body]) != nil)
        #expect(refused(["id": 1, "op": "room.desk.pin", "args": ["session": "Kai", "x": "6.6", "z": 0] as Body]) != nil)
        #expect(refused(["id": 1, "op": "room.desk.pin", "args": ["session": "", "x": 0, "z": 0] as Body]) == "room.desk.pin: a session is needed")
        #expect(refused(["id": 1, "op": "room.desk.unpin", "args": ["session": String(repeating: "k", count: 201)]]) != nil)
    }

    @Test func answersAsJSONTextNeverScript() throws {
        let text = OfficeBridge.reply(id: 7, .value(["handle": "</script><script>alert(1)</script>", "line": "a\u{2028}b"]))
        let back = try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
        #expect(back["id"] == 7)
        #expect(back["ok"] == true)
        #expect(back["value"]["handle"] == "</script><script>alert(1)</script>")
        let failed = try JSONDecoder().decode(JSON.self, from: Data(OfficeBridge.reply(id: 8, .failure("only the owner moves desks")).utf8))
        #expect(failed == ["id": 8, "ok": false, "error": "only the owner moves desks"])
    }
}

/// The office's files come only from its folder in the app's resources.
@Suite struct OfficeFilesTests {
    final class Folder {
        let root: URL
        let outside: URL

        init() throws {
            let base = FileManager.default.temporaryDirectory.appending(path: "office-files-\(UUID().uuidString)").resolvingSymlinksInPath()
            root = base.appending(path: "Room")
            outside = base.appending(path: "secret.js")
            let files = FileManager.default
            try files.createDirectory(at: root.appending(path: "assets"), withIntermediateDirectories: true)
            try Data("<!doctype html>".utf8).write(to: root.appending(path: "index.html"))
            try Data("export {}".utf8).write(to: root.appending(path: "assets/room-1.js"))
            try Data("no".utf8).write(to: outside)
            try Data("no".utf8).write(to: root.appending(path: "notes.txt"))
            try files.createSymbolicLink(at: root.appending(path: "assets/link.js"), withDestinationURL: outside)
        }
    }

    @Test func servesTheBundlesFiles() throws {
        let b = try Folder()
        #expect(OfficeFiles.file(for: URL(string: "loom-room://office/index.html?theme=dark")!, root: b.root)?.lastPathComponent == "index.html")
        #expect(OfficeFiles.file(for: URL(string: "loom-room://office/assets/room-1.js")!, root: b.root) != nil)
        #expect(OfficeFiles.type(of: b.root.appending(path: "assets/room-1.js")) == "text/javascript; charset=utf-8")
    }

    @Test func servesNothingElse() throws {
        let b = try Folder()
        for url in [
            "loom-room://office/../secret.js",
            "loom-room://office/assets/%2E%2E/%2E%2E/secret.js",
            "loom-room://office/assets/link.js",
            "loom-room://office/notes.txt",
            "loom-room://office/.hidden.js",
            "loom-room://office/",
            "loom-room://elsewhere/index.html",
            "file:///etc/hosts",
        ] {
            #expect(OfficeFiles.file(for: URL(string: url)!, root: b.root) == nil, "served \(url)")
        }
    }

    @Test func thePageStartsInTheWindowsLook() {
        #expect(OfficeFiles.page(night: true, reduced: false).absoluteString == "loom-room://office/index.html?theme=dark&rm=0&dock=1&look=blocks&tier=auto&ambient=attended")
        #expect(OfficeFiles.page(night: false, reduced: true).absoluteString.hasPrefix("loom-room://office/index.html?theme=light&rm=1&dock=1&"))
    }

    @Test func thePageCarriesTheSettingsAndTheHour() {
        var prefs = OfficePrefs()
        prefs.values["tier"] = "low"
        let url = OfficeFiles.page(night: false, reduced: false, prefs: prefs, clock: OfficeClock(hour: 21.5, battery: true, lowPower: false))
        #expect(url.absoluteString == "loom-room://office/index.html?theme=light&rm=0&dock=1&look=blocks&tier=low&ambient=attended&hour=21.50&power=battery&lp=0")
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        #expect(OfficeClock.hour(of: Date(timeIntervalSince1970: 21 * 3600 + 30 * 60), in: calendar) == 21.5)
    }

    @Test func thePolicyAllowsNoNetwork() {
        #expect(OfficeFiles.policy.contains("connect-src 'none'"))
        #expect(OfficeFiles.policy.contains("script-src 'self'"))
        #expect(!OfficeFiles.policy.contains("unsafe-eval"))
    }

    /// The page's own `<meta>` copy of the policy says exactly what the app's header says.
    @Test func thePagesPolicyCopyMatchesTheHeader() throws {
        let page = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "../town/index.html").standardized
        let html = try String(contentsOf: page, encoding: .utf8)
        let meta = try #require(html.firstMatch(of: /http-equiv="Content-Security-Policy" content="([^"]*)"/))
        #expect(String(meta.1) == OfficeFiles.policy)
    }
}
