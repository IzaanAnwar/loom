import SwiftUI

/// The places; the agents, each with what it waits for or is on; then who this is and Settings at the foot.
struct SidebarView: View {
    let model: TodayModel

    private enum Row: Hashable {
        case page(Destination)
        case agent(String)
    }

    var body: some View {
        List(selection: Binding<Row?>(get: { model.page == .agent ? model.shownAgent.map(Row.agent) : .page(model.page) }, set: pick)) {
            ForEach(Destination.places) { page in
                Label(page.title, systemImage: page.symbol)
                    .badge(badge(for: page))
                    .help("\(page.title) (⌘\(String(page.shortcut.character)))")
                    .tag(Row.page(page))
                    .listRowSeparator(.hidden)
            }
            if !model.liveSessions.isEmpty {
                Section("Agents") {
                    ForEach(model.liveSessions) { session in
                        AgentLine(session: session)
                            .tag(Row.agent(session.id))
                            .listRowSeparator(.hidden)
                            .contextMenu {
                                Button("Open Its Page") { model.showAgent(session.id) }
                                Button("Open Its Chat in Room") { model.showSession(session.id) }
                                if let ask = session.askID { Button("Show What It Asks") { model.showAsk(ask) } }
                                if let work = session.work { Button("Open \(work.short)") { openWork(work.id) } }
                            }
                    }
                }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { SidebarFoot(model: model) }
    }

    private func pick(_ row: Row?) {
        switch row {
        case .page(let page)?: model.page = page
        case .agent(let id)?: model.showAgent(id)
        case nil: break
        }
    }

    private func openWork(_ id: String) {
        model.page = .work
        model.select(.agent(id))
    }

    private func badge(for page: Destination) -> Text? {
        switch page {
        case .today:
            if model.snapshot?.hidden != nil {
                return Text(Image(systemName: "lock.fill")).accessibilityLabel("Your decisions are hidden in this window")
            }
            guard let count = model.snapshot?.needsYouCount, count > 0 else { return nil }
            return Text("\(count)").accessibilityLabel("\(count) need you")
        case .room:
            guard let count = model.snapshot?.asks.count, count > 0 else { return nil }
            return Text("\(count)").accessibilityLabel("\(plural(count, "question")) to you")
        default:
            return nil
        }
    }
}

/// One agent: its name, one line on what it waits for or is on, and a spinner while it works, an orange dot while it
/// waits on you, or a ring while it is quiet.
private struct AgentLine: View {
    let session: AgentBoard.LiveSession

    var body: some View {
        HStack(spacing: 9) {
            Group {
                switch session.state {
                case "waits": Circle().fill(Ink.ask).frame(width: 7, height: 7)
                case "working": ProgressView().controlSize(.mini)
                default: Circle().strokeBorder(Ink.tertiary, lineWidth: 1.4).frame(width: 9, height: 9)
                }
            }
            .frame(width: 16)
            VStack(alignment: .leading, spacing: 1) {
                Text(session.name).lineLimit(1)
                Text(session.line).font(.system(size: 11.5)).foregroundStyle(.secondary).fadesOut()
            }
        }
        .padding(.vertical, 2)
        .help("\(session.name): \(state). \(session.line)")
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(session.name), \(state), \(session.line)")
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
            Text(model.me.name).lineLimit(1).help(model.hub.detail ?? model.hub.words)
            Spacer(minLength: 4)
            SettingsLink { Label("Settings", systemImage: "gearshape").labelStyle(.iconOnly) }
                .buttonStyle(.borderless)
                .help("Settings (⌘,)")
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
    }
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
        withAnimation { shell.columns = shell.columns == .detailOnly ? .all : .detailOnly }
    }

    /// The next or previous repo, with all of them first.
    func showAdjacentSpace(_ offset: Int) {
        let keys: [String?] = [nil] + shell.spaces.map(\.key)
        let index = keys.firstIndex(of: shell.spaceKey) ?? 0
        shell.spaceKey = keys[(index + offset + keys.count) % keys.count]
    }
}
