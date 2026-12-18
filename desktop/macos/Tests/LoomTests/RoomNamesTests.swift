import Foundation
import Testing
@testable import Loom

/// The room names every session by a name a person can say, and draws a helper in its session's colour.
@MainActor @Suite struct RoomNamesTests {
    @Test func aSessionNeverNamedGoesByTheDayItStarted() throws {
        let named = RoomMember(["handle": "Kaze", "session_id": "s1", "since": "2026-12-15T05:07:09.229Z"])
        let unnamed = RoomMember(["handle": "01a272c1", "session_id": "s2", "since": "2026-12-15T05:07:09.229Z"])
        #expect(named.name == "Kaze")
        #expect(unnamed.name.hasPrefix("Session from "))
        #expect(!unnamed.name.contains("01a272c1"))
        #expect(PlainWords.session("01a272c1") == "Unnamed session")
    }

    @Test func aHelperTakesTheMarkOfTheSessionItWorksFor() {
        #expect(SpeakerMark.family("Kaze/builder-50") == "Kaze")
        #expect(SpeakerMark.family("Kaze builder") == "Kaze")
        #expect(SpeakerMark.family("Codex CertPing Security") == "Codex CertPing Security")
        let unnamed = RoomMember(["handle": "6b11181a", "session_id": "s3"])
        let other = RoomMember(["handle": "01a22e84", "session_id": "s4"])
        #expect(unnamed.markName == other.markName)
    }
}
