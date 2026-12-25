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
        #expect(SpeakerMark.family("Codex Acme Security") == "Codex Acme Security")
        let unnamed = RoomMember(["handle": "6b11181a", "session_id": "s3"])
        let other = RoomMember(["handle": "01a22e84", "session_id": "s4"])
        #expect(unnamed.markName == other.markName)
    }

    private static func live(_ state: String, ended: Bool = false) throws -> AgentBoard.LiveSession {
        let end = ended ? #", "ended_at": "2026-12-18T10:00:00Z""# : ""
        return try JSONDecoder().decode(AgentBoard.LiveSession.self, from: Data(
            #"{"id": "s1", "name": "Kaze", "state": "\#(state)", "minutes": 2, "line": "No item linked"\#(end)}"#.utf8))
    }

    /// Room files each session where the sidebar does: loom's state when the sidebar lists it, stopped once its session
    /// ended, else the room's word, where between turns is still working.
    @Test(arguments: [
        ("busy", nil, false, "Working"), ("idle", nil, false, "Working"), ("live", nil, false, "Working"),
        ("quiet", nil, false, "Quiet"), ("idle", "quiet", false, "Quiet"), ("quiet", "waits", false, "Working"),
        ("busy", "ended", false, "Quiet"), ("busy", "waits", true, "Stopped"),
    ] as [(String, String?, Bool, String)])
    func aSessionSitsUnderTheSidebarsState(_ status: String, _ live: String?, _ ended: Bool, _ group: String) throws {
        let member = RoomMember(["handle": "Kaze", "session_id": "s1", "status": .string(status)])
        let sidebar = try live.map { ["s1": try Self.live($0, ended: ended)] } ?? [:]
        #expect(RoomSessions.standing(of: member, live: sidebar).group == group)
    }

    /// Room's count of its sessions files them as the list it opens does: a busy session the sidebar calls gone is
    /// quiet, and one whose session ended with an ask open is stopped, never working.
    @Test func theSessionCountAgreesWithTheList() throws {
        let busy = RoomMember(["handle": "Kaze", "session_id": "s1", "status": .string("busy")])
        let idle = RoomMember(["handle": "Aki", "session_id": "s2", "status": .string("idle")])
        #expect(RoomSessions.counts(RoomSessions.standings([busy, idle], live: [try Self.live("ended")])) == "1 working, 1 quiet")
        #expect(RoomSessions.counts(RoomSessions.standings([busy, idle], live: [try Self.live("waits", ended: true)]))
                == "1 working, 1 stopped")
    }

    @Test func theDockLeavesTheTownRoomOnANarrowWindow() {
        // a wide window: the full dock, and the pinned list beside it
        #expect(RoomPage.dockFit(1300, listPinned: true) == .init(width: 440, list: true, listFits: true))
        // the smallest window with the sidebar open: the dock narrows to its narrowest and the list stays folded
        let small = RoomPage.dockFit(820 - 236, listPinned: true)
        #expect(small.width == 300 && !small.list && !small.listFits)
        // the town keeps its least whenever the dock can give way
        #expect(RoomPage.dockFit(820, listPinned: false).width == 360)
    }

    @Test func onlyASessionsConversationLightsATownResident() {
        // Kai, then Everyone, then Kai: the town's focus goes to none between, so the second Kai flies there again
        #expect(RoomPage.session(of: .session("kai")) == "kai")
        #expect(RoomPage.session(of: .channel("all")) == nil)
        #expect(RoomPage.session(of: .sessions) == nil)
    }

    @Test func aResidentsStateDrawsAsTheAppsMarks() {
        #expect(RoomPage.state("busy") == .working)
        #expect(RoomPage.state("waiting") == .waits)
        #expect(RoomPage.state("parked") == .quiet)
        #expect(RoomPage.state("dark") == .gone)
    }
}
