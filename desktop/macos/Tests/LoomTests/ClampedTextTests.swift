import Testing
@testable import Loom

/// A folded text lays out only its lead: whole paragraphs, tables and code blocks, enough to pass its budget.
@Suite struct ClampedTextTests {
    @Test func aShortTextIsAllLead() {
        #expect(ClampedText.lead(of: "One line.\n\nTwo.", budget: 100) == "One line.\n\nTwo.")
    }

    @Test func theLeadEndsAtTheFirstParagraphBreakPastTheBudget() {
        let text = "aaaa aaaa\n\nbbbb bbbb\n\ncccc cccc"
        #expect(ClampedText.lead(of: text, budget: 5) == "aaaa aaaa\n")
        #expect(ClampedText.lead(of: text, budget: 12) == "aaaa aaaa\n\nbbbb bbbb\n")
    }

    @Test func aCodeBlockOrATableIsNeverCut() {
        let code = "Lead.\n\n```\nfirst\n\nsecond\n```\n\nAfter."
        #expect(ClampedText.lead(of: code, budget: 8) == "Lead.\n\n```\nfirst\n\nsecond\n```\n")
        let table = "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nAfter the table."
        #expect(ClampedText.lead(of: table, budget: 3) == "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n")
    }
}
