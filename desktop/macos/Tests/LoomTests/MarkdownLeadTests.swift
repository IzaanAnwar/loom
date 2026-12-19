import Testing
@testable import Loom

/// A folded text lays out only its lead: the start of the text, cut where a paragraph ends, so it parses to the same
/// first blocks as the whole.
@Suite struct MarkdownLeadTests {
    private static let samples = [
        "First paragraph, long enough.\n\nSecond one.\n\n- a list\n- of items\n  running on\n\nAfter the list.",
        "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nAfter the table.\n\n> a quote\n> on two lines\n\nEnd.",
        "Lead.\n\n```\nfirst\n\nsecond\n```\n\nAfter the code.\n\n```swift\nlet a = 1\n\n\nlet b = 2\n```\n\nLast.",
        "Windows lines.\r\n\r\nA second paragraph.\r\n\r\n```\r\ncode\r\n\r\nmore code\r\n```\r\n\r\nEnd.",
        "Mixed lines.\r\n\nOne more.\n\r\n```\nopen\r\n\r\nstill code\n```\n\nEnd.",
        "Before.\n\n```\nnever closed\n\nstill code\n\nto the end",
        "Spaces as blank lines.\n   \nSecond.\n\t\nThird.\n \t \nFourth.",
        "# A heading\n\nText under it.\n\n## Another\n\n1. one\n2. two\n\n---\n\nAfter the rule.",
    ]

    @Test func everyLeadParsesToTheFirstBlocksOfTheWhole() {
        for text in Self.samples {
            let whole = Markdown.blocks(text)
            for budget in 0...text.utf8.count {
                let lead = Markdown.lead(of: text, past: budget)
                let start = Markdown.blocks(lead)
                #expect(Array(whole.prefix(start.count)) == start, "budget \(budget) in \(text.debugDescription)")
                #expect(lead.utf8.count <= text.utf8.count)
            }
        }
    }

    @Test func aShortTextIsAllLead() {
        #expect(Markdown.lead(of: "One line.\n\nTwo.", past: 100) == "One line.\n\nTwo.")
    }

    @Test func theLeadEndsAtTheFirstParagraphBreakPastTheBudget() {
        let text = "aaaa aaaa\n\nbbbb bbbb\n\ncccc cccc"
        #expect(Markdown.lead(of: text, past: 5) == "aaaa aaaa\n")
        #expect(Markdown.lead(of: text, past: 12) == "aaaa aaaa\n\nbbbb bbbb\n")
    }

    @Test func aCodeBlockOrATableIsNeverCut() {
        let code = "Lead.\n\n```\nfirst\n\nsecond\n```\n\nAfter."
        #expect(Markdown.lead(of: code, past: 8) == "Lead.\n\n```\nfirst\n\nsecond\n```\n")
        let table = "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nAfter the table."
        #expect(Markdown.lead(of: table, past: 3) == "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n")
    }

    @Test func aTextWithWindowsLineEndsIsCutToo() {
        #expect(Markdown.lead(of: "aaaa aaaa\r\n\r\nbbbb bbbb\r\n\r\ncccc", past: 5) == "aaaa aaaa\n")
    }
}
