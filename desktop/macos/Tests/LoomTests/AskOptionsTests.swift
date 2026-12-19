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
             "merge": {"pr_url": "https://github.com/o/app/pull/12", "pr_label": "app#12", "look": false}}
            """#)
        #expect(ready.isReadyToMerge)
        #expect(ready.command == "loom pr merge app#12")
        #expect(ready.commandLeadIn == nil, "the PR link in its facts says what the words around the command said")
        #expect(ready.headline.withoutLeading(ready.short) == "Pages load in one wave")
    }

    @Test func aCommandWithoutBackticksIsTheWholeAsk() throws {
        let plain = try ask(#"{"id": "D-2", "kind": "command", "headline": "Unlock", "ask_plain": "! terraform force-unlock 42"}"#)
        #expect(plain.command == "terraform force-unlock 42")
        #expect(!plain.isReadyToMerge)
    }

    @Test func aLookLineIsNotOneTheOwnerMerges() throws {
        let look = try ask(#"""
            {"id": "D-3", "kind": "decision", "headline": "Look at app#13 before it merges",
             "merge": {"pr_url": "https://x/13", "pr_label": "app#13", "look": true}}
            """#)
        #expect(!look.isReadyToMerge)
        #expect(look.merge?["screenshots"].array.isEmpty ?? false)
        #expect(Screenshots.missing.hasPrefix("No screenshots on the item yet."))
    }
}
