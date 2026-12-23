import AppKit
import SwiftUI

/// ⌘K: one field over the page that searches everything loom knows (items, decisions, PRs, room messages, sessions,
/// what the owner said and agents answered, docs) and finds agents, places, repos and commands. Up and down pick,
/// Return opens a row where it matched or runs a command (it waits for the answer while one is coming), ⌥Return opens
/// the item a message led to, Tab and Shift-Tab narrow to a kind, Esc or a click outside closes it. It and its scrim
/// open together in 150 ms, and close quicker.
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

    /// The search is logged before its words are cleared, so a palette closed without a click still counts.
    private func close() {
        model.paletteSearch.closed()
        model.search = false
        model.query = ""
    }
}

private struct PaletteCard: View {
    @Bindable var model: TodayModel
    let close: () -> Void
    @Bindable private var search: PaletteSearch
    /// The row picked, by its id, so it stays picked when a newer answer moves it.
    @State private var picked: String?
    /// Return came before the answer: it opens the picked row once the answer is in (with ⌥, the item a message
    /// led to).
    @State private var opening: Bool?
    @FocusState private var focused: Bool

    init(model: TodayModel, close: @escaping () -> Void) {
        self.model = model
        self.close = close
        search = model.paletteSearch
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

    /// One line of the list: a place, agent or command found here, a row loom's search found, or one of the lines
    /// that change the search (the words as typed, a spelling nearby, a filter to take off, a kind's other rows).
    struct Line: Identifiable {
        enum Content {
            case entry(Entry)
            case hit(SearchHit, rank: Int?)
            case typed(corrected: String, typed: String)
            case suggestion(String)
            case relax(SearchChip)
            case more(Int, SearchFilter)
        }
        let id: String
        let section: String
        let content: Content

        /// What VoiceOver says when the line is picked.
        var spoken: String {
            switch content {
            case .entry(let entry): [entry.title, entry.detail].filter { !$0.isEmpty }.joined(separator: ", ")
            case .hit(let hit, _): [hit.kind.name, hit.title, hit.state].compactMap { $0 }.joined(separator: ", ")
            case .typed(_, let typed): "Search instead for \(typed)"
            case .suggestion(let word): "Did you mean \(word)?"
            case .relax(let chip): "Remove \(chip.kind) \(chip.label)"
            case .more(let n, let filter): "\(n) more in \(filter.label)"
            }
        }
    }

    var body: some View {
        let lines = lines
        let at = index(in: lines)
        let shape = RoundedRectangle(cornerRadius: Radius.sheet, style: .continuous)
        VStack(spacing: 0) {
            TextField("Search work, room, sessions and docs", text: $model.query)
                .textFieldStyle(.plain)
                .font(TextStyle.field)
                .foregroundStyle(Ink.label)
                .focused($focused)
                .padding(.horizontal, 18)
                .frame(height: 50)
                .onKeyPress(keys: [.return]) { press in
                    submit(lines, at: at, alt: press.modifiers.contains(.option))
                    return .handled
                }
                .onKeyPress(.downArrow) { move(lines, from: at, by: 1); return .handled }
                .onKeyPress(.upArrow) { move(lines, from: at, by: -1); return .handled }
                // Shift-Tab arrives as Tab with Shift, or as the back-tab character.
                .onKeyPress(keys: [.tab, KeyEquivalent("\u{19}")]) { press in
                    step(filter: press.modifiers.contains(.shift) || press.key == KeyEquivalent("\u{19}") ? -1 : 1)
                    return .handled
                }
                .onKeyPress(.escape) { close(); return .handled }
                .accessibilityLabel("Search")
                .accessibilityValue(lines.indices.contains(at) ? lines[at].spoken : "")
            if !model.query.trimmed.isEmpty {
                Segments(selection: $search.filter, options: SearchFilter.allCases.map { ($0, $0.label) })
                    .padding(.horizontal, 14)
                    .padding(.bottom, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let chips = search.answer?.chips, !chips.isEmpty { chipRow(chips) }
            }
            Rectangle().fill(Ink.line).frame(height: 1)
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(lines.indices, id: \.self) { index in
                            let line = lines[index]
                            if index == 0 || lines[index - 1].section != line.section, !line.section.isEmpty {
                                Text(line.section)
                                    .font(TextStyle.caption)
                                    .foregroundStyle(Ink.tertiary)
                                    .padding(.horizontal, 12)
                                    .padding(.top, index == 0 ? 4 : 12)
                                    .padding(.bottom, 4)
                                    .accessibilityAddTraits(.isHeader)
                            }
                            Button { open(line, alt: false) } label: { row(line) }
                                .buttonStyle(.row(selected: index == at))
                                .accessibilityLabel(line.spoken)
                                .accessibilityAddTraits(index == at ? .isSelected : [])
                                .onHover { if $0 { picked = line.id } }
                                .id(line.id)
                        }
                        if lines.isEmpty { empty }
                    }
                    .padding(6)
                }
                .frame(maxHeight: Metrics.paletteList)
                .fixedSize(horizontal: false, vertical: true)
                .onChange(of: picked) { _, id in if let id { proxy.scrollTo(id) } }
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
            picked = nil
            opening = nil
            search.ask(model.query)
        }
        .onChange(of: search.filter) { picked = nil }
        // A Return that came early opens the row once the answer to the newest words is in.
        .onChange(of: search.pending) { _, waiting in
            guard !waiting, let alt = opening else { return }
            opening = nil
            let now = self.lines
            let at = index(in: now)
            if now.indices.contains(at) { open(now[at], alt: alt) }
        }
        .onChange(of: search.answer?.correctedFrom) { _, typed in
            guard let typed, let corrected = search.answer?.query else { return }
            AccessibilityNotification.Announcement("No results for \(typed). Showing results for \(corrected).").post()
        }
        .onAppear { focused = true }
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

    /// The filters the words hold, each with a way to take it off.
    private func chipRow(_ chips: [SearchChip]) -> some View {
        HStack(spacing: 6) {
            ForEach(chips, id: \.token) { chip in
                HStack(spacing: 2) {
                    Text("\(chip.kind): \(chip.label)").font(TextStyle.caption).foregroundStyle(Ink.secondary)
                    IconButton("xmark", help: "Remove \(chip.kind) \(chip.label)") { model.query = chip.removed(from: model.query) }
                        .controlSize(.mini)
                }
                .padding(.leading, 8)
                .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.bottom, 8)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Filters")
    }

    @ViewBuilder private var empty: some View {
        if model.query.trimmed.isEmpty { EmptyView() }
        else if search.pending { LoadingMark().frame(maxWidth: .infinity).padding(.vertical, 14) }
        else {
            Text(search.failure ?? "Nothing matches “\(model.query.trimmed)”.")
                .foregroundStyle(Ink.tertiary)
                .padding(.horizontal, 12)
                .padding(.vertical, 14)
        }
    }

    @ViewBuilder private func row(_ line: Line) -> some View {
        switch line.content {
        case .entry(let entry): entryRow(entry)
        case .hit(let hit, _): hitRow(hit)
        case .typed(let corrected, let typed):
            actionRow("arrow.uturn.backward", "Showing results for “\(corrected)”", action: "Search instead for “\(typed)”")
        case .suggestion(let word): actionRow("text.magnifyingglass", "Did you mean “\(word)”?", action: nil)
        case .relax(let chip): actionRow("line.3.horizontal.decrease", "Remove \(chip.kind): \(chip.label)", action: "Nothing matches with it")
        case .more(let n, let filter): actionRow("ellipsis", "\(n) more in \(filter.label)", action: nil)
        }
    }

    /// A line that changes the search rather than opening something.
    private func actionRow(_ symbol: String, _ title: String, action: String?) -> some View {
        HStack(spacing: 10) {
            Image(systemName: symbol).font(Glyph.row).foregroundStyle(Ink.secondary).frame(width: 18).accessibilityHidden(true)
            Text(title).foregroundStyle(Ink.label).lineLimit(1)
            Spacer(minLength: 8)
            if let action { Text(action).font(TextStyle.callout).foregroundStyle(Ink.accent).lineLimit(1) }
        }
        .padding(.horizontal, 10)
        .frame(height: 32)
        .contentShape(Rectangle())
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
            .accessibilityHidden(true)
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
            .accessibilityLabel(hit.kind.name)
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

    /// The keys that work here, and what is not up to date, said once at the foot rather than learned by trying. The
    /// keys are for the eye; VoiceOver reads only the status.
    private var keys: some View {
        HStack(spacing: 14) {
            HStack(spacing: 14) {
                ForEach([("↑↓", "Move"), ("↩", "Open"), ("⇥", "Narrow"), ("esc", "Close")], id: \.0) { key, word in
                    HStack(spacing: 5) {
                        Text(key).foregroundStyle(Ink.secondary)
                        Text(word).foregroundStyle(Ink.tertiary)
                    }
                }
            }
            .accessibilityHidden(true)
            Spacer()
            if let status = search.failure ?? search.answer?.index.line {
                Text(status).foregroundStyle(Ink.tertiary).lineLimit(1)
            }
        }
        .font(TextStyle.footnote)
        .padding(.horizontal, 18)
        .frame(height: 30)
    }

    /// Where the picked row is now; the first row when it is gone or none was picked.
    private func index(in lines: [Line]) -> Int {
        guard let picked, let at = lines.firstIndex(where: { $0.id == picked }) else { return 0 }
        return at
    }

    private func move(_ lines: [Line], from at: Int, by step: Int) {
        guard !lines.isEmpty else { return }
        let next = min(max(0, at + step), lines.count - 1)
        picked = lines[next].id
        AccessibilityNotification.Announcement(lines[next].spoken).post()
    }

    private func step(filter by: Int) {
        let all = SearchFilter.allCases
        let at = all.firstIndex(of: search.filter) ?? 0
        search.filter = all[(at + by + all.count) % all.count]
        AccessibilityNotification.Announcement("Showing \(search.filter.label)").post()
    }

    /// Return: a command runs at once; a search row waits for the newest words' answer, as the board's does.
    private func submit(_ lines: [Line], at: Int, alt: Bool) {
        var isCommand = false
        if lines.indices.contains(at), case .entry(let entry) = lines[at].content { isCommand = entry.kind == .command }
        if search.pending, !model.query.trimmed.isEmpty, !isCommand {
            opening = alt
            return
        }
        if lines.indices.contains(at) { open(lines[at], alt: alt) }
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
            if let typed = answer.correctedFrom {
                out.append(Line(id: "typed", section: "", content: .typed(corrected: answer.query, typed: typed)))
            } else if let word = answer.suggestion {
                out.append(Line(id: "suggestion", section: "", content: .suggestion(word)))
            }
            if answer.total == 0, let chip = answer.relax {
                out.append(Line(id: "relax", section: "", content: .relax(chip)))
            }
            for section in SearchSections.build(answer, filter: search.filter) {
                for hit in section.hits {
                    rank += 1
                    out.append(Line(id: "h-\(hit.id)", section: section.title, content: .hit(hit, rank: rank)))
                }
                if search.filter == .everything, section.more > 0, let narrows = section.narrows {
                    out.append(Line(id: "more-\(section.title)", section: section.title, content: .more(section.more, narrows)))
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

    private func open(_ line: Line, alt: Bool) {
        switch line.content {
        case .entry(let entry):
            close()
            entry.run()
        case .hit(let hit, let rank):
            search.opened(hit, rank: rank)
            close()
            model.open(hit, ledTo: alt)
        case .typed: search.searchTyped()
        case .suggestion(let word): model.query = word
        case .relax(let chip): model.query = chip.removed(from: model.query)
        case .more(_, let filter): search.filter = filter
        }
    }
}
