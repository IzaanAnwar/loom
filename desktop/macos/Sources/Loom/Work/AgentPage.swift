import SwiftUI

/// One agent: what it is on, what waits on you from it, its items, and what you said to each other, with a field to
/// message it.
struct AgentPage: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData
    @State private var draft = ""
    /// The last messages between the owner and this agent, made once per answer from loom.
    @State private var messages: [RoomPost] = []

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData("session.get", args: Self.args(id), answered: model))
    }

    /// The page's question to loom, which the sidebar also asks ahead while the pointer rests on an agent, so the page
    /// draws whole in the click's frame.
    static func args(_ id: String) -> JSON { ["id": .string(id)] }

    private var session: AgentBoard.LiveSession? { model.liveSessions.first { $0.id == id } }

    var body: some View {
        // A live agent's page says its name once, over its headline; the bar names only a page that has no agent head.
        PageFrame(title: session == nil ? data.value?["session"]["name"].string ?? "Agent" : "") { page }
            .onChange(of: data.revision, initial: true) {
                guard let session else { return messages = [] }
                messages = (data.value?["messages"].array ?? []).filter { isBetween($0, session) }.suffix(20).map(RoomPost.init)
            }
    }

    private var page: some View {
        Group {
            if let session {
                ScrollView {
                    content(session).pageColumn()
                }
                .pageScroll()
                // The page fades out over its last 24 pt above the message field.
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: 24)
                    }
                }
                // An inset, not an overlay: the scroll view would sit above an overlay and take its clicks.
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    Composer(placeholder: "Message \(session.name)", draft: $draft,
                             hint: session.endedAt == nil ? "\(session.name) reads it after its next step, usually within a minute."
                                                          : "\(session.name) has stopped: it reads this when it starts again.") {
                        await data.act(model, "session.message", ["id": .string(id), "text": .string(draft.trimmed)], done: "Sent to \(session.name)")
                    } extra: {
                        EmptyView()
                    }
                    .background(Ink.window)
                }
            } else if let stopped = data.value?["session"], stopped["name"].string != nil {
                ScrollView { stoppedContent(stopped).pageColumn() }.pageScroll()
            } else {
                EmptyState(symbol: "person", title: "This agent has stopped",
                           detail: "It is no longer running and nothing of it waits on you.") {
                    Button("Open Today") { model.page = .today }.buttonStyle(.secondary)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        // An item named in a message opens in the panel beside the page.
        .environment(\.openItem) { id in model.select(.agent(id)) }
        .keepsFresh(data, model, every: 4, key: id)
    }

    @ViewBuilder
    private func content(_ session: AgentBoard.LiveSession) -> some View {
        let asks = model.snapshot.map(Need.all)?.filter { $0.isFrom(session.name) } ?? []
        let items = model.agentItems.filter { $0.health?.session == session.name || $0.id == session.work?.id }
        VStack(alignment: .leading, spacing: 0) {
            let stopped = session.endedAt?.loomDate
            AgentByline(session: session, words: stopped.map { "stopped \(ago($0))" } ?? session.state.phrase(minutes: session.minutes))
            PageHeadline(title: session.work?.title ?? session.line,
                         lead: [items.isEmpty ? nil : plural(items.count, "item"), asks.isEmpty ? nil : "\(plural(asks.count, "ask")) for you"]
                             .compactMap { $0 }.joined(separator: " · ").nilIfEmpty)
            if !asks.isEmpty {
                SectionLabel("Waits on you", top: 0)
                NeedList(model: model, needs: asks, asker: session.name)
            }
            if !items.isEmpty {
                ItemSection(model: model, title: stopped == nil ? "Working on" : "Was working on", items: items, none: "", showsAgent: false)
            }
            if !messages.isEmpty {
                // Read after the click when nothing was read ahead: it comes in below the rest and moves nothing.
                VStack(alignment: .leading, spacing: 0) {
                    SectionLabel("Messages")
                    ForEach(messages) { message in RoomBubble(post: message, me: model.me) }
                }
                .transition(.opacity.animation(Motion.swap))
            }
        }
    }

    /// A stopped agent from its own record: who it was, when it was last heard, and what it last said.
    @ViewBuilder
    private func stoppedContent(_ record: JSON) -> some View {
        let name = record["name"].text
        let said = (data.value?["messages"].array ?? []).filter { $0["from_name"].string == name || $0["from_session"].string == id }
        VStack(alignment: .leading, spacing: 0) {
            let ended = record["ended_at"].date ?? record["last_seen_at"].date
            let why = record["end_reason"].string.map { " (\($0.words))" } ?? ""
            AgentHeadline(name: name, state: .gone, minutes: 0,
                          words: ended.map { "\(name) stopped \(ago($0))\(why)." } ?? "\(name) has stopped.")
            if let last = said.last {
                SectionLabel("Its last message", top: 0)
                RoomBubble(post: RoomPost(last), me: model.me)
            }
        }
    }

    /// Only what this agent said and what was said to it; the room's broadcasts stay in Room.
    private func isBetween(_ message: JSON, _ session: AgentBoard.LiveSession) -> Bool {
        let names = [session.id, session.name]
        return names.contains(message["from_session"].string ?? "") || message["from_name"].string == session.name
            || names.contains(message["to"].string ?? "")
    }
}

/// Over a live agent's headline: its small mark, its name and how it is doing, "Kaze · working".
private struct AgentByline: View {
    let session: AgentBoard.LiveSession
    let words: String

    var body: some View {
        HStack(spacing: 7) {
            AgentMark(name: session.name, state: session.state, minutes: session.minutes, size: 18, turns: true)
                .opacity(session.endedAt == nil ? 1 : 0.5)
            Text("\(Text(session.name).foregroundStyle(Ink.label)) · \(words)").font(TextStyle.callout).foregroundStyle(Ink.secondary)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(session.name), \(words)")
        .accessibilityAddTraits(.isHeader)
        .padding(.bottom, 8)
    }
}

/// An agent's name over its page with its avatar, and how it is doing in words.
private struct AgentHeadline: View {
    let name: String
    let state: SessionState
    let minutes: Int
    let words: String

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            AgentMark(name: name, state: state, minutes: minutes, size: 32, turns: true)
            VStack(alignment: .leading, spacing: 2) {
                Text(name).displayStyle().foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
                Text(words).foregroundStyle(Ink.secondary)
            }
        }
        .padding(.bottom, 22)
    }
}
