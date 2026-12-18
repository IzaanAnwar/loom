import SwiftUI

/// One agent: what it is on, what waits on you from it, its items, and what you said to each other, with a field to
/// message it.
struct AgentPage: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData
    @State private var draft = ""

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData("session.get", args: ["id": .string(id)]))
    }

    private var session: AgentBoard.LiveSession? { model.liveSessions.first { $0.id == id } }

    var body: some View {
        PageFrame(title: session?.name ?? "Agent", subtitle: session.map(state)) { page }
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
                    AgentComposer(name: session.name, draft: $draft) {
                        await data.act(model, "session.message", ["id": .string(id), "text": .string(draft.trimmed)], done: "Sent to \(session.name)")
                    }
                }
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
        let asks = model.snapshot.map(Need.all)?.filter { $0.from == session.name } ?? []
        let items = model.agents.filter { $0.health?.session == session.name || $0.id == session.work?.id }.map(BoardItem.init)
        VStack(alignment: .leading, spacing: 0) {
            PageHeadline(title: session.line, lead: detail(session))
            if !asks.isEmpty {
                SectionLabel("Waits on you", top: 0)
                NeedList(model: model, needs: asks)
            }
            if !items.isEmpty {
                ItemSection(model: model, title: "Its work", items: items, none: "")
            }
            let messages = (data.value?["messages"].array ?? []).filter { isBetween($0, session) }
            if !messages.isEmpty {
                SectionLabel("Messages")
                ForEach(messages.suffix(20), id: \.self) { message in RoomBubble(post: message, me: model.me) }
            }
        }
    }

    private func state(_ session: AgentBoard.LiveSession) -> String {
        switch session.state {
        case "waits": "Waits on you"
        case "working": "Working"
        default: "Quiet for \(span(minutes: session.minutes))"
        }
    }

    /// Only what this agent said and what was said to it; the room's broadcasts stay in Room.
    private func isBetween(_ message: JSON, _ session: AgentBoard.LiveSession) -> Bool {
        let names = [session.id, session.name]
        return names.contains(message["from_session"].string ?? "") || message["from_name"].string == session.name
            || names.contains(message["to"].string ?? "")
    }

    /// One line under what it is on: the full title of its item when that says more, without the name the headline
    /// already gives; else what it is doing.
    private func detail(_ session: AgentBoard.LiveSession) -> String {
        if let work = session.work, work.title != session.line {
            for name in [session.line, work.short] where work.title.hasPrefix(name + ":") {
                let rest = String(work.title.dropFirst(name.count + 1)).trimmed
                return rest.prefix(1).uppercased() + rest.dropFirst()
            }
            return work.title
        }
        if session.askID != nil { return "It waits on your answer." }
        if session.work == nil { return "It hasn’t told loom which item it is on." }
        return session.state == "working" ? "Working on it now." : "It has been quiet for \(span(minutes: session.minutes))."
    }
}

/// The message field floating at the foot of an agent's page, over a fade of the page: Return sends, and a message that
/// fails stays in the field.
private struct AgentComposer: View {
    let name: String
    @Binding var draft: String
    let send: () async -> Bool
    @State private var isSending = false
    @FocusState private var isFocused: Bool

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        HStack(alignment: .bottom, spacing: 8) {
            TextField("Message \(name)", text: $draft, axis: .vertical)
                .textFieldStyle(.plain)
                .font(TextStyle.body)
                .lineLimit(1...6)
                .focused($isFocused)
                .onSubmit(submit)
                .padding(.vertical, 6)
                .help("\(name) reads it after its next step, usually within a minute.")
            SendButton(help: "Send to \(name) (↩)", isEnabled: !draft.trimmed.isEmpty, size: 30, isSending: isSending, action: submit)
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .padding(.vertical, 8)
        .background(shape.fill(Ink.card).shadow(color: .black.opacity(0.1), radius: 8, y: 4))
        .overlay(shape.strokeBorder(isFocused ? Ink.strongLine : Ink.line))
        .frame(maxWidth: 740)
        .padding(.horizontal, 22)
        .padding(.top, 16)
        .padding(.bottom, 18)
        .frame(maxWidth: .infinity)
        .background(Ink.window)
        .motion(Motion.hover, value: isFocused)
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
