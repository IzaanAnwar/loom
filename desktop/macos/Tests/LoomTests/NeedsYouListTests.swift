import Foundation
import Testing
@testable import Loom

/// Today lists each thing once: an ask a Needs-you row stands for is left out, and only when that read came in.
@MainActor @Suite struct NeedsYouListTests {
    private func board() throws -> TodaySnapshot {
        let json = """
        {"date": "2026-12-25", "owner": true, "decisions": [], "asks": [], "reviews": [], "blocked": [], "today": [],
         "in_progress": [], "done_today": [], "warnings": [], "me": {"id": "owner", "name": "Owner"},
         "cards": [{"id": "D-1", "what": "Ready to merge app#41"}, {"id": "D-2", "what": "Pick the export name"}]}
        """
        return try JSONDecoder().decode(TodaySnapshot.self, from: Data(json.utf8))
    }

    @Test func anAskARowStandsForIsListedOnce() throws {
        var board = try board()
        board.needsYou = ["rows": [["id": "app#41", "kind": "merge", "what": "Merge app#41"]], "hidden": ["D-1"]]
        #expect(Need.all(board).map(\.id) == ["app#41", "D-2"])
        #expect(board.needsYouCount == 2)
    }

    @Test func withoutANeedsYouReadNoAskIsLeftOut() throws {
        let board = try board()
        #expect(Set(Need.all(board).map(\.id)) == ["D-1", "D-2"])
        #expect(board.needsYouCount == 2)
    }
}
