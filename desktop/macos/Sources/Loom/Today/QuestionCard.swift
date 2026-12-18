import SwiftUI

/// A question a session asked in the room: the full text and a reply field right under it.
struct QuestionCard: View {
    let message: RoomAsk
    let model: TodayModel
    var inList = false
    @State private var reply = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !inList { head }
            ClampedText(message.text).font(TextStyle.body).foregroundStyle(inList ? Ink.secondary : Ink.label)
            ReplyField(placeholder: "Your answer", text: $reply, sendHelp: "Send reply to \(message.fromName ?? "the session")", send: send)
            InPlaceFailure(model: model, id: message.id)
        }
        .padding(.horizontal, inList ? 0 : 18)
        .padding(.vertical, inList ? 0 : 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .off(model.acting.contains(message.id) ? "Sending your reply" : nil)
    }

    private var head: some View {
            HStack(spacing: 8) {
                Label("Question", systemImage: "bubble.left").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.ask)
                if let work = message.work { Text(work).font(TextStyle.mono).foregroundStyle(Ink.tertiary) }
                Spacer(minLength: 8)
                if let at = message.at.loomDate {
                    Text("\(message.fromName ?? "A session") asked \(at, format: .relative(presentation: .named))")
                        .font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                }
            }
    }

    private func send() {
        let text = reply.trimmed
        guard !text.isEmpty else { return }
        Task {
            if await model.act("room.post", ["text": .string(text), "reply_to": .string(message.id)], done: "Reply sent") {
                reply = ""
            }
        }
    }
}
