import SwiftUI

struct ItemOverview: View {
    let model: TodayModel
    let item: BoardItem
    let card: SharedCard?
    let detail: AgentDetail?
    let links: [LinkedWork]
    let open: (TodayModel.Selection) -> Void
    @Environment(\.openWindow) private var openWindow
    @State private var editing = false
    @State private var draft = ""

    /// The description, without a first paragraph that only repeats the title shown above it.
    private var body_: String {
        let text = card?.body ?? detail?.detail.work.body ?? ""
        var paragraphs = text.components(separatedBy: "\n\n")
        let title = item.title.trimmed.trimmingCharacters(in: CharacterSet(charactersIn: "."))
        if let index = paragraphs.firstIndex(where: { !$0.trimmed.hasPrefix("#") }),
           paragraphs[index].trimmed.trimmingCharacters(in: CharacterSet(charactersIn: ".")) == title {
            paragraphs.remove(at: index)
            if index > 0, paragraphs[index - 1].trimmed.hasPrefix("#"), paragraphs.indices.contains(index) == false || paragraphs[index].trimmed.hasPrefix("#") {
                paragraphs.remove(at: index - 1)
            }
        }
        return paragraphs.joined(separator: "\n\n")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            description
            carriedOut
            linksGroup
        }
    }

    private var description: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Description").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.tertiary)
                Spacer()
                if let card {
                    if editing {
                        Button("Cancel") { editing = false }.buttonStyle(.quietLink)
                        ActionButton("Save") {
                            if await model.editShared(card.id, ["body": .string(draft)]) { editing = false }
                        }
                        .buttonStyle(.primary)
                        .keyboardShortcut(.return, modifiers: .command)
                    } else {
                        IconButton("pencil", help: "Edit the description") {
                            draft = card.body
                            editing = true
                        }
                    }
                }
            }
            if editing {
                TextEditor(text: $draft)
                    .font(TextStyle.body)
                    .scrollContentBackground(.hidden)
                    .frame(minHeight: 140)
                    .padding(8)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.card))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Ink.strongLine))
            } else if body_.trimmed.isEmpty {
                Text(card == nil ? "No description." : "No description yet. Add why it matters and when it’s done.")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            } else {
                MarkdownText(body_).font(TextStyle.body).foregroundStyle(Ink.label)
            }
        }
        .padding(.vertical, 14)
        .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1) }
    }

    @ViewBuilder
    private var carriedOut: some View {
        if let card {
            let local = Set(links.map(\.id))
            let others = card.parts.filter { !local.contains($0.link.localID) }
            VStack(alignment: .leading, spacing: 0) {
                MiniHead(title: "Carried out by")
                if links.isEmpty && others.isEmpty {
                    Text("No agent item carries it out yet. Its stage moves once one linked to it has facts.")
                        .font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 10).padding(.bottom, 8)
                }
                ForEach(links) { link in
                    ListRow(action: { open(.agent(link.id)) }) {
                        HealthDot(word: model.agents.first { $0.id == link.id }?.health?.state)
                        Text(link.id).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                        Text(link.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                        Text(StageTrack.name(link.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                    }
                }
                ForEach(Array(others.enumerated()), id: \.offset) { _, part in
                    ListRow {
                        HealthDot(.off)
                        Text(part.link.localID).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                        Text("On \(part.link.laptop)").foregroundStyle(Ink.secondary).frame(maxWidth: .infinity, alignment: .leading)
                        Text(StageTrack.name(part.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                    }
                }
            }
            .padding(.horizontal, 6)
            .padding(.bottom, 4)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1) }
        } else if let shared = detail?.sharedID {
            VStack(alignment: .leading, spacing: 0) {
                MiniHead(title: "Carries out")
                ListRow(action: {
                    openWindow(id: "main")
                    model.shell.grouping = .shared
                    model.page = .work
                    model.select(.shared(shared))
                }) {
                    Image(systemName: "rectangle.split.3x1").foregroundStyle(Ink.tertiary)
                    Text(model.title(ofShared: shared) ?? "A shared item").lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                    Text("Shared board").font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                }
            }
            .padding(.horizontal, 6)
            .padding(.bottom, 4)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1) }
        }
    }

    @ViewBuilder
    private var linksGroup: some View {
        let prs = detail?.detail.prs ?? links.flatMap(\.prs)
        let evidence = detail?.detail.evidence ?? links.flatMap(\.evidence)
        let handoff = detail?.handoff ?? links.compactMap(\.handoff).first
        let children = detail?.detail.children ?? []
        if !prs.isEmpty || !evidence.isEmpty || handoff != nil || !children.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                if !prs.isEmpty || !evidence.isEmpty { MiniHead(title: "Links and evidence") }
                ForEach(prs) { pr in
                    Link(destination: pr.url) {
                        HStack(spacing: 10) {
                            Text("#\(String(pr.number))").font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                            Text(pr.title ?? pr.repo).foregroundStyle(Ink.label).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                            Text(prWords(pr)).font(TextStyle.callout)
                                .foregroundStyle(pr.state != "merged" && pr.ci == "failure" ? Ink.bad : Ink.tertiary)
                                .lineLimit(1).fixedSize()
                        }
                        .font(TextStyle.body)
                        .padding(.horizontal, 10)
                        .frame(minHeight: 34)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help("Open \(pr.url.absoluteString)")
                }
                ForEach(evidence) { item in
                    fact(item.ok ? "checkmark.seal.fill" : "xmark.seal.fill", tone: item.ok ? Ink.ok : Ink.bad,
                         item.kind.sentence)
                        .help(item.body)
                }
                if !children.isEmpty {
                    MiniHead(title: "Parts", count: children.count)
                    ForEach(children) { child in
                        ListRow(action: { open(.agent(child.id)) }) {
                            Text(child.id).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                            Text(child.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                            Text(StageTrack.name(child.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                        }
                    }
                }
                if let handoff {
                    MiniHead(title: "Handoff note")
                    VStack(alignment: .leading, spacing: 4) {
                        Text("\(handoff.updatedBy) · \(handoff.updatedAt.shortTime)").font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                        MarkdownText(handoff.body).font(TextStyle.callout).foregroundStyle(Ink.label)
                    }
                    .padding(.horizontal, 10)
                    .padding(.bottom, 10)
                }
            }
            .padding(.horizontal, 6)
            .padding(.bottom, 4)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1) }
        }
    }

    /// A PR's state in a few quiet words; only a failure takes colour.
    private func prWords(_ pr: PullRequestInfo) -> String {
        if pr.state == "merged" { return "Merged" }
        switch pr.ci {
        case "failure": return "Checks failed"
        case "success": return "Checks passed"
        case "pending": return "Checks running"
        default: return pr.state.sentence
        }
    }

    private func fact(_ symbol: String, tone: Color, _ text: String) -> some View {
        HStack(spacing: 10) {
            Image(systemName: symbol).font(.system(size: 11, weight: .semibold)).foregroundStyle(tone).frame(width: 16)
            Text(text).foregroundStyle(Ink.secondary).lineLimit(2)
            Spacer(minLength: 0)
        }
        .font(TextStyle.callout)
        .padding(.horizontal, 10)
        .frame(minHeight: 30)
    }
}

/// One timeline of what happened to the item, newest first, by day; filtered to facts, edits or messages.
struct ItemActivity: View {
    let entries: [TimelineEntry]
    @State private var filter = Filter.all

    enum Filter: String, CaseIterable { case all = "All", facts = "Facts", edits = "Edits", messages = "Messages" }

    private var shown: [TimelineEntry] {
        switch filter {
        case .all: entries
        case .facts: entries.filter { $0.kind == "fact" || $0.kind == "stage" }
        case .edits: entries.filter { $0.kind == "edit" }
        case .messages: entries.filter { $0.kind == "message" }
        }
    }

    private var days: [(day: String, entries: [TimelineEntry])] {
        let calendar = Calendar.current
        var order: [String] = []
        var byDay: [String: [TimelineEntry]] = [:]
        for entry in shown {
            let date = entry.at.loomDate ?? .distantPast
            let day = calendar.isDateInToday(date) ? "Today" : calendar.isDateInYesterday(date) ? "Yesterday"
                : date.formatted(.dateTime.weekday(.wide).day().month(.wide))
            if byDay[day] == nil { order.append(day) }
            byDay[day, default: []].append(entry)
        }
        return order.map { ($0, byDay[$0] ?? []) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Segments(selection: $filter, options: Filter.allCases.map { ($0, $0.rawValue) }).controlSize(.small)
            if shown.isEmpty {
                Text(filter == .all ? "Nothing has happened to it yet." : "No \(filter.rawValue.lowercased()) yet.")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
            ForEach(days, id: \.day) { day in
                VStack(alignment: .leading, spacing: 0) {
                    Text(day.day).font(TextStyle.caption).foregroundStyle(Ink.tertiary).padding(.bottom, 4)
                    ForEach(day.entries) { entry in line(entry) }
                }
            }
        }
    }

    private func line(_ entry: TimelineEntry) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Text(entry.at.loomDate?.formatted(date: .omitted, time: .shortened) ?? "")
                .font(TextStyle.caption).monospacedDigit().foregroundStyle(Ink.tertiary)
                .frame(width: 44, alignment: .trailing)
                .padding(.top, 2)
            TimelineMark(tone: entry.tone)
            VStack(alignment: .leading, spacing: 3) {
                Text(entry.title)
                    .font(entry.kind == "stage" ? TextStyle.headline : TextStyle.body)
                    .foregroundStyle(Ink.label)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                if let detail = entry.detail {
                    Text(detail).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                }
                if entry.kind == "stage" { ToneChip("From a fact", tone: .accent) }
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }
}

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
