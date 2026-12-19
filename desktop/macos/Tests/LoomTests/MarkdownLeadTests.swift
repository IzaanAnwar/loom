import Testing
@testable import Loom

/// A folded text lays out only its lead: the start of the text, cut before a block that follows a blank line, so it
/// parses to the same first blocks as the whole.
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
        "```\n\(String(repeating: "x", count: 600))\n\(String(repeating: "y", count: 600))\n```\n\n\n\nNext.",
        "Ends in blank lines.\r\n\r\nSecond.\r\n\r\n\r\n",
    ]

    private static func lead(_ text: String, past budget: Int) -> String {
        Markdown.leadEnd(of: text, past: budget).map { String(text[..<$0]) } ?? text
    }

    @Test func everyLeadParsesToTheFirstBlocksOfTheWhole() {
        for text in Self.samples {
            let whole = Markdown.blocks(text)
            for budget in 0...text.utf8.count {
                for end in [Markdown.leadEnd(of: text, past: budget), Markdown.leadEnd(of: text, within: budget)] {
                    let start = Markdown.blocks(end.map { String(text[..<$0]) } ?? text)
                    #expect(Array(whole.prefix(start.count)) == start, "budget \(budget) in \(text.debugDescription)")
                }
            }
        }
    }

    /// Show More's growth never stalls: each step lays out at least one more block, until the lead is the whole text.
    @Test func eachGrowthStepAddsABlock() {
        for text in Self.samples {
            var budget = 1
            var blocks = 0
            while let end = Markdown.leadEnd(of: text, past: budget) {
                let count = Markdown.blocks(String(text[..<end])).count
                #expect(count > blocks, "budget \(budget) in \(text.debugDescription)")
                blocks = count
                budget = ClampedText.nextBudget(after: end, in: text, budget: budget)
            }
        }
    }

    @Test func aShortTextIsAllLead() {
        #expect(Markdown.leadEnd(of: "One line.\n\nTwo.", past: 100) == nil)
    }

    @Test func theLeadEndsBeforeTheFirstBlockPastTheBudget() {
        let text = "aaaa aaaa\n\nbbbb bbbb\n\ncccc cccc"
        #expect(Self.lead(text, past: 5) == "aaaa aaaa\n\n")
        #expect(Self.lead(text, past: 12) == "aaaa aaaa\n\nbbbb bbbb\n\n")
        #expect(Markdown.leadEnd(of: text, within: 15).map { String(text[..<$0]) } == "aaaa aaaa\n\n")
        #expect(Markdown.leadEnd(of: text, within: 5) == nil)
    }

    @Test func aCutNeverFallsInsideABlankRunOrBeforeTrailingBlankLines() {
        #expect(Self.lead("aaaa\n\n\n\nbbbb", past: 6) == "aaaa\n\n\n\n", "the cut comes after the whole blank run")
        #expect(Markdown.leadEnd(of: "aaaa\n\nbbbb\n\n\n", past: 7) == nil)
    }

    @Test func aCodeBlockOrATableIsNeverCut() {
        let code = "Lead.\n\n```\nfirst\n\nsecond\n```\n\nAfter."
        #expect(Self.lead(code, past: 8) == "Lead.\n\n```\nfirst\n\nsecond\n```\n\n")
        let table = "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nAfter the table."
        #expect(Self.lead(table, past: 3) == "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\n")
    }

    /// A long log in one code block has no cut: the first screen asks only as far as its budget, and learns so there.
    @Test func aTextWithNoCutHasNoLeadWithinItsBudget() {
        let log = "```\n" + String(repeating: "a log line with no blank line after it\n", count: 5000) + "```\n\nAfter."
        #expect(Markdown.leadEnd(of: log, within: 2000) == nil)
        #expect(Self.lead(log, past: 2000) == String(log.dropLast("After.".count)))
    }

    /// The scan stops at its limit, within a line too: a cut past it is never reached, though the whole text has one.
    @Test func aScanReadsNoFurtherThanItsLimit() {
        let line = String(repeating: "x", count: 3000)
        for text in ["\(line)\n\nAfter.", "\(line)\(line)\n\nAfter."] {
            #expect(Array(Markdown.Cuts(text, upTo: 2000)).isEmpty)
            #expect(Markdown.Cuts(text).contains { $0.bytes > 2000 })
        }
        let indented = String(repeating: "x", count: 1997) + "\n\n    - item"
        #expect(Markdown.Cuts(indented, upTo: 2000).map(\.bytes) == [1999], "a line that starts within it, past its spaces")
        #expect(Markdown.Cuts(String(repeating: "x", count: 1997) + "\n\n    ", upTo: 2000).map(\.bytes).isEmpty)
        let windows = String(repeating: "x", count: 1996) + "\r\n\r\n\r\nAfter."
        #expect(Markdown.Cuts(windows, upTo: 2000).map(\.bytes).isEmpty, "the window ends inside a blank \\r\\n line")
        #expect(Markdown.Cuts(windows).map(\.bytes) == [2002])
    }

    /// A cut is a slice of the text as written, so a lead of a Windows text is shorter than the text only when it is cut.
    @Test func aTextWithWindowsLineEndsIsCutAsWritten() {
        #expect(Self.lead("aaaa aaaa\r\n\r\nbbbb bbbb\r\n\r\ncccc", past: 5) == "aaaa aaaa\r\n\r\n")
    }
}
