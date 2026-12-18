import AppKit
import SwiftUI

/// A message in a conversation. Others' messages read as a document under who wrote them; yours sit on the right in
/// a soft bubble with what became of them. Its thread, item and kind sit under it; under the pointer it offers Reply
/// and Copy.
struct RoomBubble: View {
    let post: RoomPost
    let me: TodaySnapshot.Person
    var continues = false
    var isOpen = false
    var reply: (() -> Void)?
    @State private var isHovered = false
    @Environment(\.openItem) private var openItem
    /// The item of the thread it shows in, which every message there is about.
    @Environment(\.roomThreadWork) private var threadWork

    init(post: RoomPost, me: TodaySnapshot.Person, continues: Bool = false, isOpen: Bool = false, reply: (() -> Void)? = nil) {
        self.post = post
        self.me = me
        self.continues = continues
        self.isOpen = isOpen
        self.reply = reply
    }

    /// Written by the owner here. One an agent sent for the owner comes from their account too, so it says so.
    private var isMine: Bool { post.isMine }
    private var isSentForMe: Bool { !isMine && post.fromSession == nil && post.fromActor == me.id }
    private var isAgent: Bool { post.fromSession != nil || isSentForMe || post.fromActor.hasPrefix("service:") }

    private var name: String {
        if isSentForMe { return "Sent for you" }
        let raw = post.who ?? post.fromName ?? post.fromActor
        if raw.hasPrefix("service:") { return "loom" }
        return raw.hasPrefix("agent:") ? post.fromName ?? "An agent" : raw
    }

    var body: some View {
        Group {
            if isMine { mine } else { theirs }
        }
        .padding(.top, continues ? 2 : 14)
        .onHover { isHovered = $0 }
        .motion(Motion.hover, value: isHovered)
        .accessibilityElement(children: .contain)
        .accessibilityActions {
            if let reply { Button("Reply in Thread", action: reply) }
            Button("Copy Message") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(post.text, forType: .string)
            }
        }
    }

    private var theirs: some View {
        HStack(alignment: .top, spacing: 12) {
            if continues {
                Color.clear.frame(width: 28, height: 1)
            } else {
                SpeakerMark(name: name, isAgent: isAgent)
            }
            VStack(alignment: .leading, spacing: 3) {
                if !continues {
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(name).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label)
                        if let to = recipient { Text("to \(to)").font(.system(size: 12)).foregroundStyle(Ink.tertiary) }
                        time
                    }
                }
                MarkdownText(post.message.text)
                    .font(TextStyle.body)
                    .foregroundStyle(Ink.label)
                    .lineSpacing(3)
                facts
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: Radius.group - 2, style: .continuous).fill(isOpen ? Ink.selected : isHovered ? Ink.hover : .clear))
        .overlay(alignment: .topTrailing) { tools.padding(6).transition(.opacity) }
        .padding(.horizontal, -10)
    }

    private var mine: some View {
        VStack(alignment: .trailing, spacing: 5) {
            HStack(alignment: .center, spacing: 6) {
                Spacer(minLength: 96)
                tools.frame(width: 62, alignment: .trailing)
                MarkdownText(post.message.text)
                    .font(TextStyle.body)
                    .foregroundStyle(Ink.label)
                    .lineSpacing(3)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 9)
                    .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(isOpen ? Ink.selected : Ink.fill))
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: 540, alignment: .trailing)
                    .layoutPriority(1)
            }
            HStack(spacing: 8) {
                facts
                if let receipt { Label(receipt, systemImage: post.readAt == nil ? "checkmark" : "checkmark.circle.fill") }
                time
            }
            .font(.system(size: 11))
            .foregroundStyle(Ink.tertiary)
            .padding(.trailing, 6)
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    @ViewBuilder
    private var time: some View {
        if let date = post.at {
            Text(date.formatted(date: .omitted, time: .shortened))
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(Ink.tertiary)
                .help(date.formatted(date: .complete, time: .shortened))
        }
    }

    /// Who it went to when that is one person or session, not the whole room.
    private var recipient: String? {
        guard let to = post.to, !["all", "owner", ""].contains(to), !to.hasPrefix("repo:") else { return nil }
        return to == me.id ? "you" : to
    }

    /// The thread, the item and what kind of message it is: only what it has.
    @ViewBuilder
    private var facts: some View {
        let replies = post.replies
        let work = post.work.flatMap { $0 == threadWork ? nil : $0 }
        if replies > 0 || post.waitsForReply || post.kind == "handoff" || work != nil {
            HStack(spacing: 12) {
                if post.waitsForReply { Text("Waits for a reply").font(.system(size: 12)).foregroundStyle(post.forOwner ? Ink.ask : Ink.tertiary) }
                if post.kind == "handoff" { Text("Handoff").font(.system(size: 12)).foregroundStyle(Ink.tertiary) }
                if let work {
                    Button(work) { openItem(work) }
                        .buttonStyle(.quietLink)
                        .font(.system(size: 12, weight: .medium))
                        .help("Open \(work)")
                }
                if replies > 0, let reply {
                    Button(plural(replies, "reply", "replies"), action: reply)
                        .buttonStyle(.quietLink)
                        .font(.system(size: 12, weight: .medium))
                        .help("Show the thread")
                }
            }
            .padding(.top, 3)
        }
    }

    /// Reply and Copy, under the pointer only: made only while it is there, so a long conversation stays light.
    @ViewBuilder
    private var tools: some View {
        if isHovered { toolBar }
    }

    private var toolBar: some View {
        HStack(spacing: 0) {
            if let reply { IconButton("arrowshape.turn.up.left", help: "Reply in a thread", action: reply) }
            CopyButton(help: "Copy the message") { post.text }
            let paths = post.message.paths
            if !paths.isEmpty {
                Menu {
                    ForEach(paths, id: \.self) { url in
                        Button("Reveal \(url.lastPathComponent) in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                    }
                } label: {
                    Label("More actions", systemImage: "ellipsis")
                }
                .menuStyle(.button)
                .buttonStyle(.icon)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("Reveal the files it names in Finder")
            }
        }
        .padding(2)
        .background(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).fill(Ink.card).shadow(color: .black.opacity(0.1), radius: 4, y: 1))
        .overlay(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).strokeBorder(Ink.line))
    }

    private var receipt: String? {
        guard isMine else { return nil }
        if let read = post.readAt { return "Read \(read.formatted(date: .omitted, time: .shortened))" }
        let to = post.recipients
        return to == 0 ? "Sent" : "Delivered to \(plural(to, "session"))"
    }
}

/// Who wrote a message: a person's round picture, an agent's rounded square, each in its own colour.
struct SpeakerMark: View {
    let name: String
    let isAgent: Bool

    var body: some View {
        if isAgent {
            let base = name.components(separatedBy: [" ", "/"]).first ?? name
            Text(base.first.map { String($0).uppercased() } ?? "·")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Ink.secondary)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
                .overlay(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).strokeBorder(Ink.line))
                .accessibilityHidden(true)
        } else {
            Avatar(name: name, size: 28).accessibilityHidden(true)
        }
    }
}
