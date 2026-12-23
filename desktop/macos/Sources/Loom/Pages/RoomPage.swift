// Adapted from loom's web board room (routes/room, routes/team); layout after OpenBoard's sidebar and chat
// panes (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The room as chat (LOOM-772): who is online (people and their sessions, this laptop's sessions and subagents),
/// a conversation with a person, a session or an item's thread, delivered and read receipts, agent chatter muted
/// by default, encrypted text to one teammate, and a catch-up summary.
struct RoomPage: View {
    let model: TodayModel
    @State private var who = PageData("room.who")
    @State private var channels = PageData("room.channels")
    @State private var people = PageData("team.list")
    @State private var waiting = PageData("secret.waiting")
    @State private var target: RoomTarget? = .catchUp
    @State private var sendingSecret = false

    var body: some View {
        ItemHost(model: model) {
            HSplitView {
                RoomSidebar(who: who, channels: channels, people: people, waiting: waiting, target: $target)
                    .frame(minWidth: 220, idealWidth: 260, maxWidth: 340)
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
                .frame(minWidth: 420, maxWidth: .infinity, maxHeight: .infinity)
            }
            .toolbar {
                ToolbarItem {
                    Button { sendingSecret = true } label: { Label("Send secret text", systemImage: "lock.shield") }
                        .help("Send text encrypted to one teammate")
                }
            }
            .sheet(isPresented: $sendingSecret) { SecretSendSheet(model: model, people: people.value?.array ?? []) }
            .navigationTitle("Room")
        }
        .keepsFresh(who, model, every: 5)
        .keepsFresh(channels, model, every: 5)
        .keepsFresh(people, model, every: 60)
        .keepsFresh(waiting, model, every: 15)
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
    let who: PageData
    let channels: PageData
    let people: PageData
    let waiting: PageData
    @Binding var target: RoomTarget?

    var body: some View {
        List(selection: $target) {
            Label("Catch up", systemImage: "text.badge.checkmark").tag(RoomTarget.catchUp)
            if let count = waiting.value?.count, count > 0 {
                Label("Sent to you", systemImage: "lock.shield").badge(count).tag(RoomTarget.secrets)
            }
            Section("People") {
                let teammates = who.value?["teammates"].array ?? []
                let listed = (people.value?.array ?? []).compactMap { $0["id"].string }
                let online = Set(teammates.compactMap { $0["address"].string?.components(separatedBy: "/").first })
                let everyone = Array(Set(listed).union(online)).sorted()
                if everyone.isEmpty { Text("No teammates linked").foregroundStyle(.secondary) }
                ForEach(everyone, id: \.self) { person in
                    DisclosureGroup {
                        ForEach(teammates.filter { $0["address"].string?.hasPrefix(person + "/") == true }, id: \.self) { session in
                            HStack {
                                Text(session["address"].text.components(separatedBy: "/").dropFirst().joined(separator: "/"))
                                Spacer()
                                Text(session["status"].text).font(.caption).foregroundStyle(.secondary)
                            }
                            .tag(RoomTarget.teammateSession(session["address"].text))
                        }
                    } label: {
                        HStack {
                            Circle().fill(online.contains(person) ? Color.green : Color.secondary.opacity(0.4)).frame(width: 7, height: 7)
                            Text(name(person))
                        }
                        .tag(RoomTarget.person(person))
                    }
                }
            }
            Section("This Mac’s sessions") {
                let members = who.value?["members"].array ?? []
                let roots = members.filter { $0["parent"].isNull }
                if roots.isEmpty { Text("No live sessions").foregroundStyle(.secondary) }
                ForEach(roots, id: \.self) { member in
                    sessionRow(member, members: members, depth: 0)
                }
            }
            Section("Channels") {
                ForEach(channels.value?.array ?? [], id: \.self) { channel in
                    HStack {
                        Image(systemName: icon(channel["kind"].string))
                        Text(channel["label"].text).lineLimit(1)
                        Spacer()
                        if let mentions = channel["mentions"].int, mentions > 0 { Text("@\(mentions)").foregroundStyle(.orange) }
                        if let unread = channel["unread"].int, unread > 0 { Text("\(unread)").monospacedDigit().foregroundStyle(.secondary) }
                    }
                    .tag(RoomTarget.channel(channel["id"].text, channel["label"].text))
                }
            }
        }
        .listStyle(.sidebar)
    }

    private func sessionRow(_ member: JSON, members: [JSON], depth: Int) -> AnyView {
        let children = members.filter { $0["parent"].string == member["handle"].string }
        return AnyView(Group {
            HStack {
                Circle().fill(member["status"].string == "live" || member["status"].string == "working" ? Color.green : Color.secondary.opacity(0.4))
                    .frame(width: 7, height: 7)
                VStack(alignment: .leading, spacing: 1) {
                    Text(member["handle"].text).lineLimit(1)
                    if let described = member["described"].string {
                        Text(described).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                Spacer()
                if let unread = member["unread"].int, unread > 0 { Text("\(unread)").foregroundStyle(.secondary) }
            }
            .padding(.leading, CGFloat(depth) * 14)
            .help(member["described"].string ?? member["doing"].string ?? member["status"].text)
            .tag(RoomTarget.session(member["session_id"].text, member["handle"].text))
            ForEach(children, id: \.self) { child in sessionRow(child, members: members, depth: depth + 1) }
        })
    }

    private func name(_ id: String) -> String {
        people.value?.array.first { $0["id"].string == id }?["name"].string ?? id
    }

    private func icon(_ kind: String?) -> String {
        switch kind {
        case "all": "number"
        case "owner": "person.crop.circle"
        case "repo": "folder"
        default: "square.stack"
        }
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
                VStack(alignment: .leading, spacing: 14) {
                    HStack {
                        PageHeading(title: "Catch up")
                        Picker("Since", selection: $hours) {
                            Text("Last 8 hours").tag(8)
                            Text("Last day").tag(24)
                            Text("Last 3 days").tag(72)
                            Text("Last week").tag(168)
                        }
                        .fixedSize()
                    }
                    HStack(spacing: 10) {
                        PageStat(label: "messages", value: digest["messages"].text)
                        PageStat(label: "decisions asked", value: digest["decisions_asked"].text)
                        PageStat(label: "answered", value: digest["decisions_answered"].text)
                        PageStat(label: "unanswered asks", value: "\(digest["unanswered"].count)")
                    }
                    if let supervisor = digest["supervisor"]["handle"].string {
                        Label("\(supervisor) takes your questions while you are away", systemImage: "person.badge.shield.checkmark")
                    }
                    let members = digest["by_member"].array
                    if !members.isEmpty {
                        PageHeading(title: "Who spoke", count: members.count)
                        Text(members.map { "\($0[0].text) \($0[1].text)" }.joined(separator: " · ")).foregroundStyle(.secondary)
                    }
                    PageHeading(title: "Threads", count: digest["threads"].count)
                    if digest["threads"].array.isEmpty { EmptyLine("No item threads moved in this window.") }
                    ForEach(digest["threads"].array, id: \.self) { thread in
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                ItemLink(id: thread["work"].text, title: thread["title"].string)
                                Spacer()
                                if let open = thread["open_requests"].int, open > 0 { StateChip("\(open) open", tint: .orange) }
                                Ago(value: thread["last_at"])
                            }
                            Text("\(thread["last_from"].text): \(thread["last_text"].text)").lineLimit(2).foregroundStyle(.secondary)
                        }
                    }
                    let pins = digest["pins"].array
                    if !pins.isEmpty {
                        PageHeading(title: "Pinned", count: pins.count)
                        ForEach(pins, id: \.self) { pin in FactRow(title: pin["text"].text, subtitle: pin["kind"].string) { Ago(value: pin["at"]) } }
                    }
                }
                .padding(20)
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

    /// The item an item channel's messages are about.
    private var work: String? {
        if case .channel(let id, _) = target, !["all", "owner"].contains(id), !id.hasPrefix("repo:") { return id }
        return nil
    }

    var body: some View {
        HSplitView {
            VStack(spacing: 0) {
                HStack {
                    Text(title).font(.headline)
                    Spacer()
                    Toggle("Show agent chatter", isOn: $chatter).toggleStyle(.switch).controlSize(.small)
                        .help("Messages between sessions and loom’s notices are muted unless you show them")
                }
                .padding(10)
                Divider()
                PageBody(data: data, title: title) { page in
                    let posts = filtered(page["posts"].array)
                    ScrollViewReader { reader in
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 8) {
                                if let hidden = page["notices_hidden"].int, hidden > 0, !chatter {
                                    Text("\(plural(hidden, "notice")) from loom muted").font(.caption).foregroundStyle(.secondary)
                                }
                                if posts.isEmpty { EmptyLine("No messages here yet.") }
                                ForEach(posts.reversed(), id: \.self) { post in
                                    RoomBubble(post: post, selected: open == post["id"].string)
                                        .onTapGesture { open = post["id"].string }
                                        .id(post["id"].text)
                                }
                            }
                            .padding(12)
                        }
                        .onAppear { if let last = posts.first?["id"].string { reader.scrollTo(last, anchor: .bottom) } }
                    }
                }
                Divider()
                HStack(alignment: .bottom) {
                    TextField(placeholder, text: $draft, axis: .vertical)
                        .lineLimit(1...6)
                        .onSubmit(send)
                    Toggle("Ask", isOn: $asRequest).toggleStyle(.checkbox).help("Send as a request that waits for an answer")
                    Button("Send", action: send)
                        .keyboardShortcut(.return, modifiers: .command)
                        .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || data.acting)
                }
                .padding(10)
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
        HStack {
            if mine { Spacer(minLength: 60) }
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(post["who"].string ?? post["from_name"].string ?? post["from_actor"].text).font(.caption.weight(.semibold))
                    if let to = post["to"].string, !to.isEmpty, to != "all" { Text("→ \(to)").font(.caption).foregroundStyle(.secondary) }
                    if let kind = post["kind"].string, kind != "fyi" { StateChip(kind) }
                    Spacer(minLength: 4)
                    Ago(value: post["at"])
                }
                Text(post["text"].text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    if let work = post["work"].string { ItemLink(id: work) }
                    if let replies = post["replies"].int, replies > 0 { Text(plural(replies, "reply")).font(.caption).foregroundStyle(.secondary) }
                    if post["open"].bool { StateChip("waiting for an answer", tint: .orange) }
                    if mine { Image(systemName: post["acked_at"].isNull ? "checkmark" : "checkmark.circle.fill").font(.caption).foregroundStyle(.secondary)
                        .help(post["acked_at"].isNull ? "Sent" : "Read") }
                }
            }
            .padding(8)
            .background(selected ? Color.accentColor.opacity(0.15) : mine ? Color.accentColor.opacity(0.07) : Color.secondary.opacity(0.07),
                        in: RoundedRectangle(cornerRadius: 8))
            if !mine { Spacer(minLength: 60) }
        }
        .contentShape(Rectangle())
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
                        HStack {
                            Text(label).font(.headline)
                            if let status = view["lane"]["status"].string { StateChip.stage(status) }
                            Spacer()
                            if let work = view["lane"]["now"]["work"]["id"].string { ItemLink(id: work, title: view["lane"]["now"]["work"]["title"].string) }
                        }
                        if let summary = view["lane"]["now"]["summary"].string { Text(summary).foregroundStyle(.secondary) }
                        if view["messages"].array.isEmpty { EmptyLine("No messages with this session yet.") }
                        ForEach(view["messages"].array, id: \.self) { message in
                            RoomBubble(post: message, selected: false)
                        }
                    }
                    .padding(12)
                }
            }
            Divider()
            HStack {
                TextField("Message \(label): it reads it on its next turn", text: $draft, axis: .vertical).lineLimit(1...6)
                Button("Send") {
                    let text = draft
                    Task { if await data.act(model, "session.message", ["id": .string(id), "text": .string(text)]) { draft = "" } }
                }
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || data.acting)
            }
            .padding(10)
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
