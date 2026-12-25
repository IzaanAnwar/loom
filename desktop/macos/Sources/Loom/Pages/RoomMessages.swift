import SwiftUI

/// A conversation: a channel (everyone, a repo, an item's thread), a person, or a teammate's session. Its messages
/// oldest first, the box at the foot, and one message's thread sliding in beside it.
struct RoomConversation: View {
    let model: TodayModel
    let target: RoomTarget
    let title: String
    /// The item an item thread is about.
    let work: String?
    @State private var data: PageData
    /// The messages as the list shows them, made again only when an answer or an earlier page arrives.
    @State private var lines: [MessageLine]
    @State private var older: [JSON] = []
    @State private var before: JSON?
    @State private var notes = false
    /// The thread the column shows, and the one the feed marks: the mark moves on the click, the column once the
    /// thread is read (at most half a second), so the old thread stays until the new one can draw.
    @State private var thread: String?
    @State private var picked: String?
    /// Whether the column beside the feed is open. The thread stays in it while it closes, so it never empties first.
    @State private var isColumnOpen = false
    @State private var draft = ""
    @State private var asRequest = false
    /// Who a message in an item's channel reaches now (`room.thread`'s `reaches`).
    @State private var reaches: JSON?
    /// Why loom could not say who it reaches, said where the caption would.
    @State private var reachError: String?
    /// Too narrow for the feed and a thread side by side: the thread takes the feed's place, with a way back.
    @State private var isNarrow = false

    init(model: TodayModel, target: RoomTarget, title: String, work: String?) {
        self.model = model
        self.target = target
        self.title = title
        self.work = work
        let data = PageData(.roomStream, args: Self.streamArgs(target) ?? [:], answered: model)
        _data = State(initialValue: data)
        _lines = State(initialValue: Self.lines(target, older: [], page: data.value))
    }

    /// A person's and a teammate session's messages live in the room's one stream: only theirs, folded and dated.
    private static func lines(_ target: RoomTarget, older: [JSON], page: JSON?) -> [MessageLine] {
        let posts = (older + (page?["posts"].array ?? [])).map(RoomPost.init)
        let mine: [RoomPost] = switch target {
        case .person(let person):
            posts.filter { post in
                [post.to, post.fromActor, post.fromName, post.who].compactMap { $0 }
                    .contains { $0 == person || $0.hasPrefix(person + "/") || $0.hasSuffix(":" + person) }
            }
        case .teammateSession(let address):
            posts.filter { [$0.to, $0.who, $0.fromName].contains(address) }
        default: posts
        }
        return MessageLine.lines(mine)
    }

    /// What the conversation reads first, for a target that is a conversation.
    static func streamArgs(_ target: RoomTarget) -> JSON? {
        switch target {
        case .channel, .person, .teammateSession: ["channel": .string(channel(of: target)), "notices": false]
        default: nil
        }
    }

    private static func channel(of target: RoomTarget) -> String {
        if case .channel(let id) = target { return id }
        return "all"
    }

    /// Who a message goes to: a person, a teammate's session, a repo's channel, an item's sessions, or everyone.
    private var to: String {
        switch target {
        case .person(let id): id
        case .teammateSession(let address): address
        case .channel(let id) where id.hasPrefix("repo:"): id
        default: work.map(ItemReach.address) ?? "all"
        }
    }

    /// A person or session the hub lists is a teammate on another laptop, never a local session of that name.
    private var toTeammate: Bool {
        switch target {
        case .person, .teammateSession: true
        default: false
        }
    }

    private var placeholder: String {
        if work != nil { return "Message the thread" }
        return to == "all" ? "Message everyone" : "Message \(title)"
    }

    /// When the reader will see it.
    private var hint: String {
        switch target {
        case .person: "They get it on their laptops at once."
        case .teammateSession: "That session reads it after its next step."
        default:
            if work == nil || to == "all" { "Everyone in the room gets it." }
            else if let reachError { "loom can’t say who it reaches: \(reachError)" }
            else { ItemReach.caption(reaches) }
        }
    }

    var body: some View {
        HStack(spacing: 0) {
            // Narrow, the thread takes the feed's place in the click's frame, as Mail does: one or the other, never both.
            if !(isNarrow && thread != nil) { feed }
            if isNarrow {
                if let thread { threadView(thread).frame(maxWidth: .infinity) }
            } else {
                column
            }
        }
        .clipped()
        .closesOnEscape(thread != nil) { open(nil) }
        .onGeometryChange(for: Bool.self) { $0.size.width < 1100 } action: { isNarrow = $0 }
        .environment(\.roomThreadWork, work)
        .onExitCommand { if thread != nil { open(nil) } }
        .onChange(of: "\(data.value != nil)|\(String(describing: model.openAt))", initial: true) { openFound() }
        .onChange(of: notes) { _, show in
            older = []
            before = nil
            data.args = ["channel": .string(Self.channel(of: target)), "notices": .bool(show)]
        }
        .task(id: data.value?["posts"].array.last?["id"].string) { await markRead() }
        .task(id: "\(work ?? "")|\(model.refreshCount)|\(data.value?["posts"].array.last?["id"].string ?? "")") {
            await readReach()
        }
        .keepsFresh(data, model, every: 4, key: "\(notes)")
        .onChange(of: data.revision) { lines = Self.lines(target, older: older, page: data.value) }
        .onChange(of: older.count) { lines = Self.lines(target, older: older, page: data.value) }
    }

    /// Marks the channel read up to its newest message.
    private func markRead() async {
        guard case .channel(let id) = target, data.value != nil else { return }
        _ = await data.fetch(model, .roomRead, ["channel": .string(id)])
    }

    /// Who a message on this item's thread reaches.
    private func readReach() async {
        guard let work, to != "all", let client = model.client else {
            reaches = nil
            reachError = nil
            return
        }
        do {
            let thread: JSON = try await client.call(.roomThread, arguments: ["id": JSON.string(work)])
            reaches = thread["reaches"]
            reachError = nil
        } catch {
            reaches = nil
            reachError = error.localizedDescription
        }
    }

    /// The thread beside the feed. It opens by growing to its width, the thread laid out whole and cut to it so it
    /// comes in from the window's edge, and closes the same way on a quicker spring, fading with its width; the feed
    /// re-centres on the same spring. Under Reduce Motion the width changes at once. Another message's thread swaps
    /// only its messages, in place.
    private var column: some View {
        ZStack(alignment: .leading) {
            if let thread { threadView(thread) }
        }
        .frame(width: Metrics.panel)
        .opacity(isColumnOpen ? 1 : 0)
        .frame(width: isColumnOpen ? Metrics.panel : 0, alignment: .trailing)
        .clipped()
        .overlay(alignment: .leading) { if isColumnOpen { Rectangle().fill(Ink.line).frame(width: 1) } }
    }

    /// Another thread is a new view in the same frame, with no transition: its messages are already read, so it
    /// draws whole at once, and its header and reply box land on the old ones' pixels.
    private func threadView(_ id: String) -> some View {
        RoomThread(model: model, id: id, back: isNarrow ? title : nil) { open(nil) }.id(id)
    }

    /// The messages and the box under them.
    private var feed: some View {
            PageBody(data: data, title: title) { page in
                MessageList(lines: lines, earlier: earlier(page), focus: picked) {
                    head(page)
                } row: { entry, continues in
                    feedRow(entry, continues: continues)
                } footer: {
                    composer
                }
            }
            .frame(maxWidth: .infinity)
    }

    // Kept out of `feed` so Xcode 26's type checker can take that expression in.
    private func earlier(_ page: JSON) -> (() async -> Void)? {
        guard more(page) != nil else { return nil }
        return { await loadEarlier(page) }
    }

    @ViewBuilder private func feedRow(_ entry: RoomEntry, continues: Bool) -> some View {
        switch entry {
        case .notes(let notes): NoteRun(notes: notes)
        case .post(let post) where post.isNote: NoteLine(note: post)
        case .post(let post):
            RoomBubble(post: post, me: model.me, continues: continues, isOpen: picked == post.id) { open(post.id) }
        }
    }

    private var composer: some View {
        Composer(placeholder: placeholder, draft: $draft, hint: hint, send: send) {
            Toggle("Ask for a Reply", isOn: $asRequest)
                .toggleStyle(.checkbox)
                .font(TextStyle.callout)
                .foregroundStyle(Ink.secondary)
                .help("Send it as a question that waits for an answer")
        }
    }

    /// A message search found opens with its thread once the first page is in.
    private func openFound() {
        guard case .channel(let channel) = target else { return }
        if let id = model.takeMessage(channel: channel, loaded: data.value != nil) { open(id) }
    }

    private func open(_ id: String?) {
        picked = id
        guard let id else { return close() }
        Task {
            await PageData.readAhead(model, .roomMessage, args: ["id": .string(id)])
            guard picked == id else { return }
            thread = id
            guard !isColumnOpen else { return }
            if isNarrow { isColumnOpen = true } else { withMotion(Motion.sidebar) { isColumnOpen = true } }
        }
    }

    private func close() {
        guard thread != nil else { return }
        if isNarrow {
            thread = nil
            isColumnOpen = false
            return
        }
        withAnimation(Motion.of(Motion.exit)) { isColumnOpen = false } completion: {
            if picked == nil { thread = nil }
        }
    }

    /// Above the first message: the item a thread is about, and the status notes left out.
    @ViewBuilder
    private func head(_ page: JSON) -> some View {
        let hidden = page["notices_hidden"].int ?? 0
        if work != nil || hidden > 0 || notes {
            VStack(spacing: 10) {
                if let work {
                    ItemContext(model: model, work: work) { Image(systemName: "number").font(Glyph.fact).foregroundStyle(Ink.tertiary) }
                }
                // A quiet count, not a bar: the notes are loom's own bookkeeping, shown only when asked for.
                if hidden > 0 || notes {
                    Button(notes ? "Hide status notes" : "\(hidden.formatted()) status notes hidden") {
                        notes.toggle()
                    }
                    .buttonStyle(.quietLink)
                    .help(notes ? "Hide loom’s status notes between sessions" : "Show loom’s status notes between sessions")
                    .frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
            .padding(.bottom, 8)
        }
    }

    /// Where the page before the oldest shown starts, if there is one.
    private func more(_ page: JSON) -> JSON? {
        let next = before ?? page["before"]
        return next.isNull ? nil : next
    }

    private func loadEarlier(_ page: JSON) async {
        guard let from = more(page) else { return }
        let args: JSON = ["channel": .string(Self.channel(of: target)), "notices": .bool(notes), "before": from]
        guard let earlier = await data.fetch(model, .roomStream, args) else { return }
        // The newest page moves on while this is read, so the pages are joined by message, each once.
        let shown = Set((older + page["posts"].array).compactMap { $0["id"].string })
        older = earlier["posts"].array.filter { !shown.contains($0["id"].text) } + older
        before = earlier["before"]
    }

    private func send() async -> Bool {
        let args = JSON.args([
            "text": .string(draft.trimmed),
            "to": .string(to),
            "teammate": toTeammate ? .bool(true) : nil,
            "work": work.map(JSON.string),
            "kind": asRequest ? "request" : nil,
            "by": asRequest ? "1h" : nil,
        ])
        guard await data.act(model, .roomPost, args) else { return false }
        asRequest = false
        return true
    }
}

/// The item a conversation is about, over its first message: its short name and id, the full title under it when it
/// says more, as the item panel shows it. A click opens it in the panel.
struct ItemContext<Mark: View>: View {
    let model: TodayModel
    let work: String
    var title: String?
    var caption: String?
    @ViewBuilder var mark: () -> Mark
    @Environment(\.openItem) private var openItem

    var body: some View {
        let item = model.agents.first { $0.id == work }
        let short = item?.short ?? title ?? work
        let full = item?.title ?? title
        Button { openItem(work) } label: {
            HStack(alignment: .top, spacing: 10) {
                mark().frame(width: 18).padding(.top, 1)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(short).font(TextStyle.headline).foregroundStyle(Ink.label)
                        Text(caption ?? work).font(TextStyle.detail).monospacedDigit().foregroundStyle(Ink.tertiary)
                    }
                    if let full, full != short {
                        Text(full).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
                // The whole card opens it; the mark says so, the accent stays for sending.
                Image(systemName: "arrow.up.right.square").font(Glyph.place).foregroundStyle(Ink.secondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .overlay(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).strokeBorder(Ink.line).allowsHitTesting(false))
        .help("Open \(work)")
        .accessibilityLabel("\(short), \(caption ?? work)")
    }
}

/// Messages oldest first, a line for each day, and runs of one speaker kept together. It opens on the newest and
/// follows new ones while the reader is at the end; scrolled up, a button brings them back down.
struct MessageList<Head: View, Row: View, Footer: View>: View {
    /// The conversation's lines, made once per answer.
    let lines: [MessageLine]
    var earlier: (() async -> Void)?
    /// A message to bring into view: the one a search found.
    var focus: String?
    @ViewBuilder var head: () -> Head
    @ViewBuilder var row: (RoomEntry, Bool) -> Row
    /// The message box: it sits in the scroll view's bottom inset, so the messages pass under it and it takes every
    /// click.
    @ViewBuilder var footer: () -> Footer
    @State private var position = ScrollPosition(edge: .bottom)
    @State private var atEnd = true
    /// Messages that arrive while shown rise in; the first page simply shows.
    @State private var settled = false

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                head()
                if let earlier {
                    ActionButton("Show Earlier Messages") {
                        let first = lines.first?.id
                        await earlier()
                        if let first { position.scrollTo(id: first, anchor: .top) }
                    }
                    .buttonStyle(.quietLink)
                    .font(TextStyle.label)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
                }
                if lines.isEmpty {
                    EmptyState(symbol: "bubble.left.and.bubble.right", title: "No messages yet", detail: "Write the first one below.")
                        .frame(minHeight: 320)
                }
                ForEach(lines) { line in
                    VStack(alignment: .leading, spacing: 0) {
                        if let day = line.newDay {
                            DayLine(day: day).padding(.top, line.isFirst ? 4 : 20).padding(.bottom, 2)
                        }
                        row(line.entry, line.continues)
                    }
                    .id(line.id)
                    .transition(settled ? .reducible(.asymmetric(insertion: .opacity.combined(with: .offset(y: 10)), removal: .opacity)) : .identity)
                }
            }
            .padding(.top, 14)
            .padding(.bottom, 12)
            .pageColumnWidth()
            .motion(Motion.fold, value: lines.last?.id)
        }
        .scrollPosition($position)
        .pageScroll()
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .defaultScrollAnchor(.bottom, for: .sizeChanges)
        .defaultScrollAnchor(.top, for: .alignment)
        .onScrollGeometryChange(for: Bool.self) { $0.visibleRect.maxY >= $0.contentSize.height - 60 } action: { _, end in
            withMotion(Motion.hover) { atEnd = end }
        }
        .onChange(of: lines.last?.id) { _, _ in
            if atEnd { withMotion(Motion.fold) { position.scrollTo(edge: .bottom) } }
        }
        .onChange(of: focus) { _, id in
            if let id, lines.contains(where: { $0.id == id }) { withMotion(Motion.panel) { position.scrollTo(id: id, anchor: .center) } }
        }
        .onAppear {
            // Open on the newest message's first line, so a long last message reads from its start.
            if let last = lines.last?.id { position.scrollTo(id: last, anchor: .top) }
        }
        .task {
            try? await Task.sleep(for: .milliseconds(400))
            settled = true
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            footer()
                .background(alignment: .top) {
                    VStack(spacing: 0) {
                        LinearGradient(colors: [Ink.window.opacity(0), Ink.window], startPoint: .top, endPoint: .bottom).frame(height: 14)
                        Ink.window
                    }
                    .padding(.top, -14)
                }
                .overlay(alignment: .top) {
                    if !atEnd {
                        IconButton("arrow.down", help: "Show the newest messages") {
                            withMotion(Motion.panel) { position.scrollTo(edge: .bottom) }
                        }
                        .background(Circle().fill(Ink.card).elevation(.raised))
                        .overlay(Circle().strokeBorder(Ink.line))
                        .offset(y: -40)
                        .transition(.reducible(.opacity.combined(with: .offset(y: 8))))
                    }
                }
        }
    }
}

/// "Today", "Yesterday" or the date, between two days' messages.
private struct DayLine: View {
    let day: Date

    var body: some View {
        HStack(spacing: 12) {
            Rectangle().fill(Ink.line).frame(height: 1)
            Text(name).font(TextStyle.caption).foregroundStyle(Ink.tertiary).fixedSize()
            Rectangle().fill(Ink.line).frame(height: 1)
        }
        .accessibilityElement()
        .accessibilityLabel(name)
        .accessibilityAddTraits(.isHeader)
    }

    private var name: String {
        Calendar.current.isDateInToday(day) ? "Today" : Calendar.current.isDateInYesterday(day) ? "Yesterday"
            : day.formatted(.dateTime.weekday(.wide).day().month(.wide))
    }
}

/// A note loom wrote itself (a session gone quiet, a decision left waiting, two branches that overlap): one quiet
/// line in plain words, the whole note on hover and in its menu.
struct NoteLine: View {
    let note: RoomPost
    @Environment(\.openItem) private var openItem
    @Environment(\.roomThreadWork) private var threadWork

    var body: some View {
        let message = note.message
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "info.circle").font(Glyph.fact).foregroundStyle(Ink.tertiary).frame(width: 28)
            Text(message.line).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1).truncationMode(.tail)
                .help(message.text.plainLine)
            Spacer(minLength: 8)
            if let date = note.at {
                Text(Clock.time(date)).font(TextStyle.footnote).monospacedDigit().foregroundStyle(Ink.tertiary)
            }
            Menu {
                Button("Copy Note") { Pasteboard.copy(message.text) }
                if let work = note.work, work != threadWork { Button("Open \(work)") { openItem(work) } }
                ForEach(message.paths, id: \.self) { url in
                    Button("Reveal \(url.lastPathComponent) in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                }
            } label: {
                Label("More actions for this note", systemImage: "ellipsis")
            }
            .menuStyle(.button)
            .buttonStyle(.icon)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Copy the note or open what it names")
        }
        .padding(.top, 6)
        .accessibilityElement(children: .combine)
    }
}

/// Notes from loom that came one after another, folded into "4 notes from loom" until opened.
struct NoteRun: View {
    let notes: [RoomPost]
    @State private var isOpen = false

    var body: some View {
        FoldRow(isOpen: isOpen) {
            Button {
                withMotion(isOpen ? Motion.shut : Motion.fold) { isOpen.toggle() }
            } label: {
                Label(isOpen ? "Hide \(plural(notes.count, "note")) from loom" : "\(plural(notes.count, "note")) from loom", systemImage: "info.circle")
            }
            .buttonStyle(.quietLink)
            .font(TextStyle.callout)
            .padding(.leading, 6)
            .padding(.top, 8)
        } content: {
            ForEach(notes) { NoteLine(note: $0) }
        }
    }
}

extension EnvironmentValues {
    @Entry var roomThreadWork: String?
}

/// One message's thread, beside the conversation: the message, who it reached, its replies and a box to reply.
private struct RoomThread: View {
    let model: TodayModel
    let id: String
    /// The conversation it covers when the window is too narrow for both, for the way back.
    var back: String?
    let close: () -> Void
    @State private var data: PageData
    @State private var reply = ""

    init(model: TodayModel, id: String, back: String? = nil, close: @escaping () -> Void) {
        self.model = model
        self.id = id
        self.back = back
        self.close = close
        _data = State(initialValue: PageData(.roomMessage, args: ["id": .string(id)], answered: model))
    }

    var body: some View {
        PageBody(data: data, title: "the thread") { view in
            let message = RoomPost(view["message"])
            let replies = view["replies"].array.map(RoomPost.init)
            let isMine = message.isMine
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    RoomBubble(post: message, me: model.me)
                    Text(reached(view["receipts"].array))
                        .font(TextStyle.footnote).foregroundStyle(Ink.tertiary)
                        .padding(.leading, isMine ? 0 : 40)
                        .frame(maxWidth: .infinity, alignment: isMine ? .trailing : .leading)
                        .padding(.top, 6)
                    HStack(spacing: 8) {
                        Text(plural(replies.count, "reply", "replies")).font(TextStyle.caption).foregroundStyle(Ink.tertiary).fixedSize()
                        Rectangle().fill(Ink.line).frame(height: 1)
                    }
                    .padding(.top, 16)
                    if replies.isEmpty {
                        Text("No replies yet.").font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.top, 10)
                    }
                    ForEach(Array(replies.enumerated()), id: \.element.id) { index, reply in
                        RoomBubble(post: reply, me: model.me, continues: index > 0 && reply.speaker == replies[index - 1].speaker)
                    }
                }
                .padding(.horizontal, 18)
                .padding(.bottom, 16)
            }
            .defaultScrollAnchor(.top)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                Composer(placeholder: "Reply", draft: $reply, hint: "Everyone who got the message gets the reply.") {
                    await data.act(model, .roomPost, ["text": .string(reply.trimmed), "reply_to": .string(id)])
                } extra: {
                    EmptyView()
                }
                .padding(.horizontal, -10)
                .background(Ink.window)
            }
        }
        .pinnedHeader {
            HStack(spacing: 6) {
                if let back {
                    Button(action: close) {
                        Label("Back to \(back)", systemImage: "chevron.left").font(TextStyle.rowTitle)
                    }
                    .buttonStyle(.quietLink)
                    .help("Back to the conversation (Esc)")
                } else {
                    Text("Thread").font(TextStyle.headline).foregroundStyle(Ink.label)
                }
                Spacer()
                if back == nil { IconButton("xmark", help: "Close the thread (Esc)", action: close) }
            }
            .padding(.leading, 18)
            .padding(.trailing, 10)
            .frame(maxHeight: .infinity)
            .background(Ink.window)
        }
        .background(Ink.window)
        .keepsFresh(data, model, every: 5)
    }

    private func reached(_ receipts: [JSON]) -> String {
        guard !receipts.isEmpty else { return "Not delivered yet" }
        let read = receipts.filter { !$0["seen_at"].isNull }.count
        return "Delivered to \(receipts.count), read by \(read)"
    }
}

