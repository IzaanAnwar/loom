import SwiftUI

/// The places, then who this is, with the hub's state and Settings at the foot.
struct SidebarView: View {
    let model: TodayModel

    var body: some View {
        List(selection: Binding<Destination?>(get: { model.page }, set: { if let page = $0 { model.page = page } })) {
            ForEach(Destination.Group.allCases, id: \.self) { group in
                Section(group.rawValue) {
                    ForEach(Destination.allCases.filter { $0.group == group }) { page in
                        Label(page.title, systemImage: page.symbol)
                            .badge(badge(for: page))
                            .help("\(page.title) (⌘\(String(page.shortcut.character)))")
                            .tag(page)
                    }
                }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { SidebarFoot(model: model) }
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

/// Who this is, whether the hub is reachable, and Settings.
private struct SidebarFoot: View {
    let model: TodayModel

    var body: some View {
        HStack(spacing: 8) {
            Avatar(name: model.me.name, size: 26)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.me.name).font(.callout.weight(.medium)).lineLimit(1)
                Text(model.hub.words).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            .help(model.hub.detail ?? "")
            Spacer(minLength: 4)
            SettingsLink { Label("Settings", systemImage: "gearshape").labelStyle(.iconOnly) }
                .buttonStyle(.borderless)
                .help("Settings (⌘,)")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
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

/// Which repo Board and Agents show: all of them, or one.
struct RepoPicker: View {
    let model: TodayModel

    var body: some View {
        @Bindable var shell = model.shell
        if !shell.spaces.isEmpty {
            Picker("Repo", selection: $shell.spaceKey) {
                Text("All Repos").tag(String?.none)
                ForEach(shell.spaces) { space in Text(space.name).tag(Optional(space.key)) }
            }
            .pickerStyle(.menu)
            .help("Show one repo or all of them")
        }
    }
}
