import Testing
@testable import Loom

/// The window keeps the latest answers, not every answer it ever read.
@Suite struct RecentAnswersTests {
    @Test func theLongestUnansweredRequestGoesFirst() {
        var answers = RecentAnswers(limit: 2)
        answers[.string("today")] = .number(1)
        answers[.string("room")] = .number(2)
        answers[.string("today")] = .number(3)
        answers[.string("docs")] = .number(4)
        #expect(answers[.string("room")] == nil)
        #expect(answers[.string("today")] == .number(3))
        #expect(answers[.string("docs")] == .number(4))
    }
}
