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
        Group {
            if let session {
                VStack(spacing: 0) {
                    ScrollView {
                        content(session)
                            .padding(.horizontal, 20)
                            .padding(.vertical, 22)
                            .frame(maxWidth: 760, alignment: .leading)
                            .frame(maxWidth: .infinity)
                    }
                    Composer(placeholder: "Message \(session.name)", draft: $draft,
                             hint: "\(session.name) reads it after its next step, usually within a minute.") {
                        await data.act(model, "session.message", ["id": .string(id), "text": .string(draft.trimmed)], done: "Sent to \(session.name)")
                    } extra: {
                        EmptyView()
                    }
                    .frame(maxWidth: 780)
                }
                .navigationTitle(session.name)
                .navigationSubtitle(state(session))
            } else {
                ContentUnavailableView("This agent has stopped", systemImage: "person",
                                       description: Text("It is no longer running and nothing of it waits on you."))
                    .navigationTitle("Agent")
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .keepsFresh(data, model, every: 4, key: id)
    }

    @ViewBuilder
    private func content(_ session: AgentBoard.LiveSession) -> some View {
        let asks = model.snapshot.map(Need.all)?.filter { $0.from == session.name } ?? []
        let items = model.agentItems.filter { $0.health?.session == session.name || $0.id == session.work?.id }
        VStack(alignment: .leading, spacing: 0) {
            Text(session.line).font(.system(size: 22, weight: .semibold)).tracking(-0.33).foregroundStyle(Ink.label)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.bottom, 3)
            Text(detail(session)).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true).padding(.bottom, 22)
            if !asks.isEmpty {
                Text("Waits on you").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.tertiary)
                    .padding(.horizontal, 10).padding(.bottom, 6)
                NeedList(model: model, needs: asks)
            }
            if !items.isEmpty {
                ItemSection(model: model, title: "Its work", items: items, none: "")
            }
            let messages = data.value?["messages"].array ?? []
            if !messages.isEmpty {
                Text("Messages").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.tertiary)
                    .padding(.horizontal, 10).padding(.top, 24).padding(.bottom, 6)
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

    /// One line under what it is on: the full title of its item when that says more, else what it is doing.
    private func detail(_ session: AgentBoard.LiveSession) -> String {
        if let work = session.work, work.title != session.line { return work.title }
        if session.askID != nil { return "It waits on your answer." }
        if session.work == nil { return "It hasn’t told loom which item it is on." }
        return session.state == "working" ? "Working on it now." : "It has been quiet for \(span(minutes: session.minutes))."
    }
}
