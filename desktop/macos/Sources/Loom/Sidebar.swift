import SwiftUI

/// The places; the agents, each with what it waits for or is on; then who this is and Settings at the foot. An opaque
/// column with grey icons and a grey fill on the current row: no accent anywhere in it.
struct SidebarView: View {
    let model: TodayModel

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 1) {
                    ForEach(Destination.places) { place in PlaceRow(model: model, place: place) }
                    if !model.liveSessions.isEmpty {
                        Text("Agents")
                            .font(.system(size: 12))
                            .foregroundStyle(Ink.tertiary)
                            .padding(.horizontal, 8)
                            .padding(.top, 18)
                            .padding(.bottom, 6)
                            .accessibilityAddTraits(.isHeader)
                        ForEach(model.liveSessions) { session in AgentRow(model: model, session: session) }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.bottom, 10)
                .motion(Motion.fold, value: model.liveSessions.map(\.id))
            }
            .scrollIndicators(.never)
            // An inset, not a row above: a scroll view reaches up under the title bar and would take the header's clicks.
            .safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: 52) }
            .overlay(alignment: .top) { SidebarHead(model: model) }
            SidebarFoot(model: model)
        }
        .background(Ink.side)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Sidebar")
    }
}

/// The top of the sidebar: room for the traffic lights, then hide the sidebar and search.
private struct SidebarHead: View {
    let model: TodayModel

    var body: some View {
        HStack(spacing: 2) {
            Spacer(minLength: 0)
            IconButton("sidebar.left", help: "Hide the sidebar (⌃⌘S)") { model.toggleSidebar() }
            IconButton("magnifyingglass", help: "Search (⌘K)") { model.search = true }
        }
        .padding(.horizontal, 10)
        .frame(height: 52)
        .background(WindowDragArea())
    }
}

/// A place: a grey icon, its name, and how many things wait in it.
private struct PlaceRow: View {
    let model: TodayModel
    let place: Destination

    private var isCurrent: Bool { model.shell.heading.map { $0 == "page:\(place.rawValue)" } ?? (model.page == place) }

    var body: some View {
        Button { model.go(to: place) } label: {
            HStack(spacing: 9) {
                Image(systemName: place.symbol)
                    .font(.system(size: 14))
                    .foregroundStyle(Ink.secondary)
                    .frame(width: 18)
                Text(place.title).foregroundStyle(Ink.label)
                Spacer(minLength: 4)
                if let count { Text("\(count)").font(.system(size: 12)).foregroundStyle(Ink.tertiary).monospacedDigit() }
                if place == .today, model.snapshot?.hidden != nil {
                    Image(systemName: "lock.fill").font(.system(size: 10)).foregroundStyle(Ink.tertiary)
                        .help("Your decisions are hidden in this window")
                }
            }
            .font(.system(size: 13))
            .padding(.horizontal, 8)
            .frame(height: 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isCurrent, scale: 0.985))
        .help("\(place.title) (⌘\(String(place.shortcut.character)))")
        .accessibilityLabel(count.map { "\(place.title), \($0) \(place == .today ? "need you" : "questions to you")" } ?? place.title)
        .accessibilityAddTraits(isCurrent ? [.isSelected] : [])
    }

    private var count: Int? {
        switch place {
        case .today: model.snapshot?.hidden == nil ? model.snapshot?.needsYouCount.nonZero : nil
        case .room: model.snapshot?.asks.count.nonZero
        default: nil
        }
    }
}

/// One agent: a spinner while it works, an orange dot while it waits on you, a ring while it is quiet; its name, and
/// one line on what it waits for or is on, fading out at the end.
private struct AgentRow: View {
    let model: TodayModel
    let session: AgentBoard.LiveSession

    private var isCurrent: Bool {
        model.shell.heading.map { $0 == "agent:\(session.id)" } ?? (model.page == .agent && model.shownAgent == session.id)
    }

    var body: some View {
        Button { model.go(toAgent: session.id) } label: {
            HStack(spacing: 9) {
                ZStack {
                    switch session.state {
                    case "waits": Circle().fill(Ink.ask).frame(width: 7, height: 7)
                    case "working": Spinner(size: 12)
                    default: Circle().strokeBorder(Ink.tertiary, lineWidth: 1.4).frame(width: 8, height: 8)
                    }
                }
                .frame(width: 18)
                VStack(alignment: .leading, spacing: 1) {
                    Text(session.name).font(.system(size: 13)).foregroundStyle(Ink.label).lineLimit(1)
                    Text(session.line).font(.system(size: 11.5)).foregroundStyle(isCurrent ? Ink.secondary : Ink.tertiary).fadesOut()
                }
            }
            .padding(.horizontal, 8)
            .frame(height: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isCurrent, scale: 0.985))
        .help("\(session.name): \(state). \(session.line)")
        .accessibilityLabel("\(session.name), \(state), \(session.line)")
        .accessibilityAddTraits(isCurrent ? [.isSelected] : [])
        .contextMenu {
            Button("Open Its Page") { model.showAgent(session.id) }
            Button("Open Its Chat in Room") { model.showSession(session.id) }
            if let ask = session.askID { Button("Show What It Asks") { model.showAsk(ask) } }
            if let work = session.work {
                Button("Open \(work.short)") {
                    model.page = .work
                    model.select(.agent(work.id))
                }
            }
        }
        .transition(.opacity)
    }

    private var state: String {
        switch session.state {
        case "waits": "waits on you"
        case "working": "working"
        default: "quiet for \(span(minutes: session.minutes))"
        }
    }
}

/// Who this is, and Settings.
private struct SidebarFoot: View {
    let model: TodayModel

    var body: some View {
        HStack(spacing: 9) {
            Avatar(name: model.me.name, size: 22)
            Text(model.me.name).font(.system(size: 13)).foregroundStyle(Ink.label).lineLimit(1)
                .help(model.hub.detail ?? model.hub.words)
            Spacer(minLength: 4)
            SettingsLink { Label("Settings", systemImage: "gearshape") }
                .buttonStyle(.icon)
                .help("Settings (⌘,)")
        }
        .padding(.leading, 18)
        .padding(.trailing, 12)
        .frame(height: 52)
    }
}

extension TodayModel {
    /// A place from the sidebar: its row lights in the click's frame, the page follows on the next pass.
    func go(to place: Destination) {
        guard page != place else { return }
        shell.heading = "page:\(place.rawValue)"
        afterThisFrame { [self] in
            page = place
            shell.heading = nil
        }
    }

    func go(toAgent id: String) {
        guard page != .agent || shownAgent != id else { return }
        shell.heading = "agent:\(id)"
        afterThisFrame { [self] in
            showAgent(id)
            shell.heading = nil
        }
    }
}

extension Int {
    /// Nil for zero: a count worth showing.
    var nonZero: Int? { self == 0 ? nil : self }
}

extension TodayModel {
    /// Whether the shared board comes from a hub: the one answer every page gives.
    enum Hub: Equatable {
        case checking, connected, notLinked
        case failing(String)

        var words: String {
            switch self {
            case .checking: "Checking the hub"
            case .connected: "Hub connected"
            case .notLinked: "No hub linked"
            case .failing: "Hub not reachable"
            }
        }

        var detail: String? {
            switch self {
            case .checking: nil
            case .connected: "The shared board is up to date with the hub"
            case .notLinked: "This Mac isn’t linked to a hub, so there is no shared board and no teammates"
            case .failing(let why): why
            }
        }
    }

    func toggleSidebar() {
        withMotion(Motion.sidebar) { shell.sidebarShown.toggle() }
    }

    /// The next or previous repo, with all of them first.
    func showAdjacentSpace(_ offset: Int) {
        let keys: [String?] = [nil] + shell.spaces.map(\.key)
        let index = keys.firstIndex(of: shell.spaceKey) ?? 0
        shell.spaceKey = keys[(index + offset + keys.count) % keys.count]
    }
}
