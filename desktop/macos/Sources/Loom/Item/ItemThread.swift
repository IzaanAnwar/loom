import SwiftUI

/// The item's room thread: who is on it, the messages with read receipts, agent status notes folded, and a
/// composer that reaches the sessions working on the item (`work:<ID>`), never the whole room.
struct ItemThread: View {
    let model: TodayModel
    let item: BoardItem
    let card: SharedCard?
    @State private var thread: JSON?
    /// Why the thread could not be read, shown in its place.
    @State private var readError: String?
    @State private var showsNotes = false
    @State private var draft = ""

    private var messages: [JSON] { thread?["messages"].array ?? [] }

    /// Status notes from sessions: muted unless shown.
    private func isNote(_ message: JSON) -> Bool {
        !message["from_session"].isNull && ["fyi", "ack"].contains(message["kind"].string ?? "fyi") && message["via"].string != "board"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let card {
                comments(card)
            } else {
                let notes = messages.filter(isNote)
                let people = Array(Set(messages.compactMap { $0["from_name"].string ?? $0["from_actor"].string })).sorted()
                if !people.isEmpty {
                    Text(people.joined(separator: ", ")).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(2)
                }
                if let readError {
                    InlineError(reason: "loom can’t read this thread: \(readError)") { await load() }
                } else if waitsForCard {
                    Text("The shared card is still loading.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                } else if messages.isEmpty {
                    Text("No messages about this item yet. A message here reaches the sessions working on it.")
                        .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                }
                ForEach(messages.filter { showsNotes || !isNote($0) }.map(RoomPost.init)) { message in
                    RoomBubble(post: message, me: model.me)
                }
                if !notes.isEmpty {
                    Button(showsNotes ? "Hide \(plural(notes.count, "status note"))" : "\(plural(notes.count, "status note")) from sessions hidden · Show") {
                        showsNotes.toggle()
                    }
                    .buttonStyle(.link)
                }
            }
            composer
        }
        .task(id: "\(item.id)|\(model.refreshCount)") { await load() }
    }

    private func comments(_ card: SharedCard) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if (card.comments ?? []).isEmpty {
                Text("No comments yet. Everyone on the shared board sees them.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
            ForEach(card.comments ?? []) { comment in
                RoomBubble(post: RoomPost(comment: comment, me: model.me.id), me: model.me)
            }
        }
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .bottom, spacing: 8) {
                TextField(card == nil ? "Message the thread" : "Comment", text: $draft, axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...6)
                    .onSubmit(send)
                    .accessibilityLabel(card == nil ? "Message the thread" : "Comment")
                SendButton(help: "Send (↩)", isEnabled: !draft.trimmed.isEmpty && !waitsForCard, action: send)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(Ink.card))
            .overlay(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).strokeBorder(Ink.strongLine))
            Text(caption)
                .font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                .lineLimit(3)
        }
        .padding(.top, 4)
    }

    /// A teammate's shared item whose card has not loaded: its comments have nowhere to go yet, and the room is not
    /// where the owner meant them.
    private var waitsForCard: Bool { card == nil && ItemReach.isShared(item.id) }

    private var caption: String {
        if card != nil { return "Everyone on the shared board sees it." }
        if waitsForCard { return "Comments go to the shared card once it loads." }
        if readError != nil { return "Who it reaches shows once loom can read the thread." }
        return ItemReach.caption(thread?["reaches"])
    }

    private func send() {
        let text = draft.trimmed
        guard !text.isEmpty, !waitsForCard else { return }
        Task {
            if let card {
                if await model.comment(on: card.id, text: text) { draft = "" }
            } else if await model.act("room.post", ["text": .string(text), "to": .string(ItemReach.address(item.id)), "work": .string(item.id)], done: "Sent to the thread") {
                draft = ""
                await load()
            }
        }
    }

    private func load() async {
        guard card == nil, !waitsForCard, let client = model.client else { return }
        do {
            thread = try await client.call("room.thread", arguments: ["id": JSON.string(item.id)])
            readError = nil
        } catch {
            readError = error.localizedDescription
        }
    }
}

/// Who a message on an item reaches: its address (`work:<ID>`, the sessions working on it, never the whole room) and
/// the caption that names them, from `room.thread`'s `reaches`, which loom works out from its own facts.
enum ItemReach {
    /// A teammate's item on the shared board: no session on this laptop works on it.
    static func isShared(_ work: String) -> Bool { work.hasPrefix("shared:") }

    /// The address a message on `work` goes to; a teammate's shared item has no local sessions and keeps the room's.
    static func address(_ work: String) -> String {
        isShared(work) ? "all" : "work:" + work
    }

    /// Who it goes to, with each session's reason in loom's own words (`words`).
    static func caption(_ reaches: JSON?) -> String {
        guard let reaches, !reaches.isNull else { return "Goes to the sessions working on this item." }
        let names = reaches["members"].array.compactMap { member -> String? in
            guard let handle = member["handle"].string else { return nil }
            guard let why = member["words"].string?.nilIfEmpty else { return handle }
            return "\(handle) (\(why))"
        }
        if names.isEmpty {
            return "Nobody is on this item now: it waits and reaches the next session that takes it."
        }
        return "Goes to " + ListFormatter.localizedString(byJoining: names) + ". Nobody else gets it."
    }
}
