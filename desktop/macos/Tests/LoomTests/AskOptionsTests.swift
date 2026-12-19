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
