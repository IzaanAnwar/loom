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
    @State private var older: [JSON] = []
    @State private var before: JSON?
    @State private var notes = false
    @State private var thread: String?
    @State private var draft = ""
    @State private var asRequest = false
    /// Too narrow for the feed and a thread side by side: the thread takes the feed's place, with a way back.
    @State private var isNarrow = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(model: TodayModel, target: RoomTarget, title: String, work: String?) {
        self.model = model
        self.target = target
        self.title = title
        self.work = work
        _data = State(initialValue: PageData("room.stream", args: ["channel": .string(Self.channel(of: target)), "notices": false]))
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
                .transition(reduceMotion || isNarrow ? .opacity : .move(edge: .trailing).combined(with: .opacity))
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
    }

    /// The messages and the box under them.
    private var feed: some View {
            PageBody(data: data, title: title) { page in
                MessageList(messages: mine(older + page["posts"].array), earlier: more(page) == nil ? nil : { await loadEarlier(page) }) {
                    head(page)
                } row: { post, continues in
                    RoomBubble(post: post, me: model.me, continues: continues, isOpen: thread == post["id"].string) {
                        open(post["id"].string)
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
                if let work { ThreadSubject(model: model, work: work) }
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

    /// A person's and a teammate session's messages live in the room's one stream.
    private func mine(_ posts: [JSON]) -> [JSON] {
        switch target {
        case .person(let person):
            posts.filter { post in
                [post["to"], post["from_actor"], post["from_name"], post["who"]].compactMap(\.string)
                    .contains { $0 == person || $0.hasPrefix(person + "/") || $0.hasSuffix(":" + person) }
            }
        case .teammateSession(let address):
            posts.filter { [$0["to"], $0["who"], $0["from_name"]].contains(.string(address)) }
        default: posts
        }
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

/// The item an item thread is about, over its first message: its short name, and the full title under it when it says
/// more, as the item panel shows it.
private struct ThreadSubject: View {
    let model: TodayModel
    let work: String
    @Environment(\.openItem) private var openItem

    var body: some View {
        let item = model.agents.first { $0.id == work }
        Button { openItem(work) } label: {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "number").font(.system(size: 12)).foregroundStyle(Ink.tertiary).frame(width: 18).padding(.top, 1)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(item?.short ?? work).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label)
                        Text(work).font(.system(size: 11.5)).monospacedDigit().foregroundStyle(Ink.tertiary)
                    }
                    if let item, item.title != item.short {
                        Text(item.title).font(.system(size: 12)).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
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
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Ink.line).allowsHitTesting(false))
        .help("Open \(work)")
    }
}

/// Messages oldest first, a line for each day, and runs of one speaker kept together. It opens on the newest and
/// follows new ones while the reader is at the end; scrolled up, a button brings them back down.
struct MessageList<Head: View, Row: View, Footer: View>: View {
    let messages: [JSON]
    var earlier: (() async -> Void)?
    @ViewBuilder var head: () -> Head
    @ViewBuilder var row: (JSON, Bool) -> Row
    /// The message box: it sits in the scroll view's bottom inset, so the messages pass under it and it takes every
    /// click.
    @ViewBuilder var footer: () -> Footer
    @State private var position = ScrollPosition(edge: .bottom)
    @State private var atEnd = true
    /// Messages that arrive while shown rise in; the first page simply shows.
    @State private var settled = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                head()
                if let earlier {
                    ActionButton("Show Earlier Messages") {
                        let first = messages.first?["id"].string
                        await earlier()
                        if let first { position.scrollTo(id: first, anchor: .top) }
                    }
                    .buttonStyle(.quietLink)
                    .font(.system(size: 12, weight: .medium))
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
                }
                if messages.isEmpty {
                    EmptyState(symbol: "bubble.left.and.bubble.right", title: "No messages yet", detail: "Write the first one below.")
                        .frame(minHeight: 320)
                }
                ForEach(Self.lines(messages)) { line in
                    VStack(alignment: .leading, spacing: 0) {
                        if let day = line.newDay {
                            DayLine(day: day).padding(.top, line.isFirst ? 4 : 20).padding(.bottom, 2)
                        }
                        row(line.message, line.continues)
                    }
                    .id(line.id)
                    .transition(!settled ? .identity : reduceMotion ? .opacity : .asymmetric(insertion: .opacity.combined(with: .offset(y: 10)), removal: .opacity))
                }
            }
            .padding(.horizontal, 24)
            .padding(.top, 14)
            .padding(.bottom, 12)
            .frame(maxWidth: 768)
            .frame(maxWidth: .infinity)
            .motion(Motion.fold, value: messages.last?["id"])
        }
        .scrollPosition($position)
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .defaultScrollAnchor(.bottom, for: .sizeChanges)
        .defaultScrollAnchor(.top, for: .alignment)
        .onScrollGeometryChange(for: Bool.self) { $0.visibleRect.maxY >= $0.contentSize.height - 60 } action: { _, end in
            withMotion(Motion.hover) { atEnd = end }
        }
        .onChange(of: messages.last?["id"]) { _, _ in
            if atEnd { withMotion(Motion.fold) { position.scrollTo(edge: .bottom) } }
        }
        .onAppear {
            // Open on the newest message's first line, so a long last message reads from its start.
            if let last = messages.last?["id"].string { position.scrollTo(id: last, anchor: .top) }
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
                        .transition(reduceMotion ? .opacity : .opacity.combined(with: .offset(y: 8)))
                    }
                }
        }
    }

    /// One message as the list shows it: under a new day's line or not, and whether it carries on its speaker's run.
    private struct Line: Identifiable {
        let id: String
        let message: JSON
        let isFirst: Bool
        let newDay: Date?
        let continues: Bool
    }

    /// Each message's date read once: a message that follows one from the same speaker within a few minutes, on the
    /// same day, leaves out its name and picture.
    private static func lines(_ messages: [JSON]) -> [Line] {
        var out: [Line] = []
        var last: (at: Date?, day: Date?, speaker: String)?
        for message in messages {
            let at = message["at"].date
            let day = at.map(Calendar.current.startOfDay)
            let speaker = RoomBubble.speaker(message)
            var continues = false
            if let last, let at, let then = last.at {
                continues = last.speaker == speaker && at.timeIntervalSince(then) < 8 * 60 && last.day == day
                    && message["kind"].string != "handoff"
            }
            out.append(Line(id: message["id"].text, message: message, isFirst: last == nil,
                            newDay: day != nil && day != last?.day ? day : nil, continues: continues))
            last = (at, day, speaker)
        }
        return out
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

/// A message in a conversation. Others' messages read as a document under who wrote them; yours sit on the right in
/// a soft bubble with what became of them. Its thread, item and kind sit under it; under the pointer it offers Reply
/// and Copy.
struct RoomBubble: View {
    let post: JSON
    let me: TodaySnapshot.Person
    var continues = false
    var isOpen = false
    var reply: (() -> Void)?
    @State private var isHovered = false
    @Environment(\.openItem) private var openItem
    /// The item of the thread it shows in, which every message there is about.
    @Environment(\.roomThreadWork) private var threadWork

    init(post: JSON, me: TodaySnapshot.Person, continues: Bool = false, isOpen: Bool = false, reply: (() -> Void)? = nil) {
        self.post = post
        self.me = me
        self.continues = continues
        self.isOpen = isOpen
        self.reply = reply
    }

    /// Written by the owner here. One an agent sent for the owner comes from their account too, so it says so.
    private var isMine: Bool { post["via"].string == "board" }
    private var isSentForMe: Bool { !isMine && post["from_session"].isNull && post["from_actor"].string == me.id }
    private var isAgent: Bool { !post["from_session"].isNull || isSentForMe || post["from_actor"].text.hasPrefix("service:") }

    /// Whose run of messages this belongs to.
    static func speaker(_ post: JSON) -> String {
        post["via"].string == "board" ? "\u{0}me" : post["who"].string ?? post["from_name"].string ?? post["from_actor"].text
    }

    private var name: String {
        if isSentForMe { return "Sent for you" }
        let raw = post["who"].string ?? post["from_name"].string ?? post["from_actor"].text
        if raw.hasPrefix("service:") { return "loom" }
        return raw.hasPrefix("agent:") ? post["from_name"].string ?? "An agent" : raw
    }

    var body: some View {
        Group {
            if isMine { mine } else { theirs }
        }
        .padding(.top, continues ? 2 : 14)
        .onHover { isHovered = $0 }
        .motion(Motion.hover, value: isHovered)
        .accessibilityElement(children: .contain)
        .accessibilityActions {
            if let reply { Button("Reply in Thread", action: reply) }
            Button("Copy Message") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(post["text"].text, forType: .string)
            }
        }
    }

    private var theirs: some View {
        HStack(alignment: .top, spacing: 12) {
            if continues {
                Color.clear.frame(width: 28, height: 1)
            } else {
                SpeakerMark(name: name, isAgent: isAgent)
            }
            VStack(alignment: .leading, spacing: 3) {
                if !continues {
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(name).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label)
                        if let to = recipient { Text("to \(to)").font(.system(size: 12)).foregroundStyle(Ink.tertiary) }
                        time
                    }
                }
                MarkdownText(post["text"].text.pathsAsCode)
                    .font(TextStyle.body)
                    .foregroundStyle(Ink.label)
                    .lineSpacing(3)
                facts
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(isOpen ? Ink.selected : isHovered ? Ink.hover : .clear))
        .overlay(alignment: .topTrailing) { tools.padding(6).transition(.opacity) }
        .padding(.horizontal, -10)
    }

    private var mine: some View {
        VStack(alignment: .trailing, spacing: 5) {
            HStack(alignment: .center, spacing: 6) {
                Spacer(minLength: 96)
                tools.frame(width: 62, alignment: .trailing)
                MarkdownText(post["text"].text.pathsAsCode)
                    .font(TextStyle.body)
                    .foregroundStyle(Ink.label)
                    .lineSpacing(3)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 9)
                    .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(isOpen ? Ink.selected : Ink.fill))
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: 540, alignment: .trailing)
                    .layoutPriority(1)
            }
            HStack(spacing: 8) {
                facts
                if let receipt { Label(receipt, systemImage: post["acked_at"].isNull ? "checkmark" : "checkmark.circle.fill") }
                time
            }
            .font(.system(size: 11))
            .foregroundStyle(Ink.tertiary)
            .padding(.trailing, 6)
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    @ViewBuilder
    private var time: some View {
        if let date = post["at"].date {
            Text(date.formatted(date: .omitted, time: .shortened))
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(Ink.tertiary)
                .help(date.formatted(date: .complete, time: .shortened))
        }
    }

    /// Who it went to when that is one person or session, not the whole room.
    private var recipient: String? {
        guard let to = post["to"].string, !["all", "owner", ""].contains(to), !to.hasPrefix("repo:") else { return nil }
        return to == me.id ? "you" : to
    }

    /// The thread, the item and what kind of message it is: only what it has.
    @ViewBuilder
    private var facts: some View {
        let replies = post["replies"].int ?? 0
        let isOpenRequest = post["kind"].string == "request" && post["open"].bool
        let work = post["work"].string.flatMap { $0 == threadWork ? nil : $0 }
        if replies > 0 || isOpenRequest || post["kind"].string == "handoff" || work != nil {
            HStack(spacing: 12) {
                if isOpenRequest { Text("Waits for a reply").font(.system(size: 12)).foregroundStyle(post["for_owner"].bool ? Ink.ask : Ink.tertiary) }
                if post["kind"].string == "handoff" { Text("Handoff").font(.system(size: 12)).foregroundStyle(Ink.tertiary) }
                if let work {
                    Button(work) { openItem(work) }
                        .buttonStyle(.quietLink)
                        .font(.system(size: 12, weight: .medium))
                        .help("Open \(work)")
                }
                if replies > 0, let reply {
                    Button(plural(replies, "reply", "replies"), action: reply)
                        .buttonStyle(.quietLink)
                        .font(.system(size: 12, weight: .medium))
                        .help("Show the thread")
                }
            }
            .padding(.top, 3)
        }
    }

    /// Reply and Copy, under the pointer only: made only while it is there, so a long conversation stays light.
    @ViewBuilder
    private var tools: some View {
        if isHovered { toolBar }
    }

    private var toolBar: some View {
        HStack(spacing: 0) {
            if let reply { IconButton("arrowshape.turn.up.left", help: "Reply in a thread", action: reply) }
            CopyButton(help: "Copy the message") { post["text"].text }
        }
        .padding(2)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Ink.card).shadow(color: .black.opacity(0.1), radius: 4, y: 1))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Ink.line))
    }

    private var receipt: String? {
        guard isMine else { return nil }
        if let read = post["acked_at"].date { return "Read \(read.formatted(date: .omitted, time: .shortened))" }
        let to = post["recipients"].array.count
        return to == 0 ? "Sent" : "Delivered to \(plural(to, "session"))"
    }
}

/// Who wrote a message: a person's round picture, an agent's rounded square, each in its own colour.
struct SpeakerMark: View {
    let name: String
    let isAgent: Bool

    var body: some View {
        if isAgent {
            let base = name.components(separatedBy: [" ", "/"]).first ?? name
            Text(base.first.map { String($0).uppercased() } ?? "·")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Ink.secondary)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.fill))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Ink.line))
                .accessibilityHidden(true)
        } else {
            Avatar(name: name, size: 28).accessibilityHidden(true)
        }
    }
}

extension EnvironmentValues {
    @Entry var roomThreadWork: String?
    /// True while the next message box shown should take the keyboard.
    @Entry var composerFocus: Binding<Bool> = .constant(false)
}

/// The message box at a conversation's foot, as in the chat apps: a raised card that grows with what is written.
/// Return sends, ⌥Return adds a line, and a message that fails stays in the box.
struct Composer<Extra: View>: View {
    let placeholder: String
    @Binding var draft: String
    let hint: String
    let send: () async -> Bool
    @ViewBuilder var extra: () -> Extra
    @State private var isSending = false
    @FocusState private var isFocused: Bool
    @Environment(\.composerFocus) private var wantsFocus
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
        VStack(spacing: 7) {
            VStack(alignment: .leading, spacing: 6) {
                TextField(placeholder, text: $draft, axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(.system(size: 13.5))
                    .lineSpacing(3)
                    .lineLimit(1...10)
                    .focused($isFocused)
                    .onSubmit(submit)
                    .padding(.top, 2)
                HStack(spacing: 8) {
                    extra()
                    Spacer(minLength: 8)
                    SendButton(help: "Send (↩)", isEnabled: !draft.trimmed.isEmpty, size: 28, isSending: isSending, action: submit)
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, 10)
            .padding(.top, 11)
            .padding(.bottom, 9)
            .background {
                // A click on the card's empty room puts the keyboard in the field; the buttons on it keep their own.
                shape.fill(Ink.card).shadow(color: .black.opacity(isFocused ? 0.09 : 0.05), radius: isFocused ? 12 : 6, y: 2)
                    .onTapGesture { isFocused = true }
            }
            .overlay(shape.strokeBorder(isFocused || contrast == .increased ? Ink.strongLine : Ink.line, lineWidth: 1).allowsHitTesting(false))
            .motion(Motion.hover, value: isFocused)
            Text(hint).font(.system(size: 11)).foregroundStyle(Ink.tertiary).lineLimit(1)
        }
        .padding(.horizontal, 24)
        .padding(.top, 6)
        .padding(.bottom, 14)
        .frame(maxWidth: 768)
        .frame(maxWidth: .infinity)
        .onChange(of: wantsFocus.wrappedValue, initial: true) { _, wants in
            guard wants else { return }
            isFocused = true
            wantsFocus.wrappedValue = false
        }
    }

    private func submit() {
        guard !draft.trimmed.isEmpty, !isSending else { return }
        isSending = true
        Task {
            if await send() { draft = "" }
            isSending = false
        }
    }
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
            let replies = view["replies"].array
            let isMine = view["message"]["via"].string == "board"
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    RoomBubble(post: view["message"], me: model.me)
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
                    ForEach(Array(replies.enumerated()), id: \.element["id"]) { index, message in
                        RoomBubble(post: message, me: model.me,
                                   continues: index > 0 && RoomBubble.speaker(message) == RoomBubble.speaker(replies[index - 1]))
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
        .safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: 44) }
        .overlay(alignment: .top) {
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
            .frame(height: 44)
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

extension String {
    /// File paths ("/Users/…/report.md", "~/Work/…") drawn as code, breaking only after a "/": a hyphen inside one
    /// never splits it. Text already in backticks stays as written.
    var pathsAsCode: String {
        guard contains("/") else { return self }
        return components(separatedBy: "`").enumerated().map { index, part in
            guard index.isMultiple(of: 2) else { return part }
            var out = part
            let found = Self.path.matches(in: part, range: NSRange(part.startIndex..., in: part))
            for match in found.reversed() {
                guard let range = Range(match.range, in: out) else { continue }
                var path = String(out[range])
                var end = ""
                while let last = path.last, ".,".contains(last) { end = String(last) + end; path.removeLast() }
                let code = path.replacingOccurrences(of: "-", with: "\u{2011}").enumerated().map { index, char in
                    char == "/" && index > 1 ? "\u{200B}/" : String(char)
                }.joined()
                out.replaceSubrange(range, with: "`" + code + "`" + end)
            }
            return out
        }
        .joined(separator: "`")
    }

    private static let path = try! NSRegularExpression(pattern: #"(?<![\w`/:.])~?/(?:[\w.@-]+/)+[\w.@-]+"#)
}
