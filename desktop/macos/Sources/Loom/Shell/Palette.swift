// Search adapted from OpenBoard's SearchPalette.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

/// ⌘K: one field over the page that finds items, agents, places, repos and commands. Up and down pick, Return opens or
/// runs, Esc or a click outside closes it. It opens with a short fade and a slight grow, and closes quicker.
struct SearchPalette: View {
    @Bindable var model: TodayModel

    var body: some View {
        ZStack(alignment: .top) {
            if model.search {
                // Barely there: it only takes the click that closes search; the card's shadow sets it apart.
                Color.black.opacity(0.04)
                    .ignoresSafeArea()
                    .onTapGesture { close() }
                    .transition(.opacity)
                    .accessibilityHidden(true)
                PaletteCard(model: model, close: close)
                    .padding(.top, 110)
                    // Opaque from its first frame; it only grows into place, or under Reduce Motion is simply there, and
                    // leaves quicker than it came.
                    .transition(.asymmetric(insertion: Motion.reduced ? .identity : .scale(scale: 0.975, anchor: .top),
                                            removal: .opacity.animation(.easeOut(duration: 0.1))))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .motion(model.search ? Motion.page : Motion.leave, value: model.search)
    }

    private func close() {
        model.search = false
        model.query = ""
    }
}

private struct PaletteCard: View {
    @Bindable var model: TodayModel
    let close: () -> Void
    @State private var highlighted = 0
    @FocusState private var focused: Bool

    struct Entry {
        enum Kind: String { case place = "Places", agent = "Agents", command = "Commands", item = "Items", space = "Repos" }
        let kind: Kind
        let title: String
        var detail = ""
        let symbol: String
        let run: () -> Void
    }

    var body: some View {
        let results = results
        let shape = RoundedRectangle(cornerRadius: Radius.sheet, style: .continuous)
        VStack(spacing: 0) {
            TextField("Search work, agents and pages", text: $model.query)
                .textFieldStyle(.plain)
                .font(TextStyle.field)
                .foregroundStyle(Ink.label)
                .focused($focused)
                .padding(.horizontal, 18)
                .frame(height: 50)
                .onSubmit { if results.indices.contains(highlighted) { open(results[highlighted]) } }
                .onKeyPress(.downArrow) { highlighted = min(max(0, results.count - 1), highlighted + 1); return .handled }
                .onKeyPress(.upArrow) { highlighted = max(0, highlighted - 1); return .handled }
                .onKeyPress(.escape) { close(); return .handled }
                .accessibilityLabel("Search")
            Rectangle().fill(Ink.line).frame(height: 1)
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(results.indices, id: \.self) { index in
                            let entry = results[index]
                            if index == 0 || results[index - 1].kind != entry.kind {
                                Text(entry.kind.rawValue)
                                    .font(TextStyle.caption)
                                    .foregroundStyle(Ink.tertiary)
                                    .padding(.horizontal, 12)
                                    .padding(.top, index == 0 ? 4 : 12)
                                    .padding(.bottom, 4)
                                    .accessibilityAddTraits(.isHeader)
                            }
                            Button { open(entry) } label: { row(entry) }
                                .buttonStyle(.row(selected: index == highlighted))
                                .accessibilityAddTraits(index == highlighted ? .isSelected : [])
                                .onHover { if $0 { highlighted = index } }
                                .id(index)
                        }
                        if results.isEmpty {
                            Text("Nothing matches “\(model.query.trimmed)”.")
                                .foregroundStyle(Ink.tertiary)
                                .padding(.horizontal, 12)
                                .padding(.vertical, 14)
                        }
                    }
                    .padding(6)
                }
                .frame(maxHeight: Metrics.paletteList)
                .fixedSize(horizontal: false, vertical: true)
                .onChange(of: highlighted) { _, index in proxy.scrollTo(index) }
            }
        }
        .font(TextStyle.body)
        .frame(width: Metrics.palette)
        .background(shape.fill(Ink.card).elevation(.spotlight))
        .overlay(shape.strokeBorder(Ink.line))
        .clipShape(shape)
        .onChange(of: model.query) { highlighted = 0 }
        .onAppear { focused = true }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Search")
        .accessibilityAddTraits(.isModal)
    }

    private func row(_ entry: Entry) -> some View {
        HStack(spacing: 10) {
            Image(systemName: entry.symbol).font(Glyph.row).foregroundStyle(Ink.secondary).frame(width: 18)
            Text(entry.title).foregroundStyle(Ink.label).lineLimit(1)
            Spacer(minLength: 8)
            Text(entry.detail).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
        }
        .padding(.horizontal, 10)
        .frame(height: 32)
        .contentShape(Rectangle())
    }

    private var results: [Entry] {
        let places = Destination.places.flatMap { page in
            ([page.title] + (model.query.isEmpty ? [] : page.aliases)).map { name in
                Entry(kind: .place, title: name, detail: name == page.title ? "⌘\(String(page.shortcut.character))" : "in \(page.title)",
                      symbol: page.symbol) {
                    if page == .insights { model.insightsTab = InsightsPage.Tab(alias: name) }
                    model.page = page
                }
            }
        } + [Entry(kind: .place, title: "Settings", detail: "⌘,", symbol: "gearshape") { model.openSettings() }]
        let agents = model.liveSessions.map { session in
            Entry(kind: .agent, title: session.name, detail: session.line, symbol: "person") { model.showAgent(session.id) }
        }
        let commands = model.actions.filter { $0.isEnabled && $0.menu != .navigate && $0.id != "search" }.map { action in
            Entry(kind: .command, title: action.title, detail: action.shortcutText, symbol: action.symbol, run: action.run)
        }
        guard !model.query.trimmed.isEmpty else { return places + agents + commands }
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
        let items = model.agentItems.map { item in
            Entry(kind: .item, title: item.title, detail: "\(item.id) · \(item.place?.title ?? StageTrack.name(item.stage))", symbol: "text.alignleft") {
                if model.shell.grouping == .shared { model.shell.grouping = .status }
                model.page = .work
                model.select(item.selection)
            }
        }
        let terms = model.query.split(separator: " ")
        // A place's old names are many and short, so items come first and only places and commands named this follow.
        let matching = (shared + items + agents + places + spaces + commands).filter { entry in
            terms.allSatisfy { entry.title.localizedCaseInsensitiveContains($0) || entry.detail.localizedCaseInsensitiveContains($0) }
        }
        let best = matching.filter { $0.title.localizedCaseInsensitiveCompare(model.query.trimmed) == .orderedSame }
        let rest = matching.filter { $0.title.localizedCaseInsensitiveCompare(model.query.trimmed) != .orderedSame }
        return Array((best + rest).prefix(60))
    }

    private func open(_ entry: Entry) {
        close()
        entry.run()
    }
}
