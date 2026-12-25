import SwiftUI

/// The room: loom town is the place itself, where the owner, every session and every helper live and talk. Its
/// conversations sit in a dock at the side: a click on a resident opens that resident's conversation there, with the
/// reply box at its foot; the full list of conversations can be pinned beside it.
struct RoomPage: View {
    let model: TodayModel
    @State private var who = PageData(.roomWho)
    @State private var channels = PageData(.roomChannels)
    @State private var waiting = PageData(.secretWaiting)
    @State private var target: RoomTarget = .channel("all")
    /// The conversation the list shows as picked. It moves on the click itself; the conversation follows once its
    /// first page is read.
    @State private var picked: RoomTarget = .channel("all")
    @State private var follow = 0
    @State private var sendingSecret = false
    @State private var list = RoomDirectory()
    /// The session the town shows picked, so a conversation opened from the list lights its resident.
    @State private var inTown: String?
    /// Whether the conversation dock shows; remembered.
    @AppStorage(Preference.roomDockShown.rawValue) private var dockShown = true
    /// Whether the conversation list is pinned open beside the conversation; remembered.
    @AppStorage(Preference.roomListPinned.rawValue) private var listPinned = false

    var body: some View {
        PageFrame(title: "Room", subtitle: dockShown ? name(of: picked) : nil) {
            Button(dockShown ? "Hide Conversations" : conversationsLabel, systemImage: "bubble.left.and.bubble.right") {
                withMotion(Motion.panel) { dockShown.toggle() }
            }
            .buttonStyle(.secondary)
            .help(dockShown ? "Show the town alone" : "Show the conversations beside the town")
            Button("Send a Secret", systemImage: "lock") { sendingSecret = true }
                .buttonStyle(.secondary)
                .help("Send a teammate a password or key, sealed so only they can read it")
                .off(model.teammates.isEmpty ? "Link this Mac to a hub to send a teammate a secret" : nil)
        } content: {
            page
        }
    }

    private var page: some View {
        ItemHost(model: model) {
            HStack(spacing: 0) {
                RoomOffice(model: model, focus: inTown) { session in open(.session(session)) }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                if dockShown {
                    dock.transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
        }
        .sheet(isPresented: $sendingSecret) { SecretSendSheet(model: model) }
        .focusedSceneValue(\.roomSteps, steps)
        .task(id: "\(model.wantedSession ?? "")|\(who.value != nil)") {
            guard let wanted = model.wantedSession, let members = who.value?["members"].array else { return }
            model.wantedSession = nil
            let session = members.first { $0["session_id"].string == wanted || $0["handle"].string == wanted }
            if let id = session?["session_id"].string { open(.session(id)) } else { model.notice = "That session has ended" }
        }
        .keepsFresh(who, model, every: 5)
        .keepsFresh(channels, model, every: 5)
        .keepsFresh(waiting, model, every: 15)
        .onChange(of: [who.revision, channels.revision, waiting.revision, model.refreshCount], initial: true) { list = directory() }
    }

    /// The conversation dock: the pinned list, then the conversation with its reply box.
    private var dock: some View {
        HStack(spacing: 0) {
            if listPinned {
                RoomList(model: model, list: list, target: picked, follow: follow, pick: pick)
                    .listPane()
            }
            VStack(spacing: 0) {
                dockBar
                conversation
                    .id(target)
                    .transition(.pageEnter)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .frame(width: Self.dockWidth)
        }
        .background(Ink.window)
        .overlay(alignment: .leading) { Rectangle().fill(Ink.line).frame(width: 1) }
    }

    /// The dock's head: the list toggle, what the conversation is, and the close button.
    private var dockBar: some View {
        HStack(spacing: 8) {
            IconButton(listPinned ? "sidebar.left" : "list.bullet", help: listPinned ? "Hide the conversation list" : "Show every conversation") {
                withMotion(Motion.panel) { listPinned.toggle() }
            }
            .accessibilityLabel(listPinned ? "Hide Conversation List" : "Show Conversation List")
            Text(name(of: picked))
                .font(TextStyle.headline)
                .foregroundStyle(Ink.label)
                .lineLimit(1)
            Spacer(minLength: 0)
            if !listPinned, list.unread > 0 {
                Text("\(list.unread) unread").font(TextStyle.detail).foregroundStyle(Ink.tertiary).monospacedDigit()
            }
            IconButton("xmark", help: "Close the conversation; the town stays") {
                withMotion(Motion.panel) { dockShown = false }
            }
            .accessibilityLabel("Close Conversation")
        }
        .padding(.horizontal, 12)
        .frame(height: 40)
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
    }

    /// The dock's button while it is closed: what waits unread.
    private var conversationsLabel: String { list.unread > 0 ? "Conversations · \(list.unread)" : "Conversations" }

    /// Wide enough for a thread to read in full beside the town.
    private static let dockWidth: CGFloat = 440

    /// Made again only when one of its answers changes.
    private func directory() -> RoomDirectory { RoomDirectory(model: model, who: who.value, channels: channels.value, waiting: waiting.value) }

    /// A click marks the row at once; the conversation stays until the next one's first page is read (at most half a
    /// second, then the next one opens with its loading mark), so the pane is never blank. The keyboard moves at once.
    private func pick(_ next: RoomTarget) {
        guard next != picked else { return }
        picked = next
        if case .session(let id) = next { inTown = id }
        Task { @MainActor in
            if let args = RoomConversation.streamArgs(next) {
                await PageData.readAhead(model, .roomStream, args: args)
            } else {
                try? await Task.sleep(for: .milliseconds(16))
            }
            guard picked == next else { return }
            withMotion(Motion.page) { target = next }
        }
    }

    /// The keyboard and links move at once, list and conversation together.
    private func show(_ next: RoomTarget) {
        picked = next
        target = next
        follow += 1
    }

    /// A conversation opened from the town or a link: the dock shows it, and the town lights its resident.
    private func open(_ next: RoomTarget) {
        show(next)
        if case .session(let id) = next { inTown = id }
        if !dockShown { withMotion(Motion.panel) { dockShown = true } }
    }

    /// ⌥↑ and ⌥↓ step through the conversations, as in Mail and Messages: the Navigate menu's items while Room is open.
    private var steps: RoomSteps {
        let order = list.order
        let at = order.firstIndex(of: target)
        return RoomSteps {
            if let at, at > 0 { open(order[at - 1]) }
        } next: {
            if let at, at + 1 < order.count { open(order[at + 1]) } else if at == nil, let first = order.first { open(first) }
        }
    }

    @ViewBuilder
    private var conversation: some View {
        switch target {
        case .catchUp: RoomCatchUp(model: model, open: pick)
        case .question(let id): RoomQuestion(model: model, id: id)
        case .channel(let id): RoomConversation(model: model, target: target, title: name(of: target), work: list.work(of: id))
        case .person, .teammateSession: RoomConversation(model: model, target: target, title: name(of: target), work: nil)
        case .session(let id): RoomSessionChat(model: model, id: id, name: name(of: target))
        case .secrets: RoomSecrets(model: model, waiting: waiting)
        case .sessions: RoomSessions(sessions: list.sessions, live: model.liveSessions, name: list.name, work: list.work,
                                     asks: { model.askCount(from: $0.handle) }) { pick(.session($0)) }
        }
    }

    private func name(of target: RoomTarget) -> String {
        switch target {
        case .catchUp: "Catch up"
        case .question(let id): model.snapshot?.asks.first { $0.id == id }.map { "Question from \($0.fromName ?? "a session")" } ?? "Question"
        case .channel(let id):
            if let work = list.work(of: id) { model.agents.first { $0.id == work }?.short ?? work }
            else { list.channel(id)?.name ?? (id == "all" ? "Everyone" : id) }
        case .person(let id): model.person(id)
        case .session(let id): list.session(id).map(list.name) ?? "Session"
        case .teammateSession(let address): address
        case .secrets: "Secrets for you"
        case .sessions: "Sessions"
        }
    }
}

/// What the conversation shows, by id alone, so a new name or count never loses the pick.
enum RoomTarget: Hashable {
    case catchUp
    case question(String)
    case channel(String)
    case person(String)
    case session(String)
    case teammateSession(String)
    case secrets
    /// Every session of this Mac, quiet ones too.
    case sessions
}

extension TodayModel {
    /// A teammate's name, or the id where the hub gave none.
    func person(_ id: String) -> String { teammates.first { $0.id == id }?.label ?? id }
}

extension String {
    /// The first line as plain words, for a one-line preview: Markdown's marks left out.
    var plainLine: String {
        let line = trimmed.components(separatedBy: "\n").first ?? ""
        let text = (try? AttributedString(markdown: line)).map { String($0.characters) } ?? line
        return text.trimmingCharacters(in: CharacterSet(charactersIn: "#>- "))
    }
}

/// The room's conversations, read from its answers once per answer, in the order the list shows them.
struct RoomDirectory {
    var asks: [RoomAsk] = []
    var secrets = 0
    /// Everyone, to you and the repos' channels.
    var shared: [RoomChannel] = []
    /// Item threads, the latest talk first.
    var threads: [RoomChannel] = []
    /// This Mac's own sessions, without their helpers.
    var sessions: [RoomMember] = []
    var teammateSessions: [RoomMember] = []
    var people: [String] = []
    var order: [RoomTarget] = [.catchUp]
    private var channels: [String: RoomChannel] = [:]
    /// The title of the item each session is on, or last worked on, by session; none when loom has no title for it.
    private var workTitles: [String: String] = [:]
    /// What a session never named goes by: its first item's short name, else "Session in <repo>"; by session.
    private var unnamed: [String: String] = [:]

    init() {}

    @MainActor
    init(model: TodayModel, who: JSON?, channels all: JSON?, waiting: JSON?) {
        asks = model.snapshot?.asks ?? []
        secrets = waiting?.count ?? 0
        let channelList = (all?.array ?? []).map(RoomChannel.init)
        channels = Dictionary(channelList.map { ($0.id, $0) }) { first, _ in first }
        shared = channelList.filter(\.isShared)
        threads = channelList.filter { !$0.isShared }.sorted { $0.lastAt > $1.lastAt }
        sessions = (who?["members"].array ?? [])
            .filter { $0["parent"].isNull && $0["kind"].string != "builder" && !$0["handle"].text.contains("/") }
            .map(RoomMember.init)
        teammateSessions = (who?["teammates"].array ?? []).map(RoomMember.init)
        let online = Set(teammateSessions.compactMap { $0.address.components(separatedBy: "/").first })
        people = Set(model.teammates.map(\.id)).union(online).subtracting([model.me.id]).sorted()
        let titles = Dictionary(model.agents.map { ($0.id, $0.title) }) { first, _ in first }
        let live = Dictionary(model.liveSessions.compactMap { session in session.work.map { (session.name, $0.title) } }) { first, _ in first }
        workTitles = Dictionary(sessions.compactMap { member in
            if let title = live[member.handle] { return (member.sessionId, title) }
            return member.work.last.flatMap { id in titles[id] ?? channels[id]?.label }.map { (member.sessionId, $0) }
        }) { first, _ in first }
        let cards = Dictionary(model.agents.map { ($0.id, $0) }) { first, _ in first }
        unnamed = Dictionary(sessions.compactMap { member -> (String, String)? in
            guard member.name != member.handle, let first = member.work.first else { return nil }
            if let short = cards[first]?.short { return (member.sessionId, short) }
            return cards[first]?.repo.map { (member.sessionId, "Session in \($0)") }
        }) { first, _ in first }
        order = [.catchUp] + (secrets > 0 ? [.secrets] : []) + asks.map { .question($0.id) } + shared.map { .channel($0.id) }
            + (sessions.isEmpty ? [] : [.sessions]) + people.map { .person($0) }
            + teammateSessions.map { .teammateSession($0.address) } + threads.map { .channel($0.id) }
    }

    /// What waits to be read: unread messages in every channel and thread, and the questions waiting on a reply.
    var unread: Int { (shared + threads).reduce(asks.count) { $0 + $1.unread } }

    func channel(_ id: String) -> RoomChannel? { channels[id] }
    func session(_ id: String) -> RoomMember? { sessions.first { $0.sessionId == id } }

    /// The item an item thread is about.
    func work(of channel: String) -> String? {
        ["all", "owner"].contains(channel) || channel.hasPrefix("repo:") ? nil : channel
    }

    /// A session's name: its own, else its first item's short name, else "Session in <repo>".
    func name(_ member: RoomMember) -> String { unnamed[member.sessionId] ?? member.name }

    /// The item a session works on, by its title.
    func work(_ member: RoomMember) -> String? { workTitles[member.sessionId] }
}

/// The conversation list: quiet rows like the sidebar's, the picked one filled.
private struct RoomList: View {
    let model: TodayModel
    let list: RoomDirectory
    let target: RoomTarget
    /// Counts the picks made away from the list (the keyboard, a link): each brings the picked row to the middle.
    let follow: Int
    let pick: (RoomTarget) -> Void
    /// Written here when a pick lands on a hidden thread; only `ThreadRows` reads it.
    @State private var allThreads = false
    /// Whether the quiet repo channels are unfolded; remembered, closed at first.
    @AppStorage(Preference.roomChannelsOpen.rawValue) private var channelsOpen = false

    var body: some View {
        ScrollViewReader { reader in
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                RoomRow(title: "Catch up", detail: "What happened while you were away", isOn: target == .catchUp) {
                    Image(systemName: "clock.arrow.circlepath").foregroundStyle(Ink.secondary)
                } action: { pick(.catchUp) }
                .id(RoomTarget.catchUp)
                if list.secrets > 0 {
                    RoomRow(title: "Secrets for you", count: list.secrets, isOn: target == .secrets) {
                        Image(systemName: "lock").foregroundStyle(Ink.secondary)
                    } action: { pick(.secrets) }
                }
                if !list.asks.isEmpty {
                    label("Needs a reply")
                    ForEach(list.asks) { ask in
                        RoomRow(title: ask.fromName ?? "A session", detail: ask.short ?? ask.text.plainLine, isOn: target == .question(ask.id), isLoud: true) {
                            Circle().fill(Ink.ask).frame(width: 7, height: 7)
                        } action: { pick(.question(ask.id)) }
                        .id(RoomTarget.question(ask.id))
                    }
                }
                label("Channels")
                // Everyone, to you and what has unread stay in view; the quiet repo channels fold away.
                let split = channelsInView
                let folded = split.folded
                ForEach(split.inView) { channelRow($0) }
                if !folded.isEmpty {
                    Button {
                        withMotion(channelsOpen ? Motion.shut : Motion.fold) { channelsOpen.toggle() }
                    } label: {
                        HStack(spacing: 4) {
                            Text(channelsOpen ? "Fewer Channels" : "\(plural(folded.count, "more channel"))")
                            Image(systemName: "chevron.right").font(Glyph.fold).rotationEffect(.degrees(channelsOpen ? 90 : 0))
                        }
                    }
                    .buttonStyle(.quietLink)
                    .font(TextStyle.label)
                    .padding(.leading, 36)
                    .padding(.vertical, 6)
                    .accessibilityValue(channelsOpen ? "open" : "folded")
                    if channelsOpen { ForEach(folded) { channelRow($0) } }
                }
                if !list.threads.isEmpty {
                    label("Item threads")
                    ThreadRows(threads: list.threads, target: target, showsAll: $allThreads, pick: pick)
                }
                if !list.sessions.isEmpty {
                    label("This Mac")
                    RoomRow(title: "Sessions", detail: sessionCounts, isOn: target == .sessions || isSession(target)) {
                        Image(systemName: "terminal").foregroundStyle(Ink.secondary)
                    } action: { pick(.sessions) }
                    .id(RoomTarget.sessions)
                }
                if !list.people.isEmpty {
                    label("People")
                    ForEach(list.people, id: \.self) { person in
                        let sessions = list.teammateSessions.filter { $0.address.hasPrefix(person + "/") }
                        RoomRow(title: model.person(person), detail: sessions.isEmpty ? "Away" : "\(plural(sessions.count, "session")) working",
                                isOn: target == .person(person)) {
                            Avatar(name: model.person(person), size: 18)
                        } action: { pick(.person(person)) }
                        .id(RoomTarget.person(person))
                    }
                }
                if !list.teammateSessions.isEmpty {
                    label("Teammates’ sessions")
                    ForEach(list.teammateSessions, id: \.address) { session in
                        let address = session.address
                        let parts = address.components(separatedBy: "/")
                        RoomRow(title: parts.dropFirst().joined(separator: "/"), detail: model.person(parts[0]),
                                isOn: target == .teammateSession(address)) {
                            HealthDot(SessionState(session.status))
                        } action: { pick(.teammateSession(address)) }
                        .id(RoomTarget.teammateSession(address))
                    }
                }
            }
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 20)
        }
        .scrollIndicators(.never)
        .onChange(of: follow, initial: true) {
            if case .channel(let id) = target, let at = list.threads.firstIndex(where: { $0.id == id }), at >= 5 { allThreads = true }
            reader.scrollTo(target, anchor: .center)
        }
        }
    }

    /// The channels shown at once, and those under the fold: a repo channel with nothing unread folds unless picked.
    private var channelsInView: (inView: [RoomChannel], folded: [RoomChannel]) {
        let quiet = { (c: RoomChannel) in c.kind == "repo" && c.unread == 0 && target != .channel(c.id) }
        return (list.shared.filter { !quiet($0) }, list.shared.filter(quiet))
    }

    private func channelRow(_ channel: RoomChannel) -> some View {
        RoomRow(title: channel.name, count: channel.unread, isOn: target == .channel(channel.id)) {
            Image(systemName: symbol(channel.kind)).foregroundStyle(Ink.secondary)
        } action: { pick(.channel(channel.id)) }
        .id(RoomTarget.channel(channel.id))
    }

    /// The sessions by group, as the list it opens files them.
    private var sessionCounts: String { RoomSessions.counts(RoomSessions.standings(list.sessions, live: model.liveSessions)) }

    private func isSession(_ target: RoomTarget) -> Bool {
        if case .session = target { return true }
        return false
    }

    private func label(_ text: String) -> some View {
        SectionLabel(text, top: 18)
    }

    private func symbol(_ kind: String?) -> String {
        switch kind {
        case "all": "person.2"
        case "owner": "tray"
        default: "folder"
        }
    }
}

/// The item threads: the first five, or all of them once asked for. Each is a row of the list itself, and only this
/// view reads `showsAll`. The rest come a batch a frame: building all of them in one frame takes 22 to 26 ms.
private struct ThreadRows: View {
    let threads: [RoomChannel]
    let target: RoomTarget
    @Binding var showsAll: Bool
    let pick: (RoomTarget) -> Void
    /// How many rows are built: it follows `showsAll` a batch a frame.
    @State private var drawn = Self.first
    private static let first = 5
    private static let batch = 5

    var body: some View {
        ForEach(threads.prefix(built)) { channel in
            let id = channel.id
            RoomRow(title: channel.label, detail: id, count: channel.unread, isOn: target == .channel(id)) {
                Image(systemName: "number").foregroundStyle(Ink.tertiary)
            } action: { pick(.channel(id)) }
            .id(RoomTarget.channel(id))
        }
        if threads.count > Self.first {
            Button(showsAll ? "Show Fewer" : "Show All \(threads.count)") {
                withMotion(Motion.fold) { showsAll.toggle() }
            }
            .buttonStyle(.quietLink)
            .font(TextStyle.label)
            .padding(.leading, 36)
            .padding(.vertical, 6)
            .task(id: showsAll) { await follow() }
        }
    }

    /// The rows built now: a picked thread past them is built at once, with those before it, so the list can scroll
    /// to it.
    private var built: Int {
        max(drawn, (threads.firstIndex { target == .channel($0.id) } ?? -1) + 1)
    }

    private func follow() async {
        let goal = showsAll ? threads.count : Self.first
        while drawn != goal, !Task.isCancelled {
            withMotion(Motion.fold) { drawn = drawn > goal ? goal : min(goal, drawn + Self.batch) }
            try? await Task.sleep(for: .milliseconds(16))
        }
    }
}

/// One conversation in the list: a mark, its name, an optional second line and what is unread.
private struct RoomRow<Mark: View>: View {
    let title: String
    var detail: String?
    var count = 0
    let isOn: Bool
    var isLoud = false
    @ViewBuilder var mark: () -> Mark
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                mark()
                    .font(TextStyle.body)
                    .frame(width: 18)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title)
                        .font(count > 0 || isLoud ? TextStyle.headline : TextStyle.body)
                        .foregroundStyle(Ink.label)
                        .lineLimit(1)
                    if let detail, !detail.isEmpty {
                        Text(detail).font(TextStyle.detail).foregroundStyle(Ink.tertiary).lineLimit(1)
                    }
                }
                if count > 0 {
                    Text("\(count)")
                        .font(TextStyle.eyebrow)
                        .monospacedDigit()
                        .foregroundStyle(Ink.label)
                        .contentTransition(.numericText())
                }
            }
            .padding(.horizontal, 8)
            .frame(minHeight: detail?.isEmpty == false ? 42 : 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isOn))
        .help([title, detail].compactMap { $0 }.joined(separator: "\n"))
        .accessibilityLabel([title, detail, count > 0 ? "\(count) unread" : nil].compactMap { $0 }.joined(separator: ", "))
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}
