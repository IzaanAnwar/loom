// Adapted from loom's web board room (routes/room, routes/team); layout after OpenBoard's sidebar and chat
// panes (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The room as chat (CER-772, CER-850): on the left a catch-up card, the questions that need a reply, people, this
/// Mac's sessions, each teammate's sessions and the item threads; on the right the conversation, with the item it is
/// tied to in its header, receipts on your messages, session status notes folded, and when the reader will see it.
struct RoomPage: View {
    let model: TodayModel
    @State private var who = PageData("room.who")
    @State private var channels = PageData("room.channels")
    @State private var people = PageData("team.list")
    @State private var waiting = PageData("secret.waiting")
    @State private var digest = PageData("room.digest", args: ["hours": 24])
    @State private var target: RoomTarget? = .channel("all", "Everyone")
    @State private var sendingSecret = false

    var body: some View {
        ItemHost(model: model) {
            VStack(spacing: 0) {
                PageToolbar(model: model, title: "Room") {
                    Spacer()
                    IconButton("lock.shield", help: "Send secret text to a teammate: encrypted, opened once") { sendingSecret = true }
                    IconButton("square.and.pencil", help: "New message to everyone (⌘N)") { target = .channel("all", "Everyone") }
                }
                HStack(spacing: 0) {
                    RoomSidebar(model: model, who: who, channels: channels, people: people, waiting: waiting, digest: digest, target: $target)
                        .frame(width: 300)
                        .background(Ink.grouped)
                        .overlay(alignment: .trailing) { Rectangle().fill(Ink.line).frame(width: 1) }
                    Group {
                        switch target {
                        case .catchUp?: RoomCatchUp(model: model)
                        case .channel(let id, let label)?: RoomConversation(model: model, target: .channel(id, label))
                        case .person(let id)?: RoomConversation(model: model, target: .person(id))
                        case .session(let id, let label)?: RoomSessionChat(model: model, id: id, label: label)
                        case .teammateSession(let address)?: RoomConversation(model: model, target: .teammateSession(address))
                        case .secrets?: RoomSecrets(model: model, waiting: waiting)
                        case nil: ContentUnavailableView("Pick a conversation", systemImage: "bubble.left.and.bubble.right")
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                .sheet(isPresented: $sendingSecret) { SecretSendSheet(model: model, people: people.value?.array ?? []) }
            }
            .background(Ink.window)
        }
        .keepsFresh(who, model, every: 5)
        .keepsFresh(channels, model, every: 5)
        .keepsFresh(people, model, every: 60)
        .keepsFresh(waiting, model, every: 15)
        .keepsFresh(digest, model, every: 30)
    }
}

enum RoomTarget: Hashable {
    case catchUp
    case channel(String, String)
    case person(String)
    case session(String, String)
    case teammateSession(String)
    case secrets
}

private struct RoomSidebar: View {
    let model: TodayModel
    let who: PageData
    let channels: PageData
    let people: PageData
    let waiting: PageData
    let digest: PageData
    @Binding var target: RoomTarget?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 2) {
                catchUp
                if let asks = model.snapshot?.asks, !asks.isEmpty {
                    MiniHead(title: "Needs a reply", count: asks.count)
                    ForEach(asks) { ask in
                        row(.person(ask.fromName ?? ""), lead: AnyView(HealthDot(.waits)), name: ask.fromName ?? "A session", last: ask.text)
                    }
                }
                if let count = waiting.value?.count, count > 0 {
                    row(.secrets, lead: AnyView(Image(systemName: "lock.shield").foregroundStyle(Ink.ask)), name: "Sent to you",
                        last: "\(plural(count, "secret")) to open", trailing: "\(count)")
                }
                MiniHead(title: "People")
                let teammates = who.value?["teammates"].array ?? []
                let listed = (people.value?.array ?? []).compactMap { $0["id"].string }
                let online = Set(teammates.compactMap { $0["address"].string?.components(separatedBy: "/").first })
                let everyone = Array(Set(listed).union(online)).sorted()
                if everyone.isEmpty { empty("No teammates linked yet. Link this Mac to a hub to see them.") }
                ForEach(everyone, id: \.self) { person in
                    row(.person(person), lead: AnyView(Avatar(name: name(person))), name: name(person),
                        last: online.contains(person) ? "\(plural(teammates.filter { $0["address"].string?.hasPrefix(person + "/") == true }.count, "session")) working" : "Away",
                        dot: online.contains(person) ? .working : .off)
                }
                MiniHead(title: "Your sessions")
                let members = (who.value?["members"].array ?? []).filter { $0["parent"].isNull }
                if members.isEmpty { empty("No live sessions on this Mac.") }
                ForEach(members, id: \.self) { member in
                    let state = member["status"].string == "live" || member["status"].string == "working" ? HealthDot.Health.working : .quiet
                    row(.session(member["session_id"].text, member["handle"].text), lead: AnyView(HealthDot(state)),
                        name: member["handle"].text, last: member["doing"].string ?? member["status"].text,
                        trailing: member["unread"].int.flatMap { $0 > 0 ? "\($0)" : nil })
                }
                ForEach(everyone.filter { person in teammates.contains { $0["address"].string?.hasPrefix(person + "/") == true } }, id: \.self) { person in
                    MiniHead(title: "\(name(person))’s sessions")
                    ForEach(teammates.filter { $0["address"].string?.hasPrefix(person + "/") == true }, id: \.self) { session in
                        let label = session["address"].text.components(separatedBy: "/").dropFirst().joined(separator: "/")
                        row(.teammateSession(session["address"].text), lead: AnyView(HealthDot(word: session["status"].string)),
                            name: label, last: session["doing"].string ?? session["status"].text)
                    }
                }
                let items = (channels.value?.array ?? []).filter { !["all", "owner", "repo"].contains($0["kind"].string ?? "") }
                let rooms = (channels.value?.array ?? []).filter { ["all", "repo"].contains($0["kind"].string ?? "") }
                if !rooms.isEmpty {
                    MiniHead(title: "Channels")
                    ForEach(rooms, id: \.self) { channel in
                        row(.channel(channel["id"].text, channel["label"].text),
                            lead: AnyView(Image(systemName: channel["kind"].string == "all" ? "number" : "folder").foregroundStyle(Ink.tertiary)),
                            name: channel["label"].text, last: nil, trailing: unread(channel))
                    }
                }
                if !items.isEmpty {
                    MiniHead(title: "Item threads", count: items.count)
                    ForEach(items, id: \.self) { channel in
                        row(.channel(channel["id"].text, channel["label"].text),
                            lead: AnyView(Text(channel["id"].text).font(TextStyle.mono).foregroundStyle(Ink.tertiary)),
                            name: channel["label"].text, last: nil, trailing: unread(channel))
                    }
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 10)
        }
        .scrollIndicators(.never)
    }

    /// Since the last day: how many messages, what asked you, and how many status notes are folded away.
    @ViewBuilder
    private var catchUp: some View {
        if let digest = digest.value {
            Button {
                target = .catchUp
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Since yesterday").font(TextStyle.headline).foregroundStyle(Ink.label)
                        Spacer()
                        Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.tertiary)
                    }
                    Text(summary(digest)).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                        .multilineTextAlignment(.leading)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .surface()
                .contentShape(Rectangle())
            }
            .buttonStyle(PressStyle())
            .padding(.bottom, 4)
            .help("Open the catch-up")
        }
    }

    private func summary(_ digest: JSON) -> String {
        var parts = ["\(plural(digest["messages"].int ?? 0, "message"))"]
        let unanswered = digest["unanswered"].count
        if unanswered > 0 { parts.append("\(plural(unanswered, "ask")) without an answer") }
        let asked = digest["decisions_asked"].int ?? 0
        if asked > 0 { parts.append("\(plural(asked, "decision")) asked, \(digest["decisions_answered"].int ?? 0) answered") }
        let threads = digest["threads"].count
        if threads > 0 { parts.append("\(plural(threads, "item thread")) moved") }
        return parts.joined(separator: ". ") + "."
    }

    private func unread(_ channel: JSON) -> String? {
        if let mentions = channel["mentions"].int, mentions > 0 { return "@\(mentions)" }
        return channel["unread"].int.flatMap { $0 > 0 ? "\($0)" : nil }
    }

    private func empty(_ text: String) -> some View {
        Text(text).font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 10).padding(.bottom, 4)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func row(_ value: RoomTarget, lead: AnyView, name: String, last: String?, trailing: String? = nil,
                     dot: HealthDot.Health? = nil) -> some View {
        let isOn = target == value
        return Button {
            target = value
        } label: {
            HStack(spacing: 10) {
                lead.frame(minWidth: 20)
                VStack(alignment: .leading, spacing: 1) {
                    Text(name).font(.system(size: 13, weight: .medium)).foregroundStyle(Ink.label).lineLimit(1)
                    if let last, !last.isEmpty {
                        Text(last).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
                    }
                }
                Spacer(minLength: 4)
                if let trailing { Text(trailing).font(TextStyle.caption).monospacedDigit().foregroundStyle(Ink.tertiary) }
                if let dot { HealthDot(dot, size: 6) }
            }
            .padding(.horizontal, 8)
            .frame(minHeight: 40)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(isOn ? Ink.accentFill : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }

    private func name(_ id: String) -> String {
        people.value?.array.first { $0["id"].string == id }?["name"].string ?? id
    }
}

/// The catch-up summary: the last day's traffic, threads, unanswered asks and pins.
private struct RoomCatchUp: View {
    let model: TodayModel
    @State private var hours = 24
    @State private var data = PageData("room.digest", args: ["hours": 24])

    var body: some View {
        PageBody(data: data, title: "Room") { digest in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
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
                    Text("\(plural(digest["messages"].int ?? 0, "message")), \(plural(digest["decisions_asked"].int ?? 0, "decision")) asked and \(digest["decisions_answered"].text) answered, \(plural(digest["unanswered"].count, "ask")) still open.")
                        .font(TextStyle.body).foregroundStyle(Ink.secondary)
                    if let supervisor = digest["supervisor"]["handle"].string {
                        Label("\(supervisor) takes your questions while you are away", systemImage: "person.badge.shield.checkmark")
                            .font(TextStyle.callout).foregroundStyle(Ink.secondary)
                    }
                    let members = digest["by_member"].array
                    if !members.isEmpty {
                        Text("Who spoke: " + members.map { "\($0[0].text) \($0[1].text)" }.joined(separator: " · "))
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                    }
                    SectionHead(title: "Item threads", count: digest["threads"].count)
                    if digest["threads"].array.isEmpty {
                        Text("No item thread moved in this window.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(digest["threads"].array, id: \.self) { thread in
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 8) {
                                    ItemLink(id: thread["work"].text, title: thread["title"].string)
                                    Spacer()
                                    if let open = thread["open_requests"].int, open > 0 { ToneChip("\(open) open", tone: .ask) }
                                    Ago(value: thread["last_at"])
                                }
                                Text("\(thread["last_from"].text): \(thread["last_text"].text)").font(TextStyle.callout)
                                    .foregroundStyle(Ink.secondary).lineLimit(2)
                            }
                            .padding(12)
                            .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
                        }
                    }
                    .surface(Radius.group)
                    let pins = digest["pins"].array
                    if !pins.isEmpty {
                        SectionHead(title: "Pinned", count: pins.count)
                        ForEach(pins, id: \.self) { pin in FactRow(title: pin["text"].text, subtitle: pin["kind"].string) { Ago(value: pin["at"]) } }
                    }
                }
                .padding(Gap.page)
                .frame(maxWidth: 760, alignment: .leading)
            }
        }
        .onChange(of: hours) { _, value in
            data.args = ["hours": .number(Double(value))]
            Task { await data.load(model) }
        }
        .keepsFresh(data, model, every: 20, key: "\(hours)")
    }
}

/// A conversation: a channel (all, a repo, an item's thread), a person, or a teammate's session.
private struct RoomConversation: View {
    let model: TodayModel
    let target: RoomTarget
    @State private var data: PageData
    @State private var chatter = false
    @State private var open: String?
    @State private var draft = ""
    @State private var asRequest = false

    init(model: TodayModel, target: RoomTarget) {
        self.model = model
        self.target = target
        _data = State(initialValue: PageData("room.stream", args: ["channel": .string(Self.channel(of: target)), "notices": false]))
    }

    private static func channel(of target: RoomTarget) -> String {
        if case .channel(let id, _) = target { return id }
        return "all"
    }

    private var title: String {
        switch target {
        case .channel(_, let label): label
        case .person(let id): id
        case .teammateSession(let address): address
        default: "Room"
        }
    }

    /// Who a message goes to: a person, a teammate's session, a repo's channel, or everyone.
    private var to: String {
        switch target {
        case .person(let id): id
        case .teammateSession(let address): address
        case .channel(let id, _) where id.hasPrefix("repo:"): id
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
        to == "all" ? "Message the room" : "Message " + to
    }

    /// When the reader will see it.
    private var hint: String {
        switch target {
        case .person: "They get it on their laptops at once."
        case .teammateSession: "That session reads it after its next step."
        default: work == nil ? "Everyone in the room gets it." : "Everyone on the thread gets it, its sessions included."
        }
    }

    @Environment(\.openItem) private var openItem

    /// The item an item channel's messages are about.
    private var work: String? {
        if case .channel(let id, _) = target, !["all", "owner"].contains(id), !id.hasPrefix("repo:") { return id }
        return nil
    }

    var body: some View {
        HSplitView {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    if case .person(let id) = target { Avatar(name: id, size: 28) } else {
                        Image(systemName: work == nil ? "number" : "rectangle.split.3x1").foregroundStyle(Ink.tertiary).frame(width: 28)
                    }
                    VStack(alignment: .leading, spacing: 1) {
                        Text(title).font(TextStyle.title).foregroundStyle(Ink.label)
                        if let work {
                            Button { openItem(work) } label: { Text("\(work) · open the item").font(TextStyle.callout) }
                                .buttonStyle(.plain).foregroundStyle(Ink.accent)
                        }
                    }
                    Spacer()
                    Toggle("Status notes", isOn: $chatter).toggleStyle(.switch).controlSize(.mini)
                        .help("Notes between sessions and loom’s notices are folded away unless you show them")
                }
                .padding(.horizontal, Gap.xl)
                .frame(minHeight: 56)
                .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
                PageBody(data: data, title: title) { page in
                    let posts = filtered(page["posts"].array)
                    ScrollViewReader { reader in
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 8) {
                                if let hidden = page["notices_hidden"].int, hidden > 0, !chatter {
                                    Button("\(plural(hidden, "status note")) hidden · Show") { chatter = true }
                                        .buttonStyle(.loom(.plain, small: true))
                                }
                                if posts.isEmpty {
                                    Text("No messages here yet.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                                }
                                ForEach(posts.reversed(), id: \.self) { post in
                                    RoomBubble(post: post, selected: open == post["id"].string)
                                        .onTapGesture { open = post["id"].string }
                                        .id(post["id"].text)
                                }
                            }
                            .padding(.horizontal, Gap.xl)
                            .padding(.vertical, 12)
                        }
                        .onAppear { if let last = posts.first?["id"].string { reader.scrollTo(last, anchor: .bottom) } }
                    }
                }
                Composer(placeholder: placeholder, draft: $draft, hint: hint, isBusy: data.acting, send: send) {
                    Toggle("Ask", isOn: $asRequest).toggleStyle(.checkbox).help("Send as a request that waits for an answer")
                }
            }
            .frame(minWidth: 360)
            if let open {
                RoomMessagePane(model: model, id: open, close: { self.open = nil })
                    .frame(minWidth: 260, idealWidth: 320, maxWidth: 420)
            }
        }
        .onChange(of: chatter) { _, show in
            data.args = ["channel": .string(Self.channel(of: target)), "notices": .bool(show)]
            Task { await data.load(model) }
        }
        .task(id: Self.channel(of: target)) {
            _ = await data.fetch(model, "room.read", ["channel": .string(Self.channel(of: target))])
        }
        .keepsFresh(data, model, every: 4, key: "\(target)|\(chatter)")
    }

    private func filtered(_ posts: [JSON]) -> [JSON] {
        var rows = posts
        if case .person(let person) = target {
            rows = rows.filter { post in
                [post["to"].string, post["from_actor"].string, post["from_name"].string, post["who"].string]
                    .compactMap { $0 }.contains { $0 == person || $0.hasPrefix(person + "/") || $0.hasSuffix(":" + person) }
            }
        } else if case .teammateSession(let address) = target {
            rows = rows.filter { $0["to"].string == address || $0["who"].string == address || $0["from_name"].string == address }
        }
        if !chatter {
            rows = rows.filter { post in
                post["from_session"].isNull || post["for_owner"].bool || post["direction"].string == "in" && post["to"].string == nil
                    || post["via"].string == "board"
            }
        }
        return rows
    }

    private func send() {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        let args = JSON.args([
            "text": .string(text),
            "to": .string(to),
            "teammate": toTeammate ? .bool(true) : nil,
            "work": work.map(JSON.string),
            "kind": asRequest ? "request" : nil,
            "by": asRequest ? "1h" : nil,
        ])
        Task {
            if await data.act(model, "room.post", args) { draft = ""; asRequest = false }
        }
    }
}

private struct RoomBubble: View {
    let post: JSON
    let selected: Bool

    private var mine: Bool { post["via"].string == "board" || post["direction"].string == "out" && post["from_session"].isNull }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            MessageRow(name: post["who"].string ?? post["from_name"].string ?? post["from_actor"].text,
                       isSession: !post["from_session"].isNull, isMine: mine, at: post["at"].string ?? "",
                       text: post["text"].text, receipt: receipt)
            HStack(spacing: 8) {
                if let kind = post["kind"].string, kind == "request" { ToneChip(post["open"].bool ? "Waits for an answer" : "Asked", tone: .ask) }
                if let work = post["work"].string { ItemLink(id: work) }
                if let replies = post["replies"].int, replies > 0 { Text(plural(replies, "reply")).font(TextStyle.caption).foregroundStyle(Ink.tertiary) }
            }
            .padding(.leading, 38)
        }
        .padding(.horizontal, 6)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(selected ? Ink.accentFill : .clear))
        .contentShape(Rectangle())
    }

    private var receipt: String? {
        guard mine else { return nil }
        if let read = post["acked_at"].date { return "Read \(read.formatted(date: .omitted, time: .shortened))" }
        let to = post["recipients"].array.compactMap(\.string)
        return to.isEmpty ? "Sent" : "Delivered to \(to.joined(separator: ", "))"
    }
}

/// The message box at a conversation's foot: secret-free text, Send, and when the reader will see it.
struct Composer<Extra: View>: View {
    let placeholder: String
    @Binding var draft: String
    let hint: String
    let isBusy: Bool
    let send: () -> Void
    @ViewBuilder var extra: () -> Extra

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .bottom, spacing: 8) {
                TextField(placeholder, text: $draft, axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...6)
                    .onSubmit(send)
                    .accessibilityLabel(placeholder)
                extra()
                SendButton(help: "Send (↩)", isEnabled: !draft.trimmed.isEmpty && !isBusy, action: send)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(Ink.card))
            .overlay(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).strokeBorder(Ink.strongLine))
            Text(hint).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
        }
        .padding(.horizontal, Gap.xl)
        .padding(.vertical, 12)
    }
}

/// One message with its replies and delivered/read receipts.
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
        PageBody(data: data, title: "Message") { view in
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Thread").font(.headline)
                    Spacer()
                    Button(action: close) { Image(systemName: "xmark") }.buttonStyle(.borderless)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(view["message"]["text"].text).textSelection(.enabled)
                        PageHeading(title: "Receipts", count: view["receipts"].count)
                        if view["receipts"].array.isEmpty { EmptyLine("Not delivered yet.") }
                        ForEach(view["receipts"].array, id: \.self) { receipt in
                            HStack {
                                Text(receipt["to"].text)
                                Spacer()
                                if let seen = receipt["seen_at"].date {
                                    Label("Read \(seen.formatted(.relative(presentation: .named)))", systemImage: "eye").font(.caption)
                                } else if let delivered = receipt["delivered_at"].date {
                                    Label("Delivered \(delivered.formatted(.relative(presentation: .named)))", systemImage: "checkmark").font(.caption)
                                }
                            }
                            .foregroundStyle(.secondary)
                        }
                        PageHeading(title: "Replies", count: view["replies"].count)
                        ForEach(view["replies"].array, id: \.self) { message in
                            VStack(alignment: .leading, spacing: 2) {
                                HStack { Text(message["from_name"].string ?? message["from_actor"].text).font(.caption.bold()); Spacer(); Ago(value: message["at"]) }
                                Text(message["text"].text).textSelection(.enabled)
                            }
                        }
                    }
                }
                HStack {
                    TextField("Reply", text: $reply).onSubmit(send)
                    Button("Reply", action: send).disabled(reply.isEmpty || data.acting)
                }
            }
            .padding(12)
        }
        .keepsFresh(data, model, every: 5, key: id)
    }

    private func send() {
        let text = reply
        Task { if await data.act(model, "room.post", ["text": .string(text), "reply_to": .string(id)]) { reply = "" } }
    }
}

/// A chat with one of this laptop's sessions: its messages, and a box to message it (it reads it on its next turn).
private struct RoomSessionChat: View {
    let model: TodayModel
    let id: String
    let label: String
    @State private var data: PageData
    @State private var draft = ""

    init(model: TodayModel, id: String, label: String) {
        self.model = model
        self.id = id
        self.label = label
        _data = State(initialValue: PageData("session.get", args: ["id": .string(id)]))
    }

    var body: some View {
        VStack(spacing: 0) {
            PageBody(data: data, title: label) { view in
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 10) {
                            Image(systemName: "terminal").font(.system(size: 12, weight: .semibold)).foregroundStyle(Ink.secondary)
                                .frame(width: 28, height: 28)
                                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Ink.fill))
                            VStack(alignment: .leading, spacing: 1) {
                                HStack(spacing: 6) {
                                    Text(label).font(TextStyle.title).foregroundStyle(Ink.label)
                                    Text("your session").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.tertiary)
                                        .padding(.horizontal, 5).overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Ink.strongLine))
                                    if let status = view["lane"]["status"].string {
                                        HealthDot(word: status)
                                        Text(status.words).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                                    }
                                }
                                if let work = view["lane"]["now"]["work"]["id"].string {
                                    ItemLink(id: work, title: view["lane"]["now"]["work"]["title"].string)
                                }
                            }
                        }
                        .padding(.bottom, 6)
                        if let summary = view["lane"]["now"]["summary"].string {
                            Text(summary).font(TextStyle.callout).foregroundStyle(Ink.secondary)
                        }
                        if view["messages"].array.isEmpty {
                            Text("No messages with this session yet.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                        }
                        ForEach(view["messages"].array, id: \.self) { message in
                            RoomBubble(post: message, selected: false)
                        }
                    }
                    .padding(12)
                }
            }
            Composer(placeholder: "Message \(label)", draft: $draft,
                     hint: "\(label) reads messages after its next step, usually within a minute.", isBusy: data.acting) {
                let text = draft
                Task { if await data.act(model, "session.message", ["id": .string(id), "text": .string(text)]) { draft = "" } }
            } extra: {
                EmptyView()
            }
        }
        .keepsFresh(data, model, every: 4, key: id)
    }
}

/// What teammates sent this person: each opened once, a secret shown once, a file saved to Downloads.
private struct RoomSecrets: View {
    let model: TodayModel
    let waiting: PageData
    @State private var opened: JSON?

    var body: some View {
        PageBody(data: waiting, title: "Sent to you") { list in
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    PageHeading(title: "Sent to you", count: list.count)
                    Text("Each opens once: the hub deletes it as it hands it to this Mac.").foregroundStyle(.secondary)
                    if list.array.isEmpty { EmptyLine("Nothing waits to be opened.") }
                    ForEach(list.array, id: \.self) { send in
                        FactRow(title: send["label"].text, subtitle: "\(send["kind"].text) from \(send["from"].text)") {
                            Text("expires").font(.caption).foregroundStyle(.secondary)
                            Ago(value: send["expires_at"])
                            Button("Open") {
                                Task {
                                    opened = await waiting.fetch(model, "secret.open", ["id": send["id"]])
                                    await waiting.load(model)
                                }
                            }
                        }
                    }
                }
                .padding(20)
            }
        }
        .sheet(item: Binding(get: { opened.map(OpenedSend.init) }, set: { if $0 == nil { opened = nil } })) { send in
            VStack(alignment: .leading, spacing: 12) {
                Text(send.value["label"].text).font(.headline)
                Text("From \(send.value["from"].text). Shown once: copy it now.").foregroundStyle(.secondary)
                if let saved = send.value["saved"].string {
                    Label("Saved to \(saved)", systemImage: "arrow.down.doc")
                } else {
                    Text(send.value["value"].text).font(.body.monospaced()).textSelection(.enabled).pagePanel()
                    Button("Copy") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(send.value["value"].text, forType: .string)
                    }
                }
                HStack { Spacer(); Button("Done") { opened = nil }.keyboardShortcut(.defaultAction) }
            }
            .padding(20)
            .frame(width: 420)
        }
    }

    private struct OpenedSend: Identifiable {
        let value: JSON
        var id: String { value["id"].text }
    }
}

/// Text sealed to each linked laptop of one teammate (`loom room secret send`). The value never shows again here.
private struct SecretSendSheet: View {
    let model: TodayModel
    let people: [JSON]
    @Environment(\.dismiss) private var dismiss
    @State private var data = PageData("secret.waiting")
    @State private var to = ""
    @State private var label = ""
    @State private var value = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Send secret text").font(.headline)
            Text("Encrypted on this Mac to each of the teammate’s linked laptops; only they can open it, once.")
                .foregroundStyle(.secondary)
            Picker("To", selection: $to) {
                Text("Choose a teammate").tag("")
                ForEach(people, id: \.self) { person in Text(person["name"].string ?? person["id"].text).tag(person["id"].text) }
            }
            TextField("What it is (shown to them)", text: $label)
            SecureField("The secret", text: $value)
            if let error = data.error { Text(error).foregroundStyle(.orange) }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Send") {
                    let args: JSON = ["to": .string(to), "label": .string(label), "value": .string(value)]
                    Task {
                        if await data.fetch(model, "secret.send", args) != nil {
                            value = ""
                            dismiss()
                        }
                    }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(to.isEmpty || label.isEmpty || value.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 440)
        .onDisappear { value = "" }
    }
}
