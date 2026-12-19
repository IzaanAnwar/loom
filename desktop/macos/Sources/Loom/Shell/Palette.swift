import AppKit
import SwiftUI

/// ⌘K: one field over the page that finds items, agents, places, repos and commands. Up and down pick, Return opens or
/// runs, Esc or a click outside closes it. It and its scrim open together in 150 ms, and close quicker.
struct SearchPalette: View {
    @Bindable var model: TodayModel
    @State private var height: CGFloat = 800

    var body: some View {
        ZStack(alignment: .top) {
            if model.search {
                // The window steps back, sidebar and all, so the card is the one thing to look at; a click on it closes
                // search.
                Ink.scrim
                    .ignoresSafeArea()
                    .onTapGesture { close() }
                    .transition(.opacity)
                    .accessibilityHidden(true)
                // Its top at 22% of the window's height, as Spotlight sits, clear of the page's title.
                PaletteCard(model: model, close: close)
                    .padding(.top, height * 0.22)
                    // It fades and grows into place with its scrim, or under Reduce Motion is simply there, and leaves
                    // quicker than it came.
                    .transition(.asymmetric(insertion: Motion.reduced ? .identity : .scale(scale: 0.98, anchor: .top).combined(with: .opacity),
                                            removal: .opacity.animation(Motion.leave)))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        .motion(model.search ? Motion.appear : Motion.leave, value: model.search)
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
        /// What leads a line: an item's status and an agent's own mark, so a result reads like the line it opens.
        enum Mark { case symbol(String), item(BoardItem), agent(AgentBoard.LiveSession) }
        let kind: Kind
        let title: String
        var detail = ""
        /// Words it is found by beyond its title and detail: an item's full title behind its short name.
        var also = ""
        let mark: Mark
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
            Rectangle().fill(Ink.line).frame(height: 1)
            keys
        }
        .font(TextStyle.body)
        .frame(width: Metrics.palette)
        .background(shape.fill(Ink.card).elevation(.spotlight))
        .overlay(shape.strokeBorder(Ink.line))
        .clipShape(shape)
        .onChange(of: model.query) { highlighted = 0 }
        .onAppear { focused = true }
        // A field that takes focus selects its text; a query already there keeps the caret at its end instead, so the
        // next key adds to it rather than replacing it.
        .onChange(of: focused) { _, isFocused in
            guard isFocused, !model.query.isEmpty else { return }
            Task { @MainActor in
                guard let editor = NSApp.keyWindow?.firstResponder as? NSTextView else { return }
                editor.setSelectedRange(NSRange(location: (editor.string as NSString).length, length: 0))
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Search")
        .accessibilityAddTraits(.isModal)
    }

    private func row(_ entry: Entry) -> some View {
        HStack(spacing: 10) {
            Group {
                switch entry.mark {
                case .symbol(let name): Image(systemName: name).font(Glyph.row).foregroundStyle(Ink.secondary)
                case .item(let item): StatusMark(place: item.place, stage: item.stage, ended: item.ended)
                case .agent(let session):
                    AgentMark(name: session.name, state: session.state, minutes: session.minutes, size: 16, isStopped: session.endedAt != nil)
                }
            }
            .frame(width: 18)
            Text(entry.title).foregroundStyle(Ink.label).lineLimit(1)
            Spacer(minLength: 8)
            Text(entry.detail).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
        }
        .padding(.horizontal, 10)
        .frame(height: 32)
        .contentShape(Rectangle())
    }

    /// The keys that work here, said once at the foot rather than learned by trying.
    private var keys: some View {
        HStack(spacing: 14) {
            ForEach([("↑↓", "Move"), ("↩", "Open"), ("esc", "Close")], id: \.0) { key, word in
                HStack(spacing: 5) {
                    Text(key).foregroundStyle(Ink.secondary)
                    Text(word).foregroundStyle(Ink.tertiary)
                }
            }
            Spacer()
        }
        .font(TextStyle.footnote)
        .padding(.horizontal, 18)
        .frame(height: 30)
        .accessibilityHidden(true)
    }

    private var results: [Entry] {
        let places = Destination.places.flatMap { page in
            ([page.title] + (model.query.isEmpty ? [] : page.aliases)).map { name in
                Entry(kind: .place, title: name, detail: name == page.title ? "⌘\(String(page.shortcut.character))" : "in \(page.title)",
                      mark: .symbol(page.symbol)) {
                    if page == .insights { model.insightsTab = InsightsPage.Tab(alias: name) }
                    model.page = page
                }
            }
        } + [Entry(kind: .place, title: "Settings", detail: "⌘,", mark: .symbol("gearshape")) { model.openSettings() }]
        let agents = model.liveSessions.map { session in
            // The sidebar's own second line, so an agent reads the same in both places.
            let line = session.sidebarLine(oldestAsk: model.oldestAsk(from: session.name), now: .now)
            return Entry(kind: .agent, title: session.name, detail: line.shown + (line.age.map { " · \($0)" } ?? ""),
                         mark: .agent(session)) { model.showAgent(session.id) }
        }
        let commands = model.actions.filter { $0.isEnabled && $0.menu != .navigate && $0.id != "search" }.map { action in
            Entry(kind: .command, title: action.title, detail: action.shortcutText, mark: .symbol(action.symbol), run: action.run)
        }
        guard !model.query.trimmed.isEmpty else { return places + agents + commands }
        let spaces = model.shell.spaces.map { space in
            Entry(kind: .space, title: space.name, detail: space.repo, mark: .symbol("folder")) { model.shell.spaceKey = space.key }
        }
        let shared = model.sharedItems.map { item in
            Entry(kind: .item, title: item.short, detail: StageTrack.name(item.stage), also: item.title,
                  mark: item.isArchived ? .symbol("archivebox") : .item(item)) {
                model.shell.grouping = .shared
                model.page = .work
                model.select(item.selection)
            }
        }
        let items = model.agentItems.map { item in
            Entry(kind: .item, title: item.short, detail: "\(item.id) · \(item.place?.title ?? StageTrack.name(item.stage))", also: item.title,
                  mark: .item(item)) {
                if model.shell.grouping == .shared { model.shell.grouping = .status }
                model.page = .work
                model.select(item.selection)
            }
        }
        let terms = model.query.split(separator: " ")
        // A place's old names are many and short, so items come first and only places and commands named this follow.
        let matching = (shared + items + agents + places + spaces + commands).filter { entry in
            terms.allSatisfy { term in
                [entry.title, entry.detail, entry.also].contains { $0.localizedCaseInsensitiveContains(term) }
            }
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
