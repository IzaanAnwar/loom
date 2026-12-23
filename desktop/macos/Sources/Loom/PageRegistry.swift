// Sidebar destinations, adapted from OpenBoard's sidebar sections (MIT). See THIRD_PARTY_NOTICES.md.
//
// Every page the sidebar, the Navigate menu and ⌘K can open is one case here. To add a page:
// 1. add a case in the right block below,
// 2. give it a title, a symbol and a section in the switches,
// 3. return its view from `view(model:)`.
// The shell (WorkspaceView) lists `Destination.allCases` by section, so nothing else needs to change.
import SwiftUI

enum Destination: String, CaseIterable, Hashable, Identifiable {
    // Boards: the shell's own pages.
    case today
    case shared
    case agent
    // Workspace: progress and housekeeping across spaces.
    case overview
    case modules
    case labels
    case archive
    // Pages: loom's other screens. Add new cases below this line.
    case needsYou
    case room
    case agents
    case sessions
    case roadmap
    case insights
    case releases
    case reviews
    case learning
    case docs
    case searchPage
    case feed
    case loomSettings

    var id: String { rawValue }

    /// Sidebar groups, in the order the sidebar shows them.
    enum Section: String, CaseIterable, Identifiable {
        case boards = "Boards"
        case workspace = "Workspace"
        case pages = "Team"

        var id: String { rawValue }
    }

    var title: String {
        switch self {
        case .today: "Today"
        case .shared: "Shared board"
        case .agent: "Agent board"
        case .overview: "Overview"
        case .modules: "Modules"
        case .labels: "Labels"
        case .archive: "Archive"
        case .needsYou: "Needs you"
        case .room: "Room"
        case .agents: "Agents"
        case .sessions: "Sessions"
        case .roadmap: "Roadmap"
        case .insights: "Insights"
        case .releases: "Releases"
        case .reviews: "Reviews"
        case .learning: "Learning"
        case .docs: "Docs"
        case .searchPage: "Search"
        case .feed: "Feed"
        case .loomSettings: "Loom settings"
        }
    }

    var symbol: String {
        switch self {
        case .today: "sun.max"
        case .shared: "square.grid.2x2"
        case .agent: "cpu"
        case .overview: "chart.bar.xaxis"
        case .modules: "shippingbox"
        case .labels: "tag"
        case .archive: "archivebox"
        case .needsYou: "checkmark.bubble"
        case .room: "bubble.left.and.bubble.right"
        case .agents: "cpu"
        case .sessions: "terminal"
        case .roadmap: "map"
        case .insights: "chart.xyaxis.line"
        case .releases: "shippingbox.and.arrow.backward"
        case .reviews: "eye"
        case .learning: "graduationcap"
        case .docs: "doc.text"
        case .searchPage: "magnifyingglass"
        case .feed: "list.bullet.rectangle"
        case .loomSettings: "slider.horizontal.3"
        }
    }

    var section: Section {
        switch self {
        case .today, .shared, .agent: .boards
        case .overview, .modules, .labels, .archive: .workspace
        case .needsYou, .room, .agents, .sessions, .roadmap, .insights, .releases, .reviews, .learning, .docs, .searchPage, .feed,
             .loomSettings: .pages
        }
    }

    /// ⌘ plus this key opens the page. Boards take ⌘1–⌘3; pages without a key open from the sidebar or ⌘K.
    var shortcut: KeyEquivalent? {
        switch self {
        case .today: "1"
        case .shared: "2"
        case .agent: "3"
        case .overview: "4"
        case .needsYou: "5"
        case .room: "6"
        case .agents: "7"
        case .roadmap: "8"
        case .insights: "9"
        case .modules, .labels, .archive, .sessions, .releases, .reviews, .learning, .docs, .searchPage, .feed, .loomSettings: nil
        }
    }

    @MainActor @ViewBuilder
    func view(model: TodayModel) -> some View {
        switch self {
        case .today: TodayView(model: model)
        case .shared: SharedBoardView(model: model)
        case .agent: AgentBoardView(model: model)
        case .overview: OverviewView(model: model)
        case .modules: GroupProgressView(model: model, kind: .modules)
        case .labels: GroupProgressView(model: model, kind: .labels)
        case .archive: ArchiveView(model: model)
        case .needsYou: NeedsYouPage(model: model)
        case .room: RoomPage(model: model)
        case .agents: AgentsPage(model: model)
        case .sessions: SessionsPage(model: model)
        case .roadmap: RoadmapPage(model: model)
        case .insights: InsightsPage(model: model)
        case .releases: ReleasesPage(model: model)
        case .reviews: ReviewPage(model: model)
        case .learning: LearningPage(model: model)
        case .docs: DocsPage(model: model)
        case .searchPage: SearchPage(model: model)
        case .feed: FeedPage(model: model)
        case .loomSettings: RuntimeSettingsPage(model: model)
        }
    }

    static func pages(in section: Section) -> [Destination] {
        allCases.filter { $0.section == section }
    }
}
