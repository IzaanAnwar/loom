import Testing
@testable import Loom

/// An open ask says each fact once: a body sentence that only restates the headline is left out.
@MainActor @Suite
struct AskEchoTests {
    private let headline = "QA check of the declined-tries fix with Stripe's 3-D Secure test card (ITEM-11, app#1120)"

    @Test func aRestatedHeadlineLeavesTheBody() {
        let text = """
        Follow the steps on the board: one test purchase on QA, about 5 minutes.

        QA check for the declined-tries fix (ITEM-11, app PR 1120). It's QA, so no real money moves.
        """
        #expect(AskCard.withoutEchoes(text, of: headline) == """
        Follow the steps on the board: one test purchase on QA, about 5 minutes.

        It's QA, so no real money moves.
        """)
    }

    @Test func newWordsStay() {
        let text = "Open the checkout page with a new account. Then press Pay."
        #expect(AskCard.withoutEchoes(text, of: headline) == text)
    }

    @Test func aBodyThatIsOnlyTheHeadlineGoes() {
        #expect(AskCard.withoutEchoes("QA check of the declined-tries fix.", of: headline) == nil)
    }
}
