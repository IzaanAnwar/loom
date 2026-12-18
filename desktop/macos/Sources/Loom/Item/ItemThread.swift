import SwiftUI

/// The item's room thread: who is on it, the messages with read receipts, agent status notes folded, and a
/// composer that reaches everyone on it.
struct ItemThread: View {
    let model: TodayModel
    let item: BoardItem
    let card: SharedCard?
    @State private var thread: JSON?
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
                if messages.isEmpty {
                    Text("No messages about this item yet. A message here reaches its sessions and teammates.")
                        .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                }
                ForEach(messages.filter { showsNotes || !isNote($0) }, id: \.self) { message in
                    MessageRow(name: message["from_name"].string ?? message["from_actor"].text,
                               isSession: !message["from_session"].isNull,
                               isMine: message["via"].string == "board",
                               at: message["at"].string ?? "",
                               text: message["text"].text,
                               receipt: receipt(message))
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

    private func receipt(_ message: JSON) -> String? {
        guard message["via"].string == "board" || message["direction"].string == "out" else { return nil }
        if let seen = message["acked_at"].date { return "Read \(seen.formatted(date: .omitted, time: .shortened))" }
        let to = message["recipients"].array.compactMap(\.string)
        return to.isEmpty ? "Sent" : "Delivered to \(plural(to.count, "session"))"
    }

    private func comments(_ card: SharedCard) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if (card.comments ?? []).isEmpty {
                Text("No comments yet. Everyone on the shared board sees them.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
            ForEach(card.comments ?? []) { comment in
                MessageRow(name: comment.author, isSession: false, isMine: comment.author == model.me.id, at: comment.at, text: comment.body, receipt: nil)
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
                SendButton(help: "Send (↩)", isEnabled: !draft.trimmed.isEmpty, action: send)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(Ink.card))
            .overlay(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).strokeBorder(Ink.strongLine))
            Text(card == nil ? "Everyone on the thread gets it, its sessions included." : "Everyone on the shared board sees it.")
                .font(TextStyle.caption).foregroundStyle(Ink.tertiary)
        }
        .padding(.top, 4)
    }

    private func send() {
        let text = draft.trimmed
        guard !text.isEmpty else { return }
        Task {
            if let card {
                if await model.comment(on: card.id, text: text) { draft = "" }
            } else if await model.act("room.post", ["text": .string(text), "to": "all", "work": .string(item.id)], done: "Sent to the thread") {
                draft = ""
                await load()
            }
        }
    }

    private func load() async {
        guard card == nil, let client = model.client else { return }
        thread = try? await client.call("room.thread", arguments: ["id": JSON.string(item.id)])
    }
}

/// One message: who wrote it (a person or a session), when, the text, and its receipt.
struct MessageRow: View {
    let name: String
    let isSession: Bool
    let isMine: Bool
    let at: String
    let text: String
    let receipt: String?

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            if isSession {
                Image(systemName: "terminal").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.secondary)
                    .frame(width: 28, height: 28)
                    .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Ink.fill))
            } else {
                Avatar(name: isMine ? "You" : name, size: 28)
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text(isMine ? "You" : name).font(TextStyle.headline).foregroundStyle(Ink.label)
                    if isSession {
                        Text("session").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.tertiary)
                            .padding(.horizontal, 5)
                            .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Ink.strongLine))
                    }
                    if let date = at.loomDate {
                        Text(date.formatted(date: .omitted, time: .shortened)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                    }
                }
                MarkdownText(text).font(TextStyle.body).foregroundStyle(Ink.label)
                if let receipt {
                    Label(receipt, systemImage: receipt.hasPrefix("Read") ? "checkmark.circle" : "checkmark")
                        .font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }
}
