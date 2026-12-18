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
    private var descriptionText: String {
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
            } else if card == nil, detail == nil {
                // An agent item's description comes with its detail; until then nothing claims it has none.
                EmptyView()
            } else if descriptionText.trimmed.isEmpty {
                Text(card == nil ? "No description." : "No description yet. Add why it matters and when it’s done.")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            } else {
                MarkdownText(descriptionText).font(TextStyle.body).foregroundStyle(Ink.label)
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
                SectionLabel("Carried out by", top: 14)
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
                SectionLabel("Carries out", top: 14)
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
                if !prs.isEmpty || !evidence.isEmpty { SectionLabel("Links and evidence", top: 14) }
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
                    SectionLabel("Parts", count: children.count, top: 14)
                    ForEach(children) { child in
                        ListRow(action: { open(.agent(child.id)) }) {
                            Text(child.id).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                            Text(child.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                            Text(StageTrack.name(child.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                        }
                    }
                }
                if let handoff {
                    SectionLabel("Handoff note", top: 14)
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
