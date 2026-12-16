// Search palette adapted from OpenBoard's SearchPalette.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// ⌘K: search items, pages and spaces, and run any command, from one field. Up and down pick; Return opens or runs.
struct SearchPalette: View {
    let model: TodayModel
    @State private var query = ""
    @State private var highlighted = 0
    @FocusState private var focused: Bool
    @Environment(\.openWindow) private var openWindow

    private struct Entry {
        enum Kind: String { case place = "Places", command = "Commands", item = "Items", space = "Repos" }
        let kind: Kind
        let title: String
        let detail: String
        let symbol: String
        let run: () -> Void
    }

    private var results: [Entry] {
        let commands = model.actions.filter { $0.isEnabled && $0.menu != .navigate }.map { action in
            Entry(kind: .command, title: action.title, detail: action.shortcutText, symbol: action.symbol, run: action.run)
        }
        let places = Destination.allCases.flatMap { page in
            ([page.title] + page.aliases).map { name in
                Entry(kind: .place, title: name, detail: name == page.title ? "⌘\(String(page.shortcut.character))" : "in \(page.title)",
                      symbol: page.symbol) {
                    model.page = page
                    if page == .insights {
                        model.insightsTab = ["Releases"].contains(name) ? .releases
                            : ["Reviews", "Learning", "Rules", "Mistakes", "Quality"].contains(name) ? .quality : .team
                    }
                }
            }
        } + [
            Entry(kind: .place, title: "Settings", detail: "⌘,", symbol: "gearshape") { SettingsLink.open() },
            Entry(kind: .place, title: "Docs", detail: "in its own window", symbol: "doc.text") { openWindow(id: "docs") },
        ]
        let spaces = model.shell.spaces.map { space in
            Entry(kind: .space, title: space.name, detail: space.repo, symbol: "folder") { model.shell.spaceKey = space.key }
        }
        let shared = model.sharedItems.map { item in
            Entry(kind: .item, title: item.title, detail: item.stage.words, symbol: item.isArchived ? "archivebox" : "square.grid.2x2") {
                model.page = .board
                model.select(item.selection)
            }
        }
        let agents = model.agentItems.map { item in
            Entry(kind: .item, title: "\(item.id) · \(item.title)", detail: item.stage.words, symbol: "cpu") {
                model.page = .agents
                model.select(item.selection)
            }
        }
        let terms = query.split(separator: " ").map(String.init)
        let matching = (query.isEmpty ? places.filter { $0.detail.hasPrefix("⌘") } + commands
                        : places + shared + agents + commands + spaces).filter { entry in
            terms.allSatisfy { entry.title.localizedCaseInsensitiveContains($0) || entry.detail.localizedCaseInsensitiveContains($0) }
        }
        return Array(matching.prefix(40))
    }

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.12)
                .ignoresSafeArea()
                .onTapGesture { model.search = false }
            VStack(spacing: 0) {
                HStack {
                    Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                    TextField("Search items, places and commands", text: $query)
                        .textFieldStyle(.plain)
                        .font(.title3)
                        .focused($focused)
                        .onSubmit { open(highlighted) }
                }
                .padding(14)
                Divider()
                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 2) {
                            let results = results
                            if results.isEmpty { Text("No matches").foregroundStyle(.secondary).padding(8) }
                            ForEach(results.indices, id: \.self) { index in
                                let entry = results[index]
                                if index == 0 || results[index - 1].kind != entry.kind {
                                    Text(entry.kind.rawValue)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 8)
                                        .padding(.top, index == 0 ? 2 : 8)
                                }
                                Button { open(index) } label: {
                                    HStack(spacing: 8) {
                                        Image(systemName: entry.symbol).frame(width: 18).foregroundStyle(.secondary)
                                        Text(entry.title).lineLimit(1)
                                        Spacer(minLength: 8)
                                        Text(entry.detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                    }
                                    .padding(.horizontal, 8)
                                    .frame(height: 28)
                                    .background(index == highlighted ? Color.accentColor.opacity(0.16) : .clear,
                                                in: RoundedRectangle(cornerRadius: 6))
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .id(index)
                            }
                        }
                        .padding(8)
                    }
                    .onChange(of: highlighted) { _, index in proxy.scrollTo(index) }
                }
            }
            .frame(width: 560, height: 380)
            .liquidGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .shadow(color: .black.opacity(0.2), radius: 24, y: 10)
            .padding(.top, 80)
        }
        .onAppear { focused = true }
        .onChange(of: query) { _, _ in highlighted = 0 }
        .onKeyPress(.upArrow) { highlighted = max(0, highlighted - 1); return .handled }
        .onKeyPress(.downArrow) { highlighted = min(max(0, results.count - 1), highlighted + 1); return .handled }
        .onExitCommand { model.search = false }
    }

    private func open(_ index: Int) {
        let results = results
        guard results.indices.contains(index) else { return }
        let run = results[index].run
        model.search = false
        run()
    }
}
