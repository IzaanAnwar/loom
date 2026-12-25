import SwiftUI

/// The catch-up: what the room said while the owner was away, by item thread, with the questions still open.
struct RoomCatchUp: View {
    let model: TodayModel
    let open: (RoomTarget) -> Void
    @State private var hours = 24
    @State private var data = PageData(.roomDigest, args: ["hours": 24])
    /// The one message several threads share, opened to show those threads.
    @State private var shared: String?

    private static let spans = [(8, "Last 8 Hours"), (24, "Last 24 Hours"), (72, "Last 3 Days"), (168, "Last Week")]

    var body: some View {
        PageBody(data: data, title: "the catch-up") { digest in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    PageHeadline(title: headline(digest), lead: lead(digest))
                    if let supervisor = digest["supervisor"]["handle"].string {
                        Label("\(supervisor) takes your questions while you are away", systemImage: "person.badge.shield.checkmark")
                            .font(TextStyle.callout).foregroundStyle(Ink.secondary)
                            .padding(.bottom, 8)
                    }
                    let threads = Self.within(digest)
                    if threads.isEmpty {
                        Text("No item thread moved.").foregroundStyle(Ink.tertiary).padding(.horizontal, 10).padding(.vertical, 10)
                    } else {
                        SectionLabel("Threads that moved", top: 0)
                        ForEach(Self.byMessage(threads), id: \.first?["work"]) { group in
                            if group.count == 1, let thread = group.first {
                                ThreadLine(thread: thread) { open(.channel(thread["work"].text)) }
                            } else {
                                let key = group.first?["work"].text ?? ""
                                FoldRow(isOpen: shared == key) {
                                    SharedLine(threads: group, isOpen: shared == key) {
                                        withMotion(Motion.fold) { shared = shared == key ? nil : key }
                                    }
                                } content: {
                                    ForEach(group, id: \.["work"]) { thread in
                                        ThreadLine(thread: thread, showsLast: false) { open(.channel(thread["work"].text)) }.padding(.leading, 30)
                                    }
                                }
                            }
                        }
                    }
                    let pins = digest["pins"].array
                    if !pins.isEmpty {
                        SectionLabel("Pinned")
                        ForEach(pins, id: \.self) { pin in
                            HStack(alignment: .firstTextBaseline, spacing: 10) {
                                Image(systemName: "pin").font(Glyph.fact).foregroundStyle(Ink.tertiary).frame(width: 18)
                                Text(pin["text"].text.plainLine).foregroundStyle(Ink.label).lineLimit(2)
                                Spacer(minLength: 8)
                                Ago(value: pin["at"])
                            }
                            .padding(.horizontal, 10)
                            .frame(minHeight: 34)
                        }
                    }
                }
                .pageColumn()
            }
            .pageScroll()
        }
        .barTools("room.catchup.since") {
            BarMenu(title: Self.spans.first { $0.0 == hours }?.1 ?? "Last 24 Hours", symbol: "clock", help: "How far back to look") {
                Picker("Since", selection: $hours) {
                    ForEach(Self.spans, id: \.0) { Text($0.1).tag($0.0) }
                }
                .pickerStyle(.inline)
            }
        }
        .onChange(of: hours) { _, value in data.args = ["hours": .number(Double(value))] }
        .keepsFresh(data, model, every: 20, key: "\(hours)")
    }

    /// Threads whose latest message is the same one (a session that handed several items back at once) together, in
    /// the order the first of them moved.
    private static func byMessage(_ threads: [JSON]) -> [[JSON]] {
        var groups: [[JSON]] = []
        for thread in threads {
            if let at = groups.firstIndex(where: { $0[0]["last_from"] == thread["last_from"] && $0[0]["last_text"] == thread["last_text"] }) {
                groups[at].append(thread)
            } else {
                groups.append([thread])
            }
        }
        return groups
    }

    /// The threads whose latest message falls in the window: the headline names where it starts, and nothing older
    /// shows under it.
    private static func within(_ digest: JSON) -> [JSON] {
        guard let since = digest["since"].date else { return digest["threads"].array }
        return digest["threads"].array.filter { ($0["last_at"].date ?? .distantPast) >= since }
    }

    private func headline(_ digest: JSON) -> String {
        let count = digest["messages"].int ?? 0
        guard count > 0 else { return "A quiet room" }
        guard let since = digest["since"].date else { return plural(count, "message") }
        return "\(plural(count, "message")) since \(Self.start(since))"
    }

    /// Where the window starts, as a person says it: "09:30", "yesterday at 09:30", "Monday at 09:30", "12 Dec".
    static func start(_ date: Date, now: Date = .now, calendar: Calendar = .current) -> String {
        let time = Clock.time(date, calendar: calendar)
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: date), to: calendar.startOfDay(for: now)).day ?? 0
        if days == 0 { return time }
        if days == 1 { return "yesterday at \(time)" }
        if days < 7 {
            let weekday = Date.VerbatimFormatStyle(format: "\(weekday: .wide)", locale: calendar.locale ?? .current,
                                                   timeZone: calendar.timeZone, calendar: calendar)
            return "\(date.formatted(weekday)) at \(time)"
        }
        return Clock.day(date, calendar: calendar)
    }

    private func lead(_ digest: JSON) -> String {
        var parts: [String] = []
        let asked = digest["decisions_asked"].int ?? 0
        if asked > 0 { parts.append("\(plural(asked, "decision")) asked, \(digest["decisions_answered"].int ?? 0) answered") }
        let unanswered = digest["unanswered"].count
        if unanswered > 0 { parts.append("\(plural(unanswered, "request")) between sessions without an answer") }
        if parts.isEmpty { return (digest["messages"].int ?? 0) == 0 ? "Nobody wrote in the room." : "Nothing waits on an answer." }
        return parts.joined(separator: ". ") + "."
    }
}

/// One item thread in the catch-up: the item, who spoke last and what they said.
private struct ThreadLine: View {
    let thread: JSON
    var showsLast = true
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "number").font(Glyph.fact).foregroundStyle(Ink.tertiary).frame(width: 18).padding(.top, 2)
                VStack(alignment: .leading, spacing: 3) {
                    Text(thread["title"].string ?? thread["work"].text).font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(1)
                    if showsLast {
                        Text("\(PlainWords.speaker(thread["last_from"].text)): \(PlainWords.Message(thread["last_text"].text).line)")
                            .font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
                VStack(alignment: .trailing, spacing: 4) {
                    Ago(value: thread["last_at"])
                    if let open = thread["open_requests"].int, open > 0 { StateWord("\(open) unanswered") }
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 9)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .help("Open the thread of \(thread["work"].text)")
    }
}

/// One message that came to several threads at once: who said it, what, and on how many threads; open, the threads.
private struct SharedLine: View {
    let threads: [JSON]
    let isOpen: Bool
    let action: () -> Void

    var body: some View {
        let first = threads[0]
        Button(action: action) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "chevron.right").font(Glyph.fold).foregroundStyle(Ink.tertiary)
                    .rotationEffect(.degrees(isOpen ? 90 : 0)).frame(width: 18).padding(.top, 3)
                VStack(alignment: .leading, spacing: 3) {
                    Text("\(PlainWords.speaker(first["last_from"].text)) on \(plural(threads.count, "thread"))")
                        .font(TextStyle.rowTitle).foregroundStyle(Ink.label)
                    Text(PlainWords.Message(first["last_text"].text).line)
                        .font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Ago(value: first["last_at"])
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 9)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .accessibilityValue(isOpen ? "open" : "folded")
        .help(threads.map { $0["work"].text }.joined(separator: ", "))
    }
}

/// A question a session asked the owner, in full, with its reply box.
struct RoomQuestion: View {
    let model: TodayModel
    let id: String

    var body: some View {
        if let question = model.snapshot?.asks.first(where: { $0.id == id }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    PageHeadline(title: question.short ?? question.text.plainLine,
                                 lead: [question.fromName.map { "\($0) asked" } ?? "A session asked",
                                        question.at.loomDate.map { ago($0) }].compactMap { $0 }.joined(separator: " "))
                    QuestionCard(message: question, model: model)
                        .surface(Radius.group)
                    // The item the ask itself names, never one its thread mentions; none, no About.
                    if let work = question.work {
                        let card = model.agents.first { $0.id == work }
                        SectionLabel("About")
                        ItemReportRow(model: model, id: work, title: card?.short ?? card?.title) {
                            // The panel's steps, the current one in the item's status colour.
                            Steps(stage: card?.stage ?? "", hue: card?.place?.hue).frame(width: 84)
                        }
                    }
                }
                .pageColumn()
            }
            .pageScroll()
        } else {
            EmptyState(symbol: "checkmark.circle", title: "Answered", detail: "This question no longer waits on you.")
        }
    }
}

/// A chat with one of this Mac's sessions: its messages, and a box to message it; it reads it on its next turn.
struct RoomSessionChat: View {
    let model: TodayModel
    let id: String
    let name: String
    @State private var data: PageData
    /// Its messages as the list shows them, made again only when an answer arrives.
    @State private var lines: [MessageLine]
    @State private var draft: String

    init(model: TodayModel, id: String, name: String) {
        self.model = model
        self.id = id
        self.name = name
        _draft = State(initialValue: ReplyDrafts["session:\(id)"])
        let data = PageData(.sessionGet, args: ["id": .string(id)], answered: model)
        _data = State(initialValue: data)
        _lines = State(initialValue: Self.lines(data.value))
    }

    private static func lines(_ view: JSON?) -> [MessageLine] { MessageLine.lines((view?["messages"].array ?? []).map(RoomPost.init)) }

    var body: some View {
        PageBody(data: data, title: name) { view in
            MessageList(lines: lines) {
                if let work = view["lane"]["now"]["work"]["id"].string {
                    ItemContext(model: model, work: work, title: view["lane"]["now"]["work"]["title"].string, caption: "\(name) is on \(work)") {
                        HealthDot(SessionState(view["lane"]["status"].string))
                    }
                    .padding(.bottom, 8)
                }
            } row: { entry, continues in
                switch entry {
                case .notes(let notes): NoteRun(notes: notes)
                case .post(let post) where post.isNote: NoteLine(note: post)
                case .post(let post): RoomBubble(post: post, me: model.me, continues: continues)
                }
            } footer: {
                Composer(placeholder: "Message \(name)", draft: $draft, hint: "\(name) reads it after its next step, usually within a minute.") {
                    await data.act(model, .sessionMessage, ["id": .string(id), "text": .string(draft.trimmed)], done: "Sent to \(name)")
                } extra: {
                    EmptyView()
                }
            }
        }
        .keepsFresh(data, model, every: 4)
        .onChange(of: data.revision) { lines = Self.lines(data.value) }
        .onChange(of: draft) { ReplyDrafts["session:\(id)"] = draft }
    }
}

/// Every session of this Mac, working first, then quiet, then stopped: the sidebar lists only those at work or waiting,
/// this lists them all, each opening its chat. A session the sidebar shows takes the sidebar's state, stopped
/// included, so the two never disagree; the rest go by the room's word.
struct RoomSessions: View {
    let sessions: [RoomMember]
    let live: [AgentBoard.LiveSession]
    /// Its name as the room calls it: a session never named goes by its first item or repo.
    let name: (RoomMember) -> String
    let work: (RoomMember) -> String?
    /// How many of its asks wait on the owner.
    let asks: (RoomMember) -> Int
    let open: (String) -> Void

    static let groups = ["Working", "Quiet", "Stopped"]

    /// Where the list files a session and how its mark is drawn.
    struct Standing: Equatable {
        let state: SessionState
        var stoppedAt: Date?

        var group: String {
            if stoppedAt != nil { return "Stopped" }
            return switch state {
            case .working, .waits: "Working"
            case .quiet, .gone: "Quiet"
            }
        }
    }

    /// Its standing as the sidebar shows it: loom's, for a session the sidebar lists; else the room's word for it.
    static func standing(of member: RoomMember, live: [String: AgentBoard.LiveSession]) -> Standing {
        guard let session = live[member.sessionId] else { return Standing(state: SessionState(member.status)) }
        return Standing(state: session.state, stoppedAt: session.endedAt?.loomDate)
    }

    /// Every session's standing as the list files it, by session id.
    static func standings(_ sessions: [RoomMember], live: [AgentBoard.LiveSession]) -> [String: Standing] {
        let loom = Dictionary(live.map { ($0.id, $0) }) { first, _ in first }
        return Dictionary(sessions.map { ($0.sessionId, standing(of: $0, live: loom)) }) { first, _ in first }
    }

    /// "5 working, 9 quiet, 1 stopped": only the groups some session is in.
    static func counts(_ standings: [String: Standing]) -> String {
        let groups = standings.values.map(\.group)
        return Self.groups.map { group in (groups.filter { $0 == group }.count, group.lowercased()) }
            .filter { $0.0 > 0 }.map { "\($0.0) \($0.1)" }.joined(separator: ", ")
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                PageHeadline(title: "\(plural(sessions.count, "session")) on this Mac",
                             lead: "Open one to read what it said and to message it.")
                let standings = Self.standings(sessions, live: live)
                ForEach(Self.groups, id: \.self) { group in
                    let members = sessions.filter { standings[$0.sessionId]?.group == group }
                    if !members.isEmpty {
                        SectionLabel(group, top: group == Self.groups[0] ? 0 : 24)
                        ForEach(members, id: \.sessionId) { member in
                            let standing = standings[member.sessionId, default: Standing(state: .working)]
                            Button { open(member.sessionId) } label: {
                                HStack(spacing: 12) {
                                    // A session never named has no colour of its own: a terminal, not two grey letters.
                                    if member.name == member.handle {
                                        AgentMark(name: member.markName, state: standing.state, minutes: 0, size: 28,
                                                  isStopped: standing.stoppedAt != nil)
                                    } else {
                                        Image(systemName: "apple.terminal").font(Glyph.session).foregroundStyle(Ink.tertiary)
                                            .frame(width: 28, height: 28)
                                    }
                                    let title = name(member)
                                    Text(title).font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(1)
                                        .layoutPriority(1)
                                    // A session named for its only item says it once.
                                    if let described = member.described {
                                        Text(described).foregroundStyle(Ink.secondary).lineLimit(1)
                                    } else if let work = work(member), member.name == member.handle || member.work.count > 1 {
                                        Text(work).foregroundStyle(Ink.secondary).lineLimit(1)
                                    }
                                    Spacer(minLength: 8)
                                    if member.unread > 0 {
                                        Text("\(member.unread) unread").font(TextStyle.detail).foregroundStyle(Ink.label).fixedSize()
                                    }
                                    if let stopped = standing.stoppedAt {
                                        let count = asks(member)
                                        if count > 0 { Text(plural(count, "ask")).font(TextStyle.detail).foregroundStyle(Ink.ask).fixedSize() }
                                        Text("Stopped \(age(stopped))").font(TextStyle.caption).foregroundStyle(Ink.tertiary).fixedSize()
                                    } else if group == Self.groups[0] {
                                        Text("now").font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                                    } else {
                                        Ago(value: member.lastSeen)
                                    }
                                }
                                .padding(.horizontal, 10)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.row())
                            .accessibilityLabel([name(member), standing.group.lowercased(), work(member),
                                                 member.unread > 0 ? "\(member.unread) unread" : nil].compactMap { $0 }.joined(separator: ", "))
                        }
                    }
                }
            }
            .pageColumn()
        }
    }
}

/// What teammates sent this person: each opened once, a secret shown once, a file saved to Downloads.
struct RoomSecrets: View {
    let model: TodayModel
    let waiting: PageData
    @State private var opened: JSON?

    var body: some View {
        PageBody(data: waiting, title: "your secrets") { list in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    PageHeadline(title: list.count == 0 ? "No secrets wait for you" : "\(plural(list.count, "secret")) for you",
                                 lead: "Each opens once: the hub deletes it as it hands it to this Mac.")
                    ForEach(list.array, id: \.["id"]) { send in
                        HStack(spacing: 12) {
                            Image(systemName: send["kind"].string == "file" ? "doc" : "lock").foregroundStyle(Ink.secondary).frame(width: 18)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(send["label"].text).font(TextStyle.rowTitle).foregroundStyle(Ink.label)
                                HStack(spacing: 4) {
                                    Text("From \(model.person(send["from"].text)), expires")
                                    Ago(value: send["expires_at"])
                                }
                                .font(TextStyle.detail).foregroundStyle(Ink.tertiary)
                            }
                            Spacer(minLength: 8)
                            ActionButton("Open") {
                                opened = await waiting.fetch(model, .secretOpen, ["id": send["id"]])
                                await waiting.load(model)
                            }
                            .buttonStyle(.secondary)
                        }
                        .padding(.horizontal, 10)
                        .frame(minHeight: 48)
                    }
                }
                .pageColumn()
            }
            .pageScroll()
        }
        .sheet(item: Binding(get: { opened.map(OpenedSend.init) }, set: { if $0 == nil { opened = nil } })) { send in
            OpenedSecret(model: model, value: send.value) { opened = nil }
        }
    }

    private struct OpenedSend: Identifiable {
        let value: JSON
        var id: String { value["id"].text }
    }
}

/// A secret just opened: shown this once, with a copy button; a file says where it went.
private struct OpenedSecret: View {
    let model: TodayModel
    let value: JSON
    let done: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(value["label"].text).font(TextStyle.title).foregroundStyle(Ink.label)
            if let saved = value["saved"].string {
                Label("Saved to \(saved)", systemImage: "arrow.down.doc").foregroundStyle(Ink.secondary)
            } else {
                HStack(spacing: 8) {
                    Text(value["value"].text).font(TextStyle.code).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    CopyButton(help: "Copy the secret") { value["value"].text }
                }
                .padding(.horizontal, 12)
                .frame(minHeight: 40)
                .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
            }
            Text("From \(model.person(value["from"].text)).\(value["saved"].isNull ? " Shown once: copy it now." : "")")
                .font(TextStyle.callout).foregroundStyle(Ink.secondary)
            HStack {
                Spacer()
                Button("Done", action: done).buttonStyle(.primary).keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: Metrics.sheet)
    }
}

/// Text sealed to each linked laptop of one teammate. The value never shows again here.
struct SecretSendSheet: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var data = PageData(.secretWaiting)
    @State private var to = ""
    @State private var label = ""
    @State private var value = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Send a secret").font(TextStyle.title).foregroundStyle(Ink.label)
                Text("Encrypted on this Mac to each of their linked laptops. Only they can open it, once.")
                    .font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Form {
                Picker("To", selection: $to) {
                    Text("Choose a teammate").tag("")
                    ForEach(model.teammates) { person in Text(person.label).tag(person.id) }
                }
                TextField("What it is", text: $label, prompt: Text("Shown to them"))
                SecureField("Secret", text: $value)
            }
            .formStyle(.columns)
            if let error = data.error {
                Label(error, systemImage: "exclamationmark.circle.fill").font(TextStyle.callout).foregroundStyle(Ink.bad)
            }
            HStack(spacing: 8) {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                ActionButton("Send Secret") {
                    data.error = nil
                    if await data.fetch(model, .secretSend, ["to": .string(to), "label": .string(label), "value": .string(value)]) != nil { dismiss() }
                }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
                .off(to.isEmpty ? "Pick who gets it" : label.trimmed.isEmpty ? "Name the secret" : value.isEmpty ? "Type the secret" : nil)
            }
        }
        .padding(20)
        .frame(width: Metrics.sheet)
        .onDisappear { value = "" }
    }
}
