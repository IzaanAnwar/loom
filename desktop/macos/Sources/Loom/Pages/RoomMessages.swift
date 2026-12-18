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
    @State private var thread: String?
    @State private var draft = ""
    @State private var asRequest = false
    /// Too narrow for the feed and a thread side by side: the thread takes the feed's place, with a way back.
    @State private var isNarrow = false

    init(model: TodayModel, target: RoomTarget, title: String, work: String?) {
        self.model = model
        self.target = target
        self.title = title
        self.work = work
        let data = PageData("room.stream", args: Self.streamArgs(target) ?? [:], answered: model)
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

    /// Who a message goes to: a person, a teammate's session, a repo's channel, or everyone.
    private var to: String {
        switch target {
        case .person(let id): id
        case .teammateSession(let address): address
        case .channel(let id) where id.hasPrefix("repo:"): id
        default: "all"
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
        default: work == nil ? "Everyone in the room gets it." : "Everyone on the thread gets it, its sessions included."
        }
    }

    var body: some View {
        HStack(spacing: 0) {
            if !(isNarrow && thread != nil) { feed.transition(.opacity) }
            if let thread {
                // The panel slides in and out; another message's thread only swaps what it holds.
                ZStack {
                    RoomThread(model: model, id: thread, back: isNarrow ? title : nil) { open(nil) }
                        .id(thread)
                        .transition(.asymmetric(insertion: .opacity.animation(Motion.swap.delay(0.08)), removal: .opacity.animation(.easeOut(duration: 0.08))))
                }
                .frame(width: isNarrow ? nil : 372)
                .frame(maxWidth: isNarrow ? .infinity : nil)
                .overlay(alignment: .leading) { if !isNarrow { Rectangle().fill(Ink.line).frame(width: 1) } }
                .transition(isNarrow ? .pageEnter : .reducible(.move(edge: .trailing).combined(with: .opacity)))
            }
        }
        .clipped()
        .onGeometryChange(for: Bool.self) { $0.size.width < 1100 } action: { isNarrow = $0 }
        .environment(\.roomThreadWork, work)
        .onExitCommand { if thread != nil { open(nil) } }
        .onChange(of: notes) { _, show in
            older = []
            before = nil
            data.args = ["channel": .string(Self.channel(of: target)), "notices": .bool(show)]
        }
        .task(id: data.value?["posts"].array.last?["id"].string) {
            guard case .channel(let id) = target, data.value != nil else { return }
            _ = await data.fetch(model, "room.read", ["channel": .string(id)])
        }
        .keepsFresh(data, model, every: 4, key: "\(notes)")
        .onChange(of: data.revision) { lines = Self.lines(target, older: older, page: data.value) }
        .onChange(of: older.count) { lines = Self.lines(target, older: older, page: data.value) }
    }

    /// The messages and the box under them.
    private var feed: some View {
            PageBody(data: data, title: title) { page in
                MessageList(lines: lines, earlier: more(page) == nil ? nil : { await loadEarlier(page) }) {
                    head(page)
                } row: { entry, continues in
                    switch entry {
                    case .notes(let notes): NoteRun(notes: notes)
                    case .post(let post) where post.isNote: NoteLine(note: post)
                    case .post(let post):
                        RoomBubble(post: post, me: model.me, continues: continues, isOpen: thread == post.id) { open(post.id) }
                    }
                } footer: {
                    composer
                }
            }
            .frame(maxWidth: .infinity)
    }

    private var composer: some View {
        Composer(placeholder: placeholder, draft: $draft, hint: hint, send: send) {
            Toggle("Ask for a Reply", isOn: $asRequest)
                .toggleStyle(.checkbox)
                .font(.system(size: 12))
                .foregroundStyle(Ink.secondary)
                .help("Send it as a question that waits for an answer")
        }
    }

    private func open(_ id: String?) {
        withMotion(thread == nil || id == nil ? Motion.panel : Motion.swap) { thread = id }
    }

    /// Above the first message: the item a thread is about, and the status notes left out.
    @ViewBuilder
    private func head(_ page: JSON) -> some View {
        let hidden = page["notices_hidden"].int ?? 0
        if work != nil || hidden > 0 || notes {
            VStack(spacing: 10) {
                if let work {
                    ItemContext(model: model, work: work) { Image(systemName: "number").font(.system(size: 12)).foregroundStyle(Ink.tertiary) }
                }
                if hidden > 0 || notes {
                    Button(notes ? "Hide Status Notes" : "Show \(plural(hidden, "Status Note")) Between Sessions") {
                        notes.toggle()
                    }
                    .buttonStyle(.quietLink)
                    .font(.system(size: 12, weight: .medium))
                    .frame(maxWidth: .infinity)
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
        guard let earlier = await data.fetch(model, "room.stream", args) else { return }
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
        guard await data.act(model, "room.post", args) else { return false }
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
                        Text(short).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label)
                        Text(caption ?? work).font(.system(size: 11.5)).monospacedDigit().foregroundStyle(Ink.tertiary)
                    }
                    if let full, full != short {
                        Text(full).font(.system(size: 12)).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
                Text("Open").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.accent)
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
                    .font(.system(size: 12, weight: .medium))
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
            .padding(.horizontal, 24)
            .padding(.top, 14)
            .padding(.bottom, 12)
            .frame(maxWidth: 768)
            .frame(maxWidth: .infinity)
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
                        .background(Circle().fill(Ink.card).shadow(color: .black.opacity(0.14), radius: 6, y: 2))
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
            Text(name).font(.system(size: 11, weight: .medium)).foregroundStyle(Ink.tertiary).fixedSize()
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
            Image(systemName: "info.circle").font(.system(size: 11)).foregroundStyle(Ink.tertiary).frame(width: 28)
            Text(message.line).font(.system(size: 12)).foregroundStyle(Ink.tertiary).lineLimit(1).truncationMode(.tail)
                .help(message.text.plainLine)
            Spacer(minLength: 8)
            if let date = note.at {
                Text(date.formatted(date: .omitted, time: .shortened)).font(.system(size: 11)).monospacedDigit().foregroundStyle(Ink.tertiary)
            }
            Menu {
                Button("Copy Note") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(message.text, forType: .string)
                }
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
                withMotion(Motion.fold) { isOpen.toggle() }
            } label: {
                Label(isOpen ? "Hide \(plural(notes.count, "note")) from loom" : "\(plural(notes.count, "note")) from loom", systemImage: "info.circle")
            }
            .buttonStyle(.quietLink)
            .font(.system(size: 12))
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
        _data = State(initialValue: PageData("room.message", args: ["id": .string(id)]))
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
                        .font(.system(size: 11)).foregroundStyle(Ink.tertiary)
                        .padding(.leading, isMine ? 0 : 40)
                        .frame(maxWidth: .infinity, alignment: isMine ? .trailing : .leading)
                        .padding(.top, 6)
                    HStack(spacing: 8) {
                        Text(plural(replies.count, "reply", "replies")).font(.system(size: 11, weight: .medium)).foregroundStyle(Ink.tertiary).fixedSize()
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
                    await data.act(model, "room.post", ["text": .string(reply.trimmed), "reply_to": .string(id)])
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
                        Label("Back to \(back)", systemImage: "chevron.left").font(.system(size: 13, weight: .medium))
                    }
                    .buttonStyle(.quietLink)
                    .help("Back to the conversation (Esc)")
                } else {
                    Text("Thread").font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label)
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

