import SwiftUI

/// The places in the sidebar. Search finds each by the names of what it holds too.
enum Destination: String, CaseIterable, Hashable, Identifiable {
    case today
    case work
    case room
    case town
    case sessions
    case insights
    case docs
    /// One agent's page; which one is the model's `shownAgent`.
    case agent

    /// The places the sidebar lists, in order.
    static let places: [Destination] = [.today, .work, .room, .town, .sessions, .insights, .docs]

    var id: String { rawValue }

    var title: String {
        switch self {
        case .today: "Today"
        case .work: "Work"
        case .room: "Room"
        case .town: "Town"
        case .sessions: "Sessions"
        case .insights: "Insights"
        case .docs: "Docs"
        case .agent: "Agent"
        }
    }

    var symbol: String {
        switch self {
        case .today: "sun.max"
        case .work: "text.alignleft"
        case .room: "bubble.left"
        case .town: "building.2"
        case .sessions: "terminal"
        case .insights: "chart.bar.xaxis"
        case .docs: "doc"
        case .agent: "person"
        }
    }

    /// ⌘1 to ⌘7, in sidebar order.
    var shortcut: KeyEquivalent {
        KeyEquivalent(Character("\((Destination.places.firstIndex(of: self) ?? 0) + 1)"))
    }

    /// What each place holds, under the names people look for.
    var aliases: [String] {
        switch self {
        case .today: ["Needs you", "Decisions", "Feed", "Home", "Now"]
        case .work: ["Board", "Agents", "Shared board", "Plan", "Modules", "Labels", "Archive", "Roadmap", "Finished"]
        case .room: ["Chat", "Messages", "Threads", "Secrets"]
        case .town: ["Loom town", "Office", "Homes", "Laws", "Town hall", "Yard", "Memory lane", "Plaques"]
        case .sessions: ["Resume", "Restore", "Terminals", "Accounts"]
        case .insights: ["Releases", "Reviews", "Learning", "Rules", "Mistakes", "KPIs", "Quality", "Team", "Coordination", "Capacity"]
        case .docs: ["Documents", "Plans", "Notes"]
        case .agent: []
        }
    }

    @MainActor @ViewBuilder
    func view(model: TodayModel) -> some View {
        switch self {
        case .today: TodayView(model: model)
        case .work: WorkView(model: model)
        case .room: RoomPage(model: model)
        case .town: TownPage(model: model)
        case .sessions: SessionsPage(model: model)
        case .insights: InsightsPage(model: model)
        case .docs: DocsPage(model: model)
        case .agent: AgentPage(model: model, id: model.shownAgent ?? "")
        }
    }
}
