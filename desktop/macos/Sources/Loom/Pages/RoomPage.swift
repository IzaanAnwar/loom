// Adapted from loom's web board room (routes/room, routes/team); layout after OpenBoard's sidebar and chat
// panes (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The room as chat: on the left a catch-up, the questions that need a reply, people, this Mac's sessions, each
/// teammate's sessions and the item threads; on the right the conversation, oldest first, with receipts on your
/// messages and session status notes folded.
struct RoomPage: View {
    let model: TodayModel
    @State private var who = PageData("room.who")
    @State private var channels = PageData("room.channels")
    @State private var waiting = PageData("secret.waiting")
    @State private var target: RoomTarget? = .channel("all")
    @State private var sendingSecret = false
    /// Set to put the keyboard in the next message box shown.
    @State private var writes = false

    var body: some View {
        PageFrame(title: "Room") { page }
    }

    private var page: some View {
        ItemHost(model: model) {
            HSplitView {
                RoomList(model: model, who: who, channels: channels, waiting: waiting, target: $target)
                    .frame(minWidth: 200, idealWidth: 260, maxWidth: 340, maxHeight: .infinity)
                conversation
                    .id(target)
                    .frame(minWidth: 320, maxWidth: .infinity, maxHeight: .infinity)
                    .layoutPriority(1)
            }
        }
        .barTools {
            Button("Send a Secret", systemImage: "lock.shield") { sendingSecret = true }
                .buttonStyle(.secondary)
                .help("Send a teammate secret text: encrypted, opened once")
                .off(model.teammates.isEmpty ? "Link this Mac to a hub to send a teammate a secret" : nil)
            Button("Message Everyone", systemImage: "square.and.pencil") {
                target = .channel("all")
                writes = true
            }
            .buttonStyle(.secondary)
            .help("Write to everyone in the room")
        }
        .sheet(isPresented: $sendingSecret) { SecretSendSheet(model: model) }
        .task(id: "\(model.wantedSession ?? "")|\(who.value != nil)") {
            guard let wanted = model.wantedSession, let members = who.value?["members"].array else { return }
            model.wantedSession = nil
            let session = members.first { $0["session_id"].string == wanted || $0["handle"].string == wanted }
            if let id = session?["session_id"].string { target = .session(id) } else { model.notice = "That session has ended" }
        }
        .environment(\.composerFocus, $writes)
        .keepsFresh(who, model, every: 5)
        .keepsFresh(channels, model, every: 5)
        .keepsFresh(waiting, model, every: 15)
    }

    @ViewBuilder
    private var conversation: some View {
        switch target {
        case .catchUp?: RoomCatchUp(model: model)
        case .question(let id)?: RoomQuestion(model: model, id: id)
        case .channel(let id)?: RoomConversation(model: model, target: .channel(id), title: channelName(id))
        case .person(let id)?: RoomConversation(model: model, target: .person(id), title: model.person(id))
        case .session(let id)?: RoomSessionChat(model: model, id: id, name: sessionName(id))
        case .teammateSession(let address)?: RoomConversation(model: model, target: .teammateSession(address), title: address)
        case .secrets?: RoomSecrets(model: model, waiting: waiting)
        case nil: ContentUnavailableView("Pick a conversation", systemImage: "bubble.left.and.bubble.right")
        }
    }

    private func channelName(_ id: String) -> String {
        channels.value?.array.first { $0["id"].string == id }?.channelName ?? (id == "all" ? "Everyone" : id)
    }

    private func sessionName(_ id: String) -> String {
        who.value?["members"].array.first { $0["session_id"].string == id && $0["parent"].isNull }?["handle"].string ?? "Session"
    }
}

private extension JSON {
    /// A channel as people call it.
    var channelName: String {
        switch self["kind"].string {
        case "all": "Everyone"
        case "owner": "To you"
        default: self["label"].text
        }
    }
}

extension TodayModel {
    /// A teammate's name, or the id where the hub gave none.
    func person(_ id: String) -> String { teammates.first { $0.id == id }?.label ?? id }
}

/// What the conversation shows, by id alone, so a new name or count never loses the selection.
enum RoomTarget: Hashable {
    case catchUp
    case question(String)
    case channel(String)
    case person(String)
    case session(String)
    case teammateSession(String)
    case secrets
}

private struct RoomList: View {
    let model: TodayModel
    let who: PageData
    let channels: PageData
    let waiting: PageData
    @Binding var target: RoomTarget?

    private var teammates: [JSON] { who.value?["teammates"].array ?? [] }

    var body: some View {
        let online = Set(teammates.compactMap { $0["address"].string?.components(separatedBy: "/").first })
        let people = Set(model.teammates.map(\.id)).union(online).subtracting([model.me.id]).sorted()
        List(selection: $target) {
            Label("Since yesterday", systemImage: "clock.arrow.circlepath").tag(RoomTarget.catchUp)
            if let asks = model.snapshot?.asks, !asks.isEmpty {
                Section("Needs a reply") {
                    ForEach(asks) { ask in
                        RoomRow(name: ask.fromName ?? "A session", detail: ask.text.plainLine) { HealthDot(.waits) }.tag(RoomTarget.question(ask.id))
                    }
                }
            }
            if let count = waiting.value?.count, count > 0 {
                Label("Secrets for you", systemImage: "lock.shield").badge(count).tag(RoomTarget.secrets)
            }
            Section("Channels") {
                ForEach(shared, id: \.["id"]) { channel in
                    Label(channel.channelName, systemImage: symbol(channel["kind"].string))
                        .badge(channel["unread"].int ?? 0)
                        .tag(RoomTarget.channel(channel["id"].text))
                }
            }
            if !people.isEmpty {
                Section("People") {
                    ForEach(people, id: \.self) { person in
                        let sessions = teammates.filter { $0["address"].string?.hasPrefix(person + "/") == true }
                        RoomRow(name: model.person(person), detail: sessions.isEmpty ? "Away" : "\(plural(sessions.count, "session")) working") {
                            Avatar(name: model.person(person))
                        }
                        .tag(RoomTarget.person(person))
                    }
                }
            }
            let members = (who.value?["members"].array ?? []).filter { $0["parent"].isNull }
            if !members.isEmpty {
                Section("Your sessions") {
                    ForEach(members, id: \.["session_id"]) { member in
                        RoomRow(name: member["handle"].text, detail: work(member)) { HealthDot(word: member["status"].string) }
                            .badge(member["unread"].int ?? 0)
                            .tag(RoomTarget.session(member["session_id"].text))
                    }
                }
            }
            if !teammates.isEmpty {
                Section("Teammates’ sessions") {
                    ForEach(teammates, id: \.["address"]) { session in
                        let parts = session["address"].text.components(separatedBy: "/")
                        RoomRow(name: parts.dropFirst().joined(separator: "/"), detail: model.person(parts[0])) {
                            HealthDot(word: session["status"].string)
                        }
                        .tag(RoomTarget.teammateSession(session["address"].text))
                    }
                }
            }
            if !threads.isEmpty {
                Section("Item threads") {
                    ForEach(threads, id: \.["id"]) { channel in
                        RoomRow(name: channel["label"].text, detail: nil) { Image(systemName: "rectangle.split.3x1").foregroundStyle(Ink.tertiary) }
                            .badge(channel["unread"].int ?? 0)
                            .tag(RoomTarget.channel(channel["id"].text))
                    }
                }
            }
        }
        .listStyle(.sidebar)
    }

    private var shared: [JSON] { (channels.value?.array ?? []).filter { ["all", "owner", "repo"].contains($0["kind"].string) } }
    private var threads: [JSON] { (channels.value?.array ?? []).filter { !["all", "owner", "repo"].contains($0["kind"].string) } }

    private func symbol(_ kind: String?) -> String {
        switch kind {
        case "all": "person.2"
        case "owner": "person.crop.circle"
        default: "folder"
        }
    }

    /// The item a session works on, by its title; nothing when it has none.
    private func work(_ member: JSON) -> String? {
        guard let id = member["work"].array.first?.string else { return nil }
        return model.agents.first { $0.id == id }?.title ?? channels.value?.array.first { $0["id"].string == id }?["label"].string ?? id
    }
}

extension String {
    /// The first line as plain words, for a one-line preview: Markdown's marks left out.
    var plainLine: String {
        let line = trimmed.components(separatedBy: "\n").first ?? ""
        let text = (try? AttributedString(markdown: line)).map { String($0.characters) } ?? line
        return text.trimmingCharacters(in: CharacterSet(charactersIn: "#>- "))
    }
}

private struct RoomRow<Lead: View>: View {
    let name: String
    let detail: String?
    @ViewBuilder var lead: () -> Lead

    var body: some View {
        HStack(spacing: 8) {
            lead().frame(width: 20)
            VStack(alignment: .leading, spacing: 1) {
                Text(name).lineLimit(1)
                if let detail, !detail.isEmpty { Text(detail).font(.callout).foregroundStyle(.secondary).lineLimit(1) }
            }
        }
        .help([name, detail].compactMap { $0 }.joined(separator: ": "))
    }
}

/// A question to the owner, in full, with its reply field.
private struct RoomQuestion: View {
    let model: TodayModel
    let id: String

    var body: some View {
        if let question = model.snapshot?.asks.first(where: { $0.id == id }) {
            PageScroll(width: 760) {
                QuestionCard(message: question, model: model)
                if let work = question.work { ItemLink(id: work, title: model.agents.first { $0.id == work }?.title) }
            }
        } else {
            ContentUnavailableView("Answered", systemImage: "checkmark.circle", description: Text("This question no longer waits on you."))
        }
    }
}

/// The catch-up summary: the last day's traffic, threads, unanswered asks and pins.
private struct RoomCatchUp: View {
    let model: TodayModel
    @State private var hours = 24
    @State private var data = PageData("room.digest", args: ["hours": 24])

    var body: some View {
        PageBody(data: data, title: "the catch-up") { digest in
            PageScroll(width: 760) {
                HStack {
                    Text("Catch up").displayStyle().foregroundStyle(Ink.label)
                    Spacer()
                    Picker("Since", selection: $hours) {
                        Text("Last 8 hours").tag(8)
                        Text("Last day").tag(24)
                        Text("Last 3 days").tag(72)
                        Text("Last week").tag(168)
                    }
                    .labelsHidden()
                    .fixedSize()
                }
                Text(summary(digest)).font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                if let supervisor = digest["supervisor"]["handle"].string {
                    Label("\(supervisor) takes your questions while you are away", systemImage: "person.badge.shield.checkmark")
                        .font(TextStyle.callout).foregroundStyle(Ink.secondary)
                }
                SectionHead(title: "Item threads", count: digest["threads"].count)
                if digest["threads"].array.isEmpty {
                    EmptyLine("No item thread moved.")
                } else {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(digest["threads"].array, id: \.["work"]) { thread in
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 8) {
                                    ItemLink(id: thread["work"].text, title: thread["title"].string)
                                    Spacer()
                                    if let open = thread["open_requests"].int, open > 0 { ToneChip("\(open) unanswered") }
                                    Ago(value: thread["last_at"])
                                }
                                Text("\(thread["last_from"].text): \(thread["last_text"].text.plainLine)").font(TextStyle.callout)
                                    .foregroundStyle(Ink.secondary).lineLimit(2)
                            }
                            .padding(12)
                            .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
                        }
                    }
                    .surface(Radius.group)
                }
                let pins = digest["pins"].array
                if !pins.isEmpty {
                    SectionHead(title: "Pinned", count: pins.count)
                    ForEach(pins, id: \.self) { pin in FactRow(title: pin["text"].text.plainLine) { Ago(value: pin["at"]) } }
                }
            }
        }
        .onChange(of: hours) { _, value in data.args = ["hours": .number(Double(value))] }
        .keepsFresh(data, model, every: 20, key: "\(hours)")
    }

    private func summary(_ digest: JSON) -> String {
        var parts = [plural(digest["messages"].int ?? 0, "message")]
        let asked = digest["decisions_asked"].int ?? 0
        if asked > 0 { parts.append("\(plural(asked, "decision")) asked, \(digest["decisions_answered"].int ?? 0) answered") }
        let unanswered = digest["unanswered"].count
        if unanswered > 0 { parts.append("\(plural(unanswered, "request")) between sessions without an answer") }
        return parts.joined(separator: ". ") + "."
    }
}

/// Messages oldest first with a line for each day. It opens on the newest, and follows new ones while it shows them.
struct MessageList<Row: View>: View {
    let messages: [JSON]
    var earlier: (() async -> Void)?
    @ViewBuilder var row: (JSON) -> Row
    @State private var atEnd = true

    var body: some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 6) {
                    if let earlier {
                        ActionButton("Show Earlier Messages") {
                            let first = messages.first?["id"].string
                            await earlier()
                            if let first { reader.scrollTo(first, anchor: .top) }
                        }
                        .controlSize(.small)
                        .frame(maxWidth: .infinity)
                    }
                    if messages.isEmpty { EmptyLine("No messages here yet.") }
                    ForEach(Array(messages.enumerated()), id: \.element["id"]) { index, message in
                        VStack(alignment: .leading, spacing: 6) {
                            if let day = day(of: message), index == 0 || day != self.day(of: messages[index - 1]) {
                                Text(Self.name(day)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                                    .frame(maxWidth: .infinity).padding(.top, index == 0 ? 0 : 10)
                                    .accessibilityAddTraits(.isHeader)
                            }
                            row(message)
                        }
                        .id(message["id"].text)
                    }
                }
                .padding(.horizontal, Gap.xl)
                .padding(.vertical, 12)
            }
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            .onScrollGeometryChange(for: Bool.self) { $0.visibleRect.maxY >= $0.contentSize.height - 40 } action: { _, end in atEnd = end }
            .onChange(of: messages.last?["id"]) { _, last in
                if atEnd, let last = last?.string { reader.scrollTo(last, anchor: .bottom) }
            }
        }
    }

    private func day(of message: JSON) -> Date? { message["at"].date.map(Calendar.current.startOfDay) }

    private static func name(_ day: Date) -> String {
        Calendar.current.isDateInToday(day) ? "Today" : Calendar.current.isDateInYesterday(day) ? "Yesterday"
            : day.formatted(.dateTime.weekday(.wide).day().month(.wide))
    }
}

/// A conversation: a channel (everyone, a repo, an item's thread), a person, or a teammate's session.
private struct RoomConversation: View {
    let model: TodayModel
    let target: RoomTarget
    let title: String
    @State private var data: PageData
    @State private var older: [JSON] = []
    @State private var before: JSON?
    @State private var notes = false
    @State private var open: String?
    @State private var draft = ""
    @State private var asRequest = false
    @Environment(\.openItem) private var openItem

    init(model: TodayModel, target: RoomTarget, title: String) {
        self.model = model
        self.target = target
        self.title = title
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
        to == "all" ? (work == nil ? "Message everyone" : "Message the thread") : "Message \(title)"
    }

    /// When the reader will see it.
    private var hint: String {
        switch target {
        case .person: "They get it on their laptops at once."
        case .teammateSession: "That session reads it after its next step."
        default: work == nil ? "Everyone in the room gets it." : "Everyone on the thread gets it, its sessions included."
        }
    }

    /// The item an item channel's messages are about.
    private var work: String? {
        if case .channel(let id) = target, !["all", "owner"].contains(id), !id.hasPrefix("repo:") { return id }
        return nil
    }

    var body: some View {
        HSplitView {
            VStack(spacing: 0) {
                header
                PageBody(data: data, title: title) { page in
                    MessageList(messages: mine(older + page["posts"].array), earlier: more(page) == nil ? nil : { await loadEarlier(page) }) { post in
                        RoomBubble(post: post, me: model.me) { open = post["id"].string }
                    }
                }
                Composer(placeholder: placeholder, draft: $draft, hint: hint, send: send) {
                    Toggle("Ask", isOn: $asRequest).toggleStyle(.checkbox).help("Send as a question that waits for an answer")
                }
            }
            .frame(minWidth: 300, maxWidth: .infinity)
            .layoutPriority(1)
            if let open {
                RoomMessagePane(model: model, id: open, close: { self.open = nil })
                    .id(open)
                    .frame(minWidth: 240, idealWidth: 300, maxWidth: 420)
            }
        }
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

    private var header: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(TextStyle.title).foregroundStyle(Ink.label).lineLimit(1)
                if let work {
                    Button("Open \(work)") { openItem(work) }.buttonStyle(.link).font(TextStyle.callout)
                }
            }
            Spacer()
            Toggle("Status notes", isOn: $notes).toggleStyle(.checkbox)
                .help("Show notes between sessions and loom’s own notices")
        }
        .padding(.horizontal, Gap.xl)
        .frame(minHeight: 48)
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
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

/// A message in a conversation, with what it is about, its replies, and a way to reply.
struct RoomBubble: View {
    let post: JSON
    let me: TodaySnapshot.Person
    var reply: (() -> Void)?

    /// Written by the owner here. One an agent sent for the owner comes from their account too, so it says so.
    private var isMine: Bool { post["via"].string == "board" }
    private var isSentForMe: Bool { !isMine && post["from_session"].isNull && post["from_actor"].string == me.id }

    private var name: String {
        isSentForMe ? "Sent for you" : post["who"].string ?? post["from_name"].string ?? post["from_actor"].text
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            MessageRow(name: name, isSession: !post["from_session"].isNull || isSentForMe, isMine: isMine, at: post["at"].string ?? "",
                       text: post["text"].text, receipt: receipt)
            HStack(spacing: 10) {
                if post["kind"].string == "request" && post["open"].bool { ToneChip("Not answered yet") }
                if let work = post["work"].string { ItemLink(id: work) }
                if let reply {
                    let replies = post["replies"].int ?? 0
                    Button(replies > 0 ? plural(replies, "reply", "replies") : "Reply", action: reply).buttonStyle(.link)
                        .help("Show its replies and who read it")
                }
            }
            .font(TextStyle.callout)
            .padding(.leading, 38)
        }
    }

    private var receipt: String? {
        guard isMine else { return nil }
        if let read = post["acked_at"].date { return "Read \(read.formatted(date: .omitted, time: .shortened))" }
        let to = post["recipients"].array.count
        return to == 0 ? "Sent" : "Delivered to \(plural(to, "session"))"
    }
}

extension EnvironmentValues {
    /// True while the next message box shown should take the keyboard.
    @Entry var composerFocus: Binding<Bool> = .constant(false)
}

/// The message box at a conversation's foot. Return sends; a message that fails stays in the box.
struct Composer<Extra: View>: View {
    let placeholder: String
    @Binding var draft: String
    let hint: String
    let send: () async -> Bool
    @ViewBuilder var extra: () -> Extra
    @State private var isSending = false
    @FocusState private var isFocused: Bool
    @Environment(\.composerFocus) private var wantsFocus

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .bottom, spacing: 8) {
                TextField(placeholder, text: $draft, axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...6)
                    .focused($isFocused)
                    .onSubmit(submit)
                extra()
                SendButton(help: "Send (↩)", isEnabled: !draft.trimmed.isEmpty && !isSending, action: submit)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(Ink.card))
            .overlay(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).strokeBorder(Ink.strongLine))
            Text(hint).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
        }
        .padding(.horizontal, Gap.xl)
        .padding(.vertical, 12)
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

/// One message with its replies and who it reached.
private struct RoomMessagePane: View {
    let model: TodayModel
    let id: String
    let close: () -> Void
    @State private var data: PageData
    @State private var reply = ""

    init(model: TodayModel, id: String, close: @escaping () -> Void) {
        self.model = model
        self.id = id
        self.close = close
        _data = State(initialValue: PageData("room.message", args: ["id": .string(id)]))
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Replies").font(TextStyle.title)
                Spacer()
                IconButton("xmark", help: "Close the replies", action: close)
            }
            .padding(.horizontal, Gap.l)
            .frame(minHeight: 48)
            .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
            PageBody(data: data, title: "the message") { view in
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        MarkdownText(view["message"]["text"].text)
                        Text(reached(view["receipts"].array)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                        Divider()
                        if view["replies"].array.isEmpty { EmptyLine("No replies yet.") }
                        ForEach(view["replies"].array, id: \.["id"]) { message in RoomBubble(post: message, me: model.me) }
                    }
                    .padding(Gap.l)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            Composer(placeholder: "Reply", draft: $reply, hint: "Everyone who got the message gets the reply.") {
                await data.act(model, "room.post", ["text": .string(reply.trimmed), "reply_to": .string(id)])
            } extra: {
                EmptyView()
            }
        }
        .keepsFresh(data, model, every: 5)
    }

    private func reached(_ receipts: [JSON]) -> String {
        guard !receipts.isEmpty else { return "Not delivered yet" }
        return "Delivered to \(receipts.count), read by \(receipts.filter { !$0["seen_at"].isNull }.count)"
    }
}

/// A chat with one of this laptop's sessions: its messages, and a box to message it (it reads it on its next turn).
private struct RoomSessionChat: View {
    let model: TodayModel
    let id: String
    let name: String
    @State private var data: PageData
    @State private var draft = ""

    init(model: TodayModel, id: String, name: String) {
        self.model = model
        self.id = id
        self.name = name
        _data = State(initialValue: PageData("session.get", args: ["id": .string(id)]))
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                HealthDot(word: data.value?["lane"]["status"].string)
                Text(name).font(TextStyle.title).foregroundStyle(Ink.label)
                Spacer(minLength: 8)
                if let now = data.value?["lane"]["now"], let work = now["work"]["id"].string {
                    ItemLink(id: work, title: now["work"]["title"].string).lineLimit(1)
                }
            }
            .padding(.horizontal, Gap.xl)
            .frame(minHeight: 48)
            .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
            PageBody(data: data, title: name) { view in
                MessageList(messages: view["messages"].array) { message in RoomBubble(post: message, me: model.me) }
            }
            Composer(placeholder: "Message \(name)", draft: $draft, hint: "\(name) reads it after its next step, usually within a minute.") {
                await data.act(model, "session.message", ["id": .string(id), "text": .string(draft.trimmed)])
            } extra: {
                EmptyView()
            }
        }
        .keepsFresh(data, model, every: 4)
    }
}

/// What teammates sent this person: each opened once, a secret shown once, a file saved to Downloads.
private struct RoomSecrets: View {
    let model: TodayModel
    let waiting: PageData
    @State private var opened: JSON?

    var body: some View {
        PageBody(data: waiting, title: "your secrets") { list in
            PageScroll(width: 760) {
                PageHeading(title: "Secrets for you", count: list.count)
                Text("Each opens once: the hub deletes it as it hands it to this Mac.").foregroundStyle(.secondary)
                if list.array.isEmpty { EmptyLine("Nothing waits to be opened.") }
                ForEach(list.array, id: \.["id"]) { send in
                    FactRow(title: send["label"].text, subtitle: "\(send["kind"].text.sentence) from \(model.person(send["from"].text))") {
                        Text("expires").font(.caption).foregroundStyle(.secondary)
                        Ago(value: send["expires_at"])
                        ActionButton("Open") {
                            opened = await waiting.fetch(model, "secret.open", ["id": send["id"]])
                            await waiting.load(model)
                        }
                    }
                }
            }
        }
        .sheet(item: Binding(get: { opened.map(OpenedSend.init) }, set: { if $0 == nil { opened = nil } })) { send in
            Form {
                Section {
                    if let saved = send.value["saved"].string {
                        Label("Saved to \(saved)", systemImage: "arrow.down.doc")
                    } else {
                        HStack {
                            Text(send.value["value"].text).font(.body.monospaced()).textSelection(.enabled)
                            Spacer()
                            CopyButton(help: "Copy the secret") { send.value["value"].text }
                        }
                    }
                } header: {
                    Text(send.value["label"].text)
                } footer: {
                    Text("From \(model.person(send.value["from"].text)). \(send.value["saved"].isNull ? "Shown once: copy it now." : "")")
                }
            }
            .formStyle(.grouped)
            .fixedSize(horizontal: false, vertical: true)
            .frame(width: 440)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { opened = nil } } }
        }
    }

    private struct OpenedSend: Identifiable {
        let value: JSON
        var id: String { value["id"].text }
    }
}

/// Text sealed to each linked laptop of one teammate. The value never shows again here.
private struct SecretSendSheet: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var data = PageData("secret.waiting")
    @State private var to = ""
    @State private var label = ""
    @State private var value = ""

    var body: some View {
        Form {
            Section {
                Picker("To", selection: $to) {
                    Text("Choose a teammate").tag("")
                    ForEach(model.teammates) { person in Text(person.label).tag(person.id) }
                }
                TextField("What it is", text: $label, prompt: Text("Shown to them"))
                SecureField("Secret", text: $value)
            } footer: {
                Text("Encrypted on this Mac to each of their linked laptops. Only they can open it, once.")
            }
            if let error = data.error {
                Label(error, systemImage: "exclamationmark.circle.fill").foregroundStyle(Ink.bad)
            }
        }
        .formStyle(.grouped)
        .fixedSize(horizontal: false, vertical: true)
        .frame(width: 440)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel", role: .cancel) { dismiss() } }
            ToolbarItem(placement: .confirmationAction) {
                ActionButton("Send Secret") {
                    data.error = nil
                    if await data.fetch(model, "secret.send", ["to": .string(to), "label": .string(label), "value": .string(value)]) != nil { dismiss() }
                }
                .off(to.isEmpty ? "Pick who gets it" : label.trimmed.isEmpty ? "Name the secret" : value.isEmpty ? "Type the secret" : nil)
            }
        }
        .onDisappear { value = "" }
    }
}
