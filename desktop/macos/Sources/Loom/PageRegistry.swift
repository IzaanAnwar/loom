// Sidebar destinations, adapted from OpenBoard's sidebar sections (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The places in the sidebar. Search finds each by the names of what it holds too.
enum Destination: String, CaseIterable, Hashable, Identifiable {
    case today
    case work
    case room
    case insights
    case docs

    var id: String { rawValue }

    var title: String {
        switch self {
        case .today: "Today"
        case .work: "Work"
        case .room: "Room"
        case .insights: "Insights"
        case .docs: "Docs"
        }
    }

    var symbol: String {
        switch self {
        case .today: "sun.max"
        case .work: "list.bullet"
        case .room: "bubble.left"
        case .insights: "chart.bar"
        case .docs: "doc.text"
        }
    }

    /// ⌘1 to ⌘5, in sidebar order.
    var shortcut: KeyEquivalent {
        KeyEquivalent(Character("\((Destination.allCases.firstIndex(of: self) ?? 0) + 1)"))
    }

    /// What each place holds, under the names people look for.
    var aliases: [String] {
        switch self {
        case .today: ["Needs you", "Decisions", "Feed", "Home", "Now"]
        case .work: ["Board", "Agents", "Shared board", "Plan", "Modules", "Labels", "Archive", "Roadmap", "Finished"]
        case .room: ["Chat", "Messages", "Threads", "Secrets"]
        case .insights: ["Releases", "Reviews", "Learning", "Rules", "Mistakes", "KPIs", "Quality", "Team", "Sessions", "Coordination", "Capacity"]
        case .docs: ["Documents", "Plans", "Notes"]
        }
    }

    @MainActor @ViewBuilder
    func view(model: TodayModel) -> some View {
        switch self {
        case .today: TodayView(model: model)
        case .work: WorkView(model: model)
        case .room: RoomPage(model: model)
        case .insights: InsightsPage(model: model)
        case .docs: DocsPage(model: model)
        }
    }
}
