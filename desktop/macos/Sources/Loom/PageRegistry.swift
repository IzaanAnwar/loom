// Sidebar destinations, adapted from OpenBoard's sidebar sections (MIT). See THIRD_PARTY_NOTICES.md.
//
// CER-850: five places. Every other page the app had lives inside one of them (Board's list and filters, Agents'
// Sessions, Insights' tabs), in Settings (⌘,), or in ⌘K, which also finds each place by its old name.
import SwiftUI

enum Destination: String, CaseIterable, Hashable, Identifiable {
    case today
    case board
    case agents
    case room
    case insights

    var id: String { rawValue }

    var title: String {
        switch self {
        case .today: "Today"
        case .board: "Board"
        case .agents: "Agents"
        case .room: "Room"
        case .insights: "Insights"
        }
    }

    var symbol: String {
        switch self {
        case .today: "sun.max"
        case .board: "rectangle.split.3x1"
        case .agents: "terminal"
        case .room: "bubble.left.and.bubble.right"
        case .insights: "chart.bar"
        }
    }

    /// ⌘1 to ⌘5, in sidebar order.
    var shortcut: KeyEquivalent {
        KeyEquivalent(Character("\((Destination.allCases.firstIndex(of: self) ?? 0) + 1)"))
    }

    /// The names this place had before, so ⌘K finds it by any of them.
    var aliases: [String] {
        switch self {
        case .today: ["Needs you", "Decisions", "Feed", "Home", "Now"]
        case .board: ["Shared board", "Overview", "Modules", "Labels", "Archive", "Roadmap"]
        case .agents: ["Agent board", "Sessions", "Runs", "Coordination", "Capacity"]
        case .room: ["Chat", "Messages", "Threads", "Secrets"]
        case .insights: ["Releases", "Reviews", "Learning", "Rules", "Mistakes", "KPIs", "Quality", "Team"]
        }
    }

    @MainActor @ViewBuilder
    func view(model: TodayModel) -> some View {
        switch self {
        case .today: TodayView(model: model)
        case .board: SharedBoardView(model: model)
        case .agents: AgentsView(model: model)
        case .room: RoomPage(model: model)
        case .insights: InsightsPage(model: model)
        }
    }
}
