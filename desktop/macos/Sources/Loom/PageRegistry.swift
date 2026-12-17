// Sidebar destinations, adapted from OpenBoard's sidebar sections (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The places in the sidebar. Search finds each by the names of what it holds too.
enum Destination: String, CaseIterable, Hashable, Identifiable {
    case today
    case board
    case agents
    case room
    case insights
    case docs

    enum Group: String, CaseIterable { case work = "Work", knowledge = "Knowledge" }

    var group: Group {
        switch self {
        case .today, .board, .agents, .room: .work
        case .insights, .docs: .knowledge
        }
    }

    var id: String { rawValue }

    var title: String {
        switch self {
        case .today: "Today"
        case .board: "Board"
        case .agents: "Agents"
        case .room: "Room"
        case .insights: "Insights"
        case .docs: "Docs"
        }
    }

    var symbol: String {
        switch self {
        case .today: "sun.max"
        case .board: "rectangle.split.3x1"
        case .agents: "terminal"
        case .room: "bubble.left.and.bubble.right"
        case .insights: "chart.bar"
        case .docs: "doc.text"
        }
    }

    /// ⌘1 to ⌘6, in sidebar order.
    var shortcut: KeyEquivalent {
        KeyEquivalent(Character("\((Destination.allCases.firstIndex(of: self) ?? 0) + 1)"))
    }

    /// What each place holds, under the names people look for.
    var aliases: [String] {
        switch self {
        case .today: ["Needs you", "Decisions", "Feed", "Home", "Now"]
        case .board: ["Shared board", "Overview", "Modules", "Labels", "Archive", "Roadmap"]
        case .agents: ["Agent board", "Sessions", "Runs", "Coordination", "Capacity"]
        case .room: ["Chat", "Messages", "Threads", "Secrets"]
        case .insights: ["Releases", "Reviews", "Learning", "Rules", "Mistakes", "KPIs", "Quality", "Team"]
        case .docs: ["Documents", "Plans", "Notes"]
        }
    }

    @MainActor @ViewBuilder
    func view(model: TodayModel) -> some View {
        switch self {
        case .today: TodayView(model: model)
        case .board: BoardView(model: model)
        case .agents: AgentsView(model: model)
        case .room: RoomPage(model: model)
        case .insights: InsightsPage(model: model)
        case .docs: DocsPage(model: model)
        }
    }
}
