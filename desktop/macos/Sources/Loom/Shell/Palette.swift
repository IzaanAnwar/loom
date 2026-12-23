import AppKit
import SwiftUI

/// ⌘K: one field over the page that searches everything loom knows (items, decisions, PRs, room messages, sessions,
/// what the owner said and agents answered, docs) and finds agents, places, repos and commands. Up and down pick,
/// Return opens a row where it matched or runs a command, Tab narrows to a kind, Esc or a click outside closes it. It
/// and its scrim open together in 150 ms, and close quicker.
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
    @State private var search: PaletteSearch
    @FocusState private var focused: Bool

    init(model: TodayModel, close: @escaping () -> Void) {
        self.model = model
        self.close = close
        _search = State(initialValue: PaletteSearch { [weak model] in model?.client })
    }

    struct Entry {
        enum Kind: String { case place = "Places", agent = "Agents", command = "Commands", item = "Items", space = "Repos" }
        /// What leads a line: an item's status and an agent's own mark, so a result reads like the line it opens.
        enum Mark { case symbol(String), item(BoardItem), agent(AgentBoard.LiveSession) }
        let kind: Kind
        let title: String
        var detail = ""
        /// Words it is found by beyond its title and detail: an item's full title behind its short name.
        var also = ""
        /// A hub item: loom's search on this Mac does not hold it, so it is always matched here.
        var isShared = false
        let mark: Mark
        let run: () -> Void
    }

    /// One line of the list: a place, agent or command found here, or a row loom's search found.
    struct Line: Identifiable {
        enum Content { case entry(Entry), hit(SearchHit, rank: Int?) }
        let id: String
        let section: String
        let content: Content
    }

    var body: some View {
        let lines = lines
        let shape = RoundedRectangle(cornerRadius: Radius.sheet, style: .continuous)
        VStack(spacing: 0) {
            TextField("Search work, room, sessions and docs", text: $model.query)
                .textFieldStyle(.plain)
                .font(TextStyle.field)
                .foregroundStyle(Ink.label)
                .focused($focused)
                .padding(.horizontal, 18)
                .frame(height: 50)
                .onSubmit { if lines.indices.contains(highlighted) { open(lines[highlighted]) } }
                .onKeyPress(.downArrow) { highlighted = min(max(0, lines.count - 1), highlighted + 1); return .handled }
                .onKeyPress(.upArrow) { highlighted = max(0, highlighted - 1); return .handled }
                .onKeyPress(.tab) { step(filter: 1); return .handled }
                .onKeyPress(.escape) { close(); return .handled }
                .accessibilityLabel("Search")
            if !model.query.trimmed.isEmpty { filters }
            Rectangle().fill(Ink.line).frame(height: 1)
            if let corrected = search.corrected {
                notice("Showing results for “\(corrected)”")
            } else if let suggestion = search.answer?.suggestion {
                Button { model.query = suggestion } label: {
                    notice("Did you mean “\(suggestion)”?")
                }
                .buttonStyle(.plain(scale: 1))
            }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(lines.indices, id: \.self) { index in
                            let line = lines[index]
                            if index == 0 || lines[index - 1].section != line.section {
                                Text(line.section)
                                    .font(TextStyle.caption)
                                    .foregroundStyle(Ink.tertiary)
                                    .padding(.horizontal, 12)
                                    .padding(.top, index == 0 ? 4 : 12)
                                    .padding(.bottom, 4)
                                    .accessibilityAddTraits(.isHeader)
                            }
                            Button { open(line) } label: { row(line) }
                                .buttonStyle(.row(selected: index == highlighted))
                                .accessibilityAddTraits(index == highlighted ? .isSelected : [])
                                .onHover { if $0 { highlighted = index } }
                                .id(index)
                        }
                        if lines.isEmpty { empty }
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
        .onChange(of: model.query, initial: true) {
            highlighted = 0
            search.ask(model.query)
        }
        .onChange(of: search.filter) { highlighted = 0 }
        .onAppear { focused = true }
        .onDisappear { search.closed() }
        .task { await search.loadRecentPrompts() }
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

    /// The kinds to narrow to; Tab steps through them.
    private var filters: some View {
        HStack(spacing: 4) {
            ForEach(SearchFilter.allCases, id: \.self) { filter in
                let on = search.filter == filter
                Button { search.filter = filter } label: {
                    Text(filter.label)
                        .font(TextStyle.caption)
                        .foregroundStyle(on ? Ink.label : Ink.secondary)
                        .padding(.horizontal, 8)
                        .frame(height: 22)
                        .background(Capsule().fill(on ? Ink.selected : Color.clear))
                        .overlay(Capsule().strokeBorder(on ? Color.clear : Ink.line))
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain(scale: 1))
                .accessibilityAddTraits(on ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.bottom, 8)
    }

    private func notice(_ text: String) -> some View {
        Text(text)
            .font(TextStyle.callout)
            .foregroundStyle(Ink.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 18)
            .padding(.vertical, 8)
            .background(Ink.fill)
    }

    @ViewBuilder private var empty: some View {
        if model.query.trimmed.isEmpty { EmptyView() }
        else if search.pending { LoadingMark().frame(maxWidth: .infinity).padding(.vertical, 14) }
        else {
            Text("Nothing matches “\(model.query.trimmed)”.")
                .foregroundStyle(Ink.tertiary)
                .padding(.horizontal, 12)
                .padding(.vertical, 14)
        }
    }

    @ViewBuilder private func row(_ line: Line) -> some View {
        switch line.content {
        case .entry(let entry): entryRow(entry)
        case .hit(let hit, _): hitRow(hit)
        }
    }

    private func entryRow(_ entry: Entry) -> some View {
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

    /// A search row: what it is, where it matched with the words searched for in weight, and where it stands.
    private func hitRow(_ hit: SearchHit) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Group {
                if let item = hit.workID.flatMap({ id in model.agentItems.first { $0.id == id } }), hit.kind == .item || hit.kind == .handoff {
                    StatusMark(place: item.place, stage: item.stage, ended: item.ended)
                } else {
                    Image(systemName: hit.kind.symbol).font(Glyph.row).foregroundStyle(Ink.secondary)
                }
            }
            .frame(width: 18, height: 18)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text(hit.title).font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(1)
                    Spacer(minLength: 8)
                    if let right = right(of: hit) {
                        Text(right).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
                    }
                }
                if !hit.snippet.isEmpty {
                    snippet(hit).font(TextStyle.detail).foregroundStyle(Ink.secondary).lineLimit(2)
                }
                if let reply = hit.reply {
                    Text("\(Text("Agent replied · ").foregroundStyle(Ink.tertiary))\(reply)")
                        .font(TextStyle.detail).foregroundStyle(Ink.secondary).lineLimit(1)
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .contentShape(Rectangle())
    }

    private func snippet(_ hit: SearchHit) -> Text {
        let lead = hit.bySense ? "similar · " : (hit.place.isEmpty ? "" : "\(hit.place) · ")
        var text = Text(lead).foregroundStyle(Ink.tertiary)
        for run in hit.runs {
            let part = run.hit ? Text(run.text).fontWeight(.semibold).foregroundStyle(Ink.label) : Text(run.text)
            text = Text("\(text)\(part)")
        }
        if hit.more > 0 { text = Text("\(text)\(Text("  +\(hit.more)").foregroundStyle(Ink.tertiary))") }
        return text
    }

    /// The owner's own messages say when, to the minute; anything else its state.
    private func right(of hit: SearchHit) -> String? {
        if hit.kind == .prompt, let when = hit.at.loomDate {
            return [hit.session, when.formatted(date: .abbreviated, time: .shortened)].compactMap { $0 }.joined(separator: " · ")
        }
        return hit.state
    }

    /// The keys that work here, and what is not up to date, said once at the foot rather than learned by trying.
    private var keys: some View {
        HStack(spacing: 14) {
            ForEach([("↑↓", "Move"), ("↩", "Open"), ("⇥", "Narrow"), ("esc", "Close")], id: \.0) { key, word in
                HStack(spacing: 5) {
                    Text(key).foregroundStyle(Ink.secondary)
                    Text(word).foregroundStyle(Ink.tertiary)
                }
            }
            Spacer()
            if let status = search.failure ?? search.answer?.index.line {
                Text(status).foregroundStyle(Ink.tertiary).lineLimit(1)
            }
        }
        .font(TextStyle.footnote)
        .padding(.horizontal, 18)
        .frame(height: 30)
    }

    private func step(filter by: Int) {
        let all = SearchFilter.allCases
        let at = all.firstIndex(of: search.filter) ?? 0
        search.filter = all[(at + by + all.count) % all.count]
    }

    private var lines: [Line] {
        let entries = entries
        let query = model.query.trimmed
        guard !query.isEmpty else {
            let recent = search.recents.opened.compactMap(\.hit).map { Line(id: "o-\($0.id)", section: "Recent", content: .hit($0, rank: nil)) }
            let prompts = search.recentPrompts.map { Line(id: "p-\($0.id)", section: "Your last prompts", content: .hit($0, rank: nil)) }
            return recent + prompts + entries.map { Line(id: "e-\($0.kind.rawValue)-\($0.title)", section: $0.kind.rawValue, content: .entry($0)) }
        }
        var out: [Line] = []
        var rank = 0
        if let answer = search.answer {
            for section in SearchSections.build(answer, filter: search.filter) {
                for hit in section.hits {
                    rank += 1
                    out.append(Line(id: "h-\(hit.id)", section: section.title, content: .hit(hit, rank: rank)))
                }
            }
        }
        // Until loom answers, the items this window holds; after, the places, agents and commands named this.
        let here = entries.filter { search.answer == nil || $0.kind != .item || $0.isShared }
        let named = search.filter == .everything ? here : here.filter { $0.kind == .item && search.filter == .items }
        out += named.prefix(search.answer == nil ? 60 : 6).map {
            Line(id: "e-\($0.kind.rawValue)-\($0.title)-\($0.detail)", section: search.answer == nil ? $0.kind.rawValue : "Go to", content: .entry($0))
        }
        return out
    }

    private var entries: [Entry] {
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
            Entry(kind: .item, title: item.short, detail: StageTrack.name(item.stage), also: item.title, isShared: true,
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

    private func open(_ line: Line) {
        switch line.content {
        case .entry(let entry):
            close()
            entry.run()
        case .hit(let hit, let rank):
            search.opened(hit, rank: rank)
            close()
            go(to: hit)
        }
    }

    /// Opens a hit where it matched: the item at its field, the ask, the conversation at its moment, or the text.
    private func go(to hit: SearchHit) {
        switch SearchOpening.of(hit) {
        case .item(let id, let field):
            if model.shell.grouping == .shared { model.shell.grouping = .status }
            model.page = .work
            model.select(.agent(id))
            model.wantedItemField = field
        case .decision(let id): model.showAsk(id)
        case .session(let id): model.showSession(id)
        case .link(let url): NSWorkspace.shared.open(url)
        case .mistakes: model.go(to: .insights)
        case .moment, .preview, .run: model.searchPreview = hit
        }
    }
}
