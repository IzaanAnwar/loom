import SwiftUI

/// A search hit read where it matched: a conversation at its moment, with the owner's words and the agent's around
/// it and the line that reopens the session; or a prompt, an answer, a report, a room message or a doc section in
/// full. Words the owner and the agents wrote are shown as data.
struct SearchPreview: View {
    let model: TodayModel
    let hit: SearchHit
    @State private var text: JSON?
    @State private var chat: JSON?
    @State private var failure: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            Rectangle().fill(Ink.line).frame(height: 1)
            Group {
                if let chat { conversation(chat) }
                else if let text { reading(text) }
                else if let failure { ErrorState(title: "Can’t open this", reason: failure) { await load() } }
                else { LoadingMark().frame(maxWidth: .infinity, maxHeight: .infinity) }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            Rectangle().fill(Ink.line).frame(height: 1)
            footer
        }
        .frame(width: Metrics.palette, height: Metrics.previewHeight)
        .background(Ink.card)
        .task(id: hit.id) { await load() }
        .onExitCommand { dismiss() }
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(systemName: hit.kind.symbol).font(Glyph.row).foregroundStyle(Ink.secondary)
                .accessibilityLabel(hit.kind.name)
            Text(hit.title).font(TextStyle.title).foregroundStyle(Ink.label).lineLimit(1)
            Spacer(minLength: 8)
            if let when = hit.at.loomDate {
                Text(when.formatted(date: .abbreviated, time: .shortened)).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
        }
        .padding(.horizontal, 18)
        .frame(height: 48)
    }

    private func conversation(_ chat: JSON) -> some View {
        let lines = chat["lines"].array
        let focus = chat["focus"].int
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(lines.indices, id: \.self) { index in
                        let line = lines[index]
                        let mine = line["who"].string == "you"
                        let found = index == focus
                        VStack(alignment: .leading, spacing: 3) {
                            // The line search found says so in words, not by its colour alone.
                            Text(mine ? (found ? "You · found here" : "You") : (found ? "Agent · found here" : "Agent"))
                                .font(TextStyle.caption).foregroundStyle(found ? Ink.secondary : Ink.tertiary)
                            Text(line["text"].text).font(TextStyle.body).foregroundStyle(Ink.label).textSelection(.enabled)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(found ? .isSelected : [])
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(RoundedRectangle(cornerRadius: Radius.card, style: .continuous)
                            .fill(index == focus ? Ink.accentFill : (mine ? Ink.fill : Color.clear)))
                        .id(index)
                    }
                }
                .padding(18)
            }
            .onAppear { if let focus { proxy.scrollTo(focus, anchor: .center) } }
        }
    }

    private func reading(_ text: JSON) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                if text["transcript_gone"].bool {
                    Text("The session log was deleted; this is what search kept.").font(TextStyle.footnote).foregroundStyle(Ink.tertiary)
                }
                MarkdownText(text["text"].string ?? "").textSelection(.enabled)
            }
            .padding(18)
        }
    }

    private var footer: some View {
        HStack(spacing: 10) {
            if let resume = chat?["resume"].string {
                Text(resume).font(TextStyle.mono).foregroundStyle(Ink.secondary).lineLimit(1).truncationMode(.middle)
                CopyButton(help: "Copy the line that reopens this session") { resume }
            }
            Spacer()
            if hit.kind == .message, let id = hit.id.split(separator: ":").last.map(String.init) {
                Button("Open in Room") {
                    dismiss()
                    model.page = .room
                    model.openAt = .message(id)
                }
                .buttonStyle(.secondary)
            }
            if let work = hit.workID ?? hit.ledTo {
                Button("Open \(work)") { dismiss(); model.showItem(work, at: .overview) }.buttonStyle(.secondary)
            }
            Button("Done") { dismiss() }.buttonStyle(.primary).keyboardShortcut(.defaultAction)
        }
        .padding(.horizontal, 18)
        .frame(height: 48)
    }

    private func load() async {
        failure = nil
        guard let client = model.client else { return failure = "loom is still opening." }
        do {
            if case .moment(let session, let line) = SearchOpening.of(hit) {
                chat = try await client.call("search.chat", arguments: JSON.args(["session": .string(session), "at": .number(Double(line))]))
            } else {
                text = try await client.call("search.preview", arguments: JSON.args(["id": .string(hit.id)]))
            }
        } catch {
            failure = error.localizedDescription
        }
    }
}
