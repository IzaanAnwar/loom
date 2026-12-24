import SwiftUI

/// The item's room thread: who is on it, the messages with read receipts and the item's comments in one timeline,
/// agent status notes folded, and a composer that reaches the sessions working on the item (`work:<ID>`, never the
/// whole room) or leaves a comment on the item, which can also post on its linked issue or PR.
struct ItemThread: View {
    let model: TodayModel
    let item: BoardItem
    let card: SharedCard?
    var detail: AgentDetail?
    @State private var thread: JSON?
    /// Why the thread could not be read, shown in its place.
    @State private var readError: String?
    @State private var showsNotes = false
    @State private var draft = ""
    @State private var writes = ThreadWrite.message
    @State private var mirror = false

    private var messages: [JSON] { thread?["messages"].array ?? [] }

    /// A local item's comments, as the thread shows them beside its messages.
    private var comments: [RoomPost] {
        (detail?.detail.comments ?? []).map { RoomPost(itemComment: $0, me: model.me.id) }
    }

    /// Messages and comments together, oldest first.
    private var timeline: [RoomPost] {
        let posts = messages.filter { showsNotes || !isNote($0) }.map(RoomPost.init) + comments
        return posts.sorted { ($0.at ?? .distantPast) < ($1.at ?? .distantPast) }
    }

    /// Whether the composer can leave a comment on the item: a local item, read.
    private var canComment: Bool { card == nil && detail != nil && !waitsForCard }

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
                } else if messages.isEmpty && comments.isEmpty {
                    Text("No messages or comments about this item yet.")
                        .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                }
                ForEach(timeline) { message in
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

    private var placeholder: String {
        card != nil || (canComment && writes == .comment) ? "Comment" : "Message the thread"
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: 6) {
            if canComment {
                HStack(spacing: 10) {
                    Segments(selection: $writes, options: ThreadWrite.allCases.map { ($0, $0.title) })
                        .help("A message reaches the sessions on it; a comment stays on the item")
                    if writes == .comment, let target = detail?.mirrorTo {
                        Toggle("Also post on \(MirrorTarget.words(target))", isOn: $mirror)
                            .toggleStyle(.checkbox)
                            .font(TextStyle.callout)
                            .foregroundStyle(Ink.secondary)
                            .help("Posts the comment on \(target) too")
                    }
                    Spacer(minLength: 0)
                }
            }
            HStack(alignment: .bottom, spacing: 8) {
                TextField(placeholder, text: $draft, axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...6)
                    .onSubmit(send)
                    .accessibilityLabel(placeholder)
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
        if canComment && writes == .comment {
            return mirror && detail?.mirrorTo != nil ? "It stays on the item and posts on GitHub too."
                : "It stays on the item for everyone who opens it; no session is told."
        }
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
            } else if canComment && writes == .comment {
                let posts = mirror && detail?.mirrorTo != nil
                if await model.perform(.comment(on: item.id, text, mirror: posts)) {
                    draft = ""
                    mirror = false
                }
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

/// What the item's composer writes: a message to the sessions on it, or a comment on the item itself.
enum ThreadWrite: CaseIterable {
    case message, comment

    var title: String {
        switch self {
        case .message: "Message Sessions"
        case .comment: "Comment"
        }
    }
}

/// Where a mirrored comment goes, in a few words: "PR #418", or the issue as GitHub names it, "acme/app#12".
nonisolated enum MirrorTarget {
    static func words(_ target: String) -> String {
        if let url = URL(string: target), url.host() == "github.com", url.pathComponents.count >= 5,
           url.pathComponents[3] == "pull" {
            return "PR #\(url.pathComponents[4])"
        }
        return target
    }
}

extension RoomPost {
    /// A comment on a local item, which reads as a message in its thread.
    init(itemComment comment: AgentDetail.Detail.Comment, me: String) {
        id = "comment:" + comment.id
        at = comment.createdAt.loomDate
        kind = "fyi"
        text = comment.body
        message = PlainWords.Message(comment.body)
        fromActor = comment.actorID
        fromName = nil
        fromSession = nil
        who = nil
        isMine = comment.actorID == me
        to = nil
        work = nil
        replies = 0
        waitsForReply = false
        forOwner = false
        readAt = nil
        recipients = 0
    }
}
