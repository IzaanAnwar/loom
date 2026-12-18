// Adapted from loom's web board room (routes/room, routes/team); layout after OpenBoard's chat panes (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The room as a chat app: the conversations on the left (a catch-up, questions waiting on a reply, channels, this
/// Mac's sessions, teammates and item threads), the one picked on the right, its message box at the foot.
struct RoomPage: View {
    let model: TodayModel
    @State private var who = PageData("room.who")
    @State private var channels = PageData("room.channels")
    @State private var waiting = PageData("secret.waiting")
    @State private var target: RoomTarget = .channel("all")
    @State private var sendingSecret = false

    var body: some View {
        PageFrame(title: "Room", subtitle: name(of: target)) {
            IconButton("lock", help: "Send a teammate a secret") { sendingSecret = true }
                .off(model.teammates.isEmpty ? "Link this Mac to a hub to send a teammate a secret" : nil)
        } content: {
            page
        }
    }

    private var page: some View {
        ItemHost(model: model) {
            HStack(spacing: 0) {
                RoomList(model: model, list: list, target: target, pick: pick)
                    .frame(width: 264)
                    .overlay(alignment: .trailing) { Rectangle().fill(Ink.line).frame(width: 1) }
                conversation
                    .id(target)
                    .transition(.pageEnter)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .sheet(isPresented: $sendingSecret) { SecretSendSheet(model: model) }
        .background { stepKeys }
        .task(id: "\(model.wantedSession ?? "")|\(who.value != nil)") {
            guard let wanted = model.wantedSession, let members = who.value?["members"].array else { return }
            model.wantedSession = nil
            let session = members.first { $0["session_id"].string == wanted || $0["handle"].string == wanted }
            if let id = session?["session_id"].string { target = .session(id) } else { model.notice = "That session has ended" }
        }
        .keepsFresh(who, model, every: 5)
        .keepsFresh(channels, model, every: 5)
        .keepsFresh(waiting, model, every: 15)
    }

    private var list: RoomDirectory { RoomDirectory(model: model, who: who.value, channels: channels.value, waiting: waiting.value) }

    /// A click moves with the page's rise; the keyboard moves at once.
    private func pick(_ next: RoomTarget) {
        guard next != target else { return }
        withMotion(Motion.page) { target = next }
    }

    /// ⌥↑ and ⌥↓ step through the conversations, as in Mail and Messages.
    private var stepKeys: some View {
        let order = list.order
        let at = order.firstIndex(of: target)
        return HStack {
            Button("Previous Conversation") { if let at, at > 0 { target = order[at - 1] } }
                .keyboardShortcut(.upArrow, modifiers: .option)
            Button("Next Conversation") { if let at, at + 1 < order.count { target = order[at + 1] } else if at == nil, let first = order.first { target = first } }
                .keyboardShortcut(.downArrow, modifiers: .option)
        }
        .frame(width: 0, height: 0)
        .opacity(0)
        .accessibilityHidden(true)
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
        }
    }

    private func name(of target: RoomTarget) -> String {
        switch target {
        case .catchUp: "Catch up"
        case .question(let id): model.snapshot?.asks.first { $0.id == id }.map { "Question from \($0.fromName ?? "a session")" } ?? "Question"
        case .channel(let id):
            if let work = list.work(of: id) { model.agents.first { $0.id == work }?.short ?? work }
            else { list.channel(id)?.channelName ?? (id == "all" ? "Everyone" : id) }
        case .person(let id): model.person(id)
        case .session(let id): list.session(id)?["handle"].string ?? "Session"
        case .teammateSession(let address): address
        case .secrets: "Secrets for you"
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
}

extension TodayModel {
    /// A teammate's name, or the id where the hub gave none.
    func person(_ id: String) -> String { teammates.first { $0.id == id }?.label ?? id }
}

extension JSON {
    /// A channel as people call it.
    var channelName: String {
        switch self["kind"].string {
        case "all": "Everyone"
        case "owner": "To you"
        default: self["label"].text
        }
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

/// The room's conversations, read from its answers, in the order the list shows them.
@MainActor
struct RoomDirectory {
    let model: TodayModel
    let who: JSON?
    let channels: JSON?
    let waiting: JSON?

    var asks: [RoomAsk] { model.snapshot?.asks ?? [] }
    var secrets: Int { waiting?.count ?? 0 }
    var shared: [JSON] { (channels?.array ?? []).filter { ["all", "owner", "repo"].contains($0["kind"].string) } }
    /// Item threads, the latest talk first.
    var threads: [JSON] {
        (channels?.array ?? []).filter { !["all", "owner", "repo"].contains($0["kind"].string) }
            .sorted { ($0["last_at"].string ?? "") > ($1["last_at"].string ?? "") }
    }
    /// This Mac's own sessions, without their helpers.
    var sessions: [JSON] {
        (who?["members"].array ?? []).filter { $0["parent"].isNull && $0["kind"].string != "builder" && !$0["handle"].text.contains("/") }
    }
    var teammateSessions: [JSON] { who?["teammates"].array ?? [] }
    var people: [String] {
        let online = Set(teammateSessions.compactMap { $0["address"].string?.components(separatedBy: "/").first })
        return Set(model.teammates.map(\.id)).union(online).subtracting([model.me.id]).sorted()
    }

    func channel(_ id: String) -> JSON? { channels?.array.first { $0["id"].string == id } }
    func session(_ id: String) -> JSON? { sessions.first { $0["session_id"].string == id } }

    /// The item an item thread is about.
    func work(of channel: String) -> String? {
        ["all", "owner"].contains(channel) || channel.hasPrefix("repo:") ? nil : channel
    }

    /// The item a session works on, by its title.
    func work(_ member: JSON) -> String? {
        guard let id = member["work"].array.last?.string else { return nil }
        return model.agents.first { $0.id == id }?.title ?? channel(id)?["label"].string ?? id
    }

    var order: [RoomTarget] {
        [.catchUp] + (secrets > 0 ? [.secrets] : []) + asks.map { .question($0.id) } + shared.map { .channel($0["id"].text) }
            + sessions.map { .session($0["session_id"].text) } + people.map { .person($0) }
            + teammateSessions.map { .teammateSession($0["address"].text) } + threads.map { .channel($0["id"].text) }
    }
}

/// The conversation list: quiet rows like the sidebar's, the picked one filled.
private struct RoomList: View {
    let model: TodayModel
    let list: RoomDirectory
    let target: RoomTarget
    let pick: (RoomTarget) -> Void
    @State private var allThreads = false
    @State private var quietOpen = false

    var body: some View {
        ScrollViewReader { reader in
        ScrollView {
            VStack(alignment: .leading, spacing: 1) {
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
                ForEach(list.shared, id: \.["id"]) { channel in
                    let id = channel["id"].text
                    RoomRow(title: channel.channelName, count: channel["unread"].int ?? 0, isOn: target == .channel(id)) {
                        Image(systemName: symbol(channel["kind"].string)).foregroundStyle(Ink.secondary)
                    } action: { pick(.channel(id)) }
                    .id(RoomTarget.channel(id))
                }
                if !list.threads.isEmpty {
                    label("Item threads")
                    let shown = allThreads ? list.threads : Array(list.threads.prefix(5))
                    ForEach(shown, id: \.["id"]) { channel in
                        let id = channel["id"].text
                        RoomRow(title: channel["label"].text, detail: id, count: channel["unread"].int ?? 0, isOn: target == .channel(id)) {
                            Image(systemName: "number").foregroundStyle(Ink.tertiary)
                        } action: { pick(.channel(id)) }
                        .id(RoomTarget.channel(id))
                    }
                    if list.threads.count > 5 {
                        Button(allThreads ? "Show fewer" : "Show all \(list.threads.count)") {
                            withMotion(Motion.fold) { allThreads.toggle() }
                        }
                        .buttonStyle(.quietLink)
                        .font(.system(size: 12, weight: .medium))
                        .padding(.leading, 36)
                        .padding(.vertical, 6)
                    }
                }
                let awake = list.sessions.filter { $0["status"].string != "quiet" }
                if !awake.isEmpty {
                    label("Sessions")
                    ForEach(awake, id: \.["session_id"]) { member in sessionRow(member) }
                }
                if !list.people.isEmpty {
                    label("People")
                    ForEach(list.people, id: \.self) { person in
                        let sessions = list.teammateSessions.filter { $0["address"].string?.hasPrefix(person + "/") == true }
                        RoomRow(title: model.person(person), detail: sessions.isEmpty ? "Away" : "\(plural(sessions.count, "session")) working",
                                isOn: target == .person(person)) {
                            Avatar(name: model.person(person), size: 18)
                        } action: { pick(.person(person)) }
                        .id(RoomTarget.person(person))
                    }
                }
                if !list.teammateSessions.isEmpty {
                    label("Teammates’ sessions")
                    ForEach(list.teammateSessions, id: \.["address"]) { session in
                        let address = session["address"].text
                        let parts = address.components(separatedBy: "/")
                        RoomRow(title: parts.dropFirst().joined(separator: "/"), detail: model.person(parts[0]),
                                isOn: target == .teammateSession(address)) {
                            SessionMark(status: session["status"].string)
                        } action: { pick(.teammateSession(address)) }
                        .id(RoomTarget.teammateSession(address))
                    }
                }
                let quiet = list.sessions.filter { $0["status"].string == "quiet" }
                if !quiet.isEmpty {
                    fold("Quiet sessions", count: quiet.count, isOpen: $quietOpen) {
                        ForEach(quiet, id: \.["session_id"]) { member in sessionRow(member) }
                    }
                }
            }
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 20)
        }
        .scrollIndicators(.never)
        .onChange(of: target, initial: true) { _, picked in
            if case .channel(let id) = picked, let at = list.threads.firstIndex(where: { $0["id"].string == id }), at >= 5 { allThreads = true }
            reader.scrollTo(picked)
        }
        }
    }

    private func sessionRow(_ member: JSON) -> some View {
        let id = member["session_id"].text
        return RoomRow(title: member["handle"].text, detail: list.work(member) ?? state(member["status"].string),
                       count: member["unread"].int ?? 0, isOn: target == .session(id)) {
            SessionMark(status: member["status"].string)
        } action: { pick(.session(id)) }
        .id(RoomTarget.session(id))
    }

    /// A group that folds: its head, then its rows revealed from the top.
    private func fold<Rows: View>(_ title: String, count: Int, isOpen: Binding<Bool>, @ViewBuilder rows: () -> Rows) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            FoldHead(title: title, count: count, isOpen: isOpen.wrappedValue) {
                withMotion(Motion.fold) { isOpen.wrappedValue.toggle() }
            }
            .padding(.top, 14)
            VStack(alignment: .leading, spacing: 1) {
                if isOpen.wrappedValue { rows().transition(.opacity) }
            }
            .clipped()
        }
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

    private func state(_ status: String?) -> String {
        switch status {
        case "busy", "working", "running": "Working"
        case "idle": "Idle"
        default: "Quiet"
        }
    }
}

/// A session's state at a glance: a turning ring while it works, a grey dot while idle, an empty ring once quiet.
struct SessionMark: View {
    let status: String?

    var body: some View {
        switch status {
        case "busy", "working", "running": Spinner(size: 11, color: Ink.secondary)
        case "waits": HealthDot(.waits)
        case "idle": HealthDot(.quiet)
        default: HealthDot(.off)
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
                    .font(.system(size: 13))
                    .frame(width: 18)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title)
                        .font(.system(size: 13, weight: count > 0 || isLoud ? .semibold : .regular))
                        .foregroundStyle(Ink.label)
                        .fadesOut()
                    if let detail, !detail.isEmpty {
                        Text(detail).font(.system(size: 11.5)).foregroundStyle(Ink.tertiary).fadesOut()
                    }
                }
                if count > 0 {
                    Text("\(count)")
                        .font(.system(size: 11, weight: .semibold))
                        .monospacedDigit()
                        .foregroundStyle(Ink.label)
                        .contentTransition(.numericText())
                }
            }
            .padding(.horizontal, 8)
            .frame(minHeight: detail?.isEmpty == false ? 42 : 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isOn, scale: 0.985))
        .help([title, detail].compactMap { $0 }.joined(separator: "\n"))
        .accessibilityLabel([title, detail, count > 0 ? "\(count) unread" : nil].compactMap { $0 }.joined(separator: ", "))
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}
