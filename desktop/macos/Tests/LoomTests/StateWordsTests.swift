import Foundation
import Testing
@testable import Loom

/// A session, a pull request and an item's evidence each say their state one way, wherever they show.
@Suite struct StateWordsTests {
    private func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
        try JSONDecoder().decode(T.self, from: Data(json.utf8))
    }

    @Test func aSessionReadsTheWordsLoomUses() throws {
        #expect(try decode([SessionState].self, #"["working", "busy", "waits", "idle", "quiet", "ended", null]"#)
            == [.working, .working, .waits, .working, .quiet, .gone, .gone], "idle is between turns, still at work")
        #expect(SessionState.waits.words("Aki", minutes: 3) == "Aki waits on you")
        #expect(SessionState.quiet.words("Moss", minutes: 38) == "Moss is quiet for 38m")
        #expect(SessionState.working.phrase(minutes: 0) == "working")
    }

    /// A run's state: quiet when loom says so, else by its exec state.
    @Test(arguments: [("running", false, SessionState.working), ("running", true, .quiet), ("validating", false, .working),
                      ("awaiting_owner", false, .waits), ("stalled", false, .gone), ("completed", false, .gone)])
    func aRunReadsAsLoomSaysIt(_ exec: String, _ quiet: Bool, _ state: SessionState) {
        #expect(SessionState(run: ["exec_state": .string(exec), "quiet": .bool(quiet)]) == state)
    }

    @Test func aPullRequestSaysWhereItIsAndOnlyAnOpenFailureIsFailing() throws {
        let json = #"[{"number": 1, "url": "https://x/1", "state": "merged", "ci": "failure"},"#
            + #"{"number": 2, "url": "https://x/2", "state": "open", "ci": "failure"},"#
            + #"{"number": 3, "url": "https://x/3", "state": "OPEN", "ci": "success"},"#
            + #"{"number": 4, "url": "https://x/4", "state": "open", "ci": null}]"#
        let prs = try decode([AgentCard.PullRequest].self, json)
        #expect(prs.map(\.status) == ["Merged", "Checks failed", "Checks passed", "Open"])
        #expect(prs.map(\.isFailing) == [false, true, false, false])
        #expect(prs[0].words == "#1 merged")
    }

    @Test func evidenceIsOneLinePerKindAtItsLatest() throws {
        let json = #"[{"id": "e1", "kind": "review", "ok": false, "body_md": "", "created_at": "2026-12-01T10:00:00Z"},"#
            + #"{"id": "e2", "kind": "qa_check", "ok": true, "body_md": "", "created_at": "2026-12-01T11:00:00Z"},"#
            + #"{"id": "e3", "kind": "review", "ok": true, "body_md": "", "created_at": "2026-12-02T09:00:00Z"}]"#
        let lines = EvidenceInfo.byKind(try decode([EvidenceInfo].self, json))
        #expect(lines.map(\.words) == ["Review · 2 rounds", "QA check"])
        #expect(lines.map(\.latest.id) == ["e3", "e2"])
    }

    @Test func aWebReferenceIsWhereTheLineLeadsNotWordsOnIt() throws {
        let json = #"[{"id": "e1", "kind": "review", "ok": true, "ref": "https://github.com/o/r/pull/728", "body_md": "", "created_at": "2026-12-01T10:00:00Z"},"#
            + #"{"id": "e2", "kind": "qa_check", "ok": true, "ref": "run 41", "body_md": "", "created_at": "2026-12-01T11:00:00Z"}]"#
        let lines = EvidenceInfo.byKind(try decode([EvidenceInfo].self, json))
        #expect(lines.map(\.words) == ["Review", "QA check · run 41"])
        #expect(lines.map(\.link?.absoluteString) == ["https://github.com/o/r/pull/728", nil])
    }

    /// A pool and an account go by their person's name from loom's people list, as the PR report names him.
    @Test @MainActor func aPoolAndAnAccountTakeTheirPersonsName() {
        let people = ["owais": "Owais"]
        #expect(PlainWords.limit("pool:owais-a", people: people) == "Owais’s builders")
        #expect(PlainWords.account(".claude-owais-a", people: people) == "Owais’s account")
        #expect(PlainWords.account(".claude-owais-a") == "Owais A’s account", "before the list is read: its words, no hyphen")
        #expect(PlainWords.account(".claude") == "Main account")
    }
}
