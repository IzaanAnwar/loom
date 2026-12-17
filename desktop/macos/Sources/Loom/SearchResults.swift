// Search adapted from OpenBoard's SearchPalette.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

/// What the toolbar's search field finds: items, places, repos and commands, over the page while there is a query. Up
/// and down pick, Return opens or runs.
struct SearchResults: View {
    let model: TodayModel
    @State private var highlighted = 0
    @State private var keys: Any?

    private struct Entry {
        enum Kind: String { case place = "Places", command = "Commands", item = "Items", space = "Repos" }
        let kind: Kind
        let title: String
        var detail = ""
        let symbol: String
        let run: () -> Void
    }

    private var results: [Entry] {
        let commands = model.actions.filter { $0.isEnabled && $0.menu != .navigate && $0.id != "search" }.map { action in
            Entry(kind: .command, title: action.title, detail: action.shortcutText, symbol: action.symbol, run: action.run)
        }
        let places = Destination.allCases.flatMap { page in
            ([page.title] + page.aliases).map { name in
                Entry(kind: .place, title: name, detail: name == page.title ? "⌘\(String(page.shortcut.character))" : "in \(page.title)",
                      symbol: page.symbol) {
                    if page == .insights { model.insightsTab = InsightsPage.Tab(alias: name) }
                    model.page = page
                }
            }
        } + [Entry(kind: .place, title: "Settings", detail: "⌘,", symbol: "gearshape") { model.openSettings() }]
        let spaces = model.shell.spaces.map { space in
            Entry(kind: .space, title: space.name, detail: space.repo, symbol: "folder") { model.shell.spaceKey = space.key }
        }
        let shared = model.sharedItems.map { item in
            Entry(kind: .item, title: item.title, detail: StageTrack.name(item.stage),
                  symbol: item.isArchived ? "archivebox" : "rectangle.split.3x1") {
                model.shell.grouping = .shared
                model.page = .work
                model.select(item.selection)
            }
        }
        let agents = model.agentItems.map { item in
            Entry(kind: .item, title: item.title, detail: "\(item.id) · \(item.place?.title ?? StageTrack.name(item.stage))", symbol: "list.bullet") {
                if model.shell.grouping == .shared { model.shell.grouping = .status }
                model.page = .work
                model.select(item.selection)
            }
        }
        let terms = model.query.split(separator: " ")
        // A place's old names are many and short, so items come first and only places and commands named this follow.
        let matching = (shared + agents + places + spaces + commands).filter { entry in
            terms.allSatisfy { entry.title.localizedCaseInsensitiveContains($0) || entry.detail.localizedCaseInsensitiveContains($0) }
        }
        let best = matching.filter { $0.title.localizedCaseInsensitiveCompare(model.query.trimmed) == .orderedSame }
        let rest = matching.filter { $0.title.localizedCaseInsensitiveCompare(model.query.trimmed) != .orderedSame }
        return Array((best + rest).prefix(60))
    }

    var body: some View {
        let results = results
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 1) {
                    ForEach(results.indices, id: \.self) { index in
                        let entry = results[index]
                        if index == 0 || results[index - 1].kind != entry.kind {
                            Text(entry.kind.rawValue).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                                .padding(.horizontal, 10)
                                .padding(.top, index == 0 ? 0 : 12)
                                .padding(.bottom, 2)
                                .accessibilityAddTraits(.isHeader)
                        }
                        Button { open(entry) } label: { row(entry, isHighlighted: index == highlighted) }
                            .buttonStyle(.plain)
                            .id(index)
                    }
                }
                .padding(16)
                .frame(maxWidth: 760)
                .frame(maxWidth: .infinity)
            }
            .onChange(of: highlighted) { _, index in proxy.scrollTo(index) }
        }
        .overlay { if results.isEmpty { ContentUnavailableView.search(text: model.query) } }
        .background(.background)
        .onChange(of: model.query) { highlighted = 0 }
        .onSubmit(of: .search) { if results.indices.contains(highlighted) { open(results[highlighted]) } }
        .onAppear(perform: watchArrows)
        .onDisappear {
            keys.map(NSEvent.removeMonitor)
            keys = nil
        }
    }

    private func row(_ entry: Entry, isHighlighted: Bool) -> some View {
        HStack(spacing: 10) {
            Image(systemName: entry.symbol).frame(width: 18).foregroundStyle(.secondary)
            Text(entry.title).lineLimit(1)
            Spacer(minLength: 8)
            Text(entry.detail).foregroundStyle(.secondary).lineLimit(1)
        }
        .padding(.horizontal, 10)
        .frame(height: 30)
        .background(isHighlighted ? AnyShapeStyle(.selection) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 8))
        .contentShape(Rectangle())
        .accessibilityAddTraits(isHighlighted ? .isSelected : [])
    }

    /// The search field keeps the keyboard and has no use for the arrows, so they move the pick from here.
    private func watchArrows() {
        keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            guard model.search, event.modifierFlags.isDisjoint(with: [.command, .option, .control, .shift]) else { return event }
            switch event.specialKey {
            case .upArrow: highlighted = max(0, highlighted - 1)
            case .downArrow: highlighted = min(max(0, results.count - 1), highlighted + 1)
            default: return event
            }
            return nil
        }
    }

    private func open(_ entry: Entry) {
        model.query = ""
        model.search = false
        entry.run()
    }
}
