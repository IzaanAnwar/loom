import Foundation
import Testing
@testable import Loom

/// The Touch ID mark follows loom's `needs_proof` on each card and setting: the app never guesses which acts ask.
@MainActor @Suite struct ProofMarkTests {
    private func json(_ text: String) throws -> JSON {
        try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
    }

    @Test(arguments: [
        (#"{"id": "D-1", "kind": "approval", "gate_for": "prod", "needs_proof": {"approve": true, "drop": true}}"#, "touchid" as String?, "Asks for Touch ID, then approves"),
        (#"{"id": "D-2", "kind": "approval", "gate_for": "merge", "needs_proof": {"approve": false, "drop": false}}"#, nil, "Sends your approval"),
        (#"{"id": "D-3", "kind": "approval", "gate_for": "release"}"#, nil, "Sends your approval"),
        (#"{"id": "D-4", "kind": "approval", "plan": {"parent": "ITEM-1", "items": []}, "needs_proof": {"approve": false, "drop": false}}"#, nil, "Creates the items"),
        (#"{"id": "D-5", "kind": "approval", "plan": {"parent": "ITEM-1", "items": []}, "needs_proof": {"approve": true, "drop": true}}"#, "touchid", "Asks for Touch ID, then creates the items"),
    ])
    func theApproveMarkFollowsTheCard(_ card: String, _ symbol: String?, _ help: String) throws {
        let ask = Ask(card: try json(card))
        #expect(ask.approveSymbol == symbol)
        #expect(ask.approveHelp == help)
    }

    @Test func theSettingsLeadSaysTouchIDOnlyWhenASettingAsksForIt() throws {
        let critical = try json(#"{"key": "merge.agent_repos", "needs_proof": true}"#)
        let ordinary = try json(#"{"key": "room.window", "needs_proof": false}"#)
        #expect(SettingProof.needed(critical) && !SettingProof.needed(ordinary))
        #expect(SettingProof.lead([critical, ordinary]).contains("Touch ID"))
        #expect(!SettingProof.lead([ordinary]).contains("Touch ID"), "no setting asks, so the page promises nothing")
    }
}
