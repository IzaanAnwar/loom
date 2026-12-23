import Foundation
import Testing
@testable import Loom

/// An ask starts on the option its asker recommends, and only on one it marked: the first option is not a
/// recommendation by being first.
@MainActor @Suite struct AskOptionsTests {
    @Test(arguments: [
        (["Allow the cleanup (Recommended)", "Wait"], 0 as Int?),
        (["Keep it", "Merge now (Recommended)"], 1),
        (["Sent", "Done", "Not now"], nil),
        (["A (Recommended)", "B (Recommended)"], nil),
        (["A (Recommended) or not", "B"], nil),
        ([], nil),
    ])
    func theRecommendedOptionStartsPicked(_ options: [String], _ picked: Int?) {
        #expect(AskOptions.recommended(options) == picked)
    }
}

/// A merge line as loom asks it: the owner copies the command alone, and a look line with nothing to look at says so.
@MainActor @Suite struct MergeLineTests {
    private func ask(_ card: String) throws -> Ask {
        Ask(card: try JSONDecoder().decode(JSON.self, from: Data(card.utf8)))
    }

    @Test func aReadyLineCopiesOnlyItsCommand() throws {
        let ready = try ask(#"""
            {"id": "D-1", "kind": "command", "headline": "Ready to merge app#12: Pages load in one wave", "short": "Ready to merge app#12",
             "ask_plain": "Merge it (https://github.com/o/app/pull/12): `loom pr merge app#12`",
             "merge": {"pr_url": "https://github.com/o/app/pull/12", "pr_label": "app#12", "line": "ready", "look": true}}
            """#)
        #expect(ready.isReadyToMerge, "a ready line the owner looks at first is still his to merge")
        #expect(ready.command == "loom pr merge app#12")
        #expect(ready.commandLeadIn == nil, "the PR link in its facts says what the words around the command said")
        #expect(ready.headline.withoutLeading(ready.short) == "Pages load in one wave")
    }

    @Test func aCommandWithoutBackticksIsTheWholeAsk() throws {
        let plain = try ask(#"{"id": "D-2", "kind": "command", "headline": "Unlock", "ask_plain": "! terraform force-unlock 42"}"#)
        #expect(plain.command == "terraform force-unlock 42")
        #expect(plain.commandLeadIn == nil)
        #expect(!plain.isReadyToMerge)
        let led = try ask(#"{"id": "D-4", "kind": "command", "headline": "Unlock", "ask_plain": "! Run this once: `terraform force-unlock 42`"}"#)
        #expect(led.command == "terraform force-unlock 42")
        #expect(led.commandLeadIn == "Run this once")
    }

    @Test(arguments: [
        ("Run `make app` then restart", "Run then restart"),
        ("Run this:  `make app`  : then restart it", "Run this then restart it"),
        ("`make app`", nil as String?),
    ])
    func theWordsAroundACommandReadAsOneLine(_ text: String, _ leadIn: String?) {
        let command = Ask(card: .object(["id": .string("D-6"), "kind": .string("command"), "headline": .string("Build"),
                                         "ask_plain": .string(text)]))
        #expect(command.command == "make app")
        #expect(command.commandLeadIn == leadIn)
    }

    @Test func aLookLineIsNotOneTheOwnerMerges() throws {
        let look = try ask(#"""
            {"id": "D-3", "kind": "review", "headline": "Look at app#13 before it merges", "options": ["Looks good", "Not yet"],
             "merge": {"pr_url": "https://x/13", "pr_label": "app#13", "line": "look", "look": true}}
            """#)
        #expect(!look.isReadyToMerge)
        #expect(!look.isChore && look.options == ["Looks good", "Not yet"], "the owner answers it, as loom asks it")
        #expect(look.merge?["screenshots"].array.isEmpty ?? false)
    }
}
