import SwiftUI

struct ItemOverview: View {
    let model: TodayModel
    let item: BoardItem
    let card: SharedCard?
    let detail: AgentDetail?
    let links: [LinkedWork]
    let open: (TodayModel.Selection) -> Void
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openURL) private var openURL
    @State private var editing = false
    @State private var draft = ""
    @State private var editingHandoff = false
    @State private var handoffDraft = ""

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
            // An agent item without one says nothing; a shared one he can edit invites one.
            if card != nil || !descriptionText.trimmed.isEmpty { description }
            carriedOut
            linksGroup
            if let detail, !detail.detail.children.isEmpty {
                ItemPlan(model: model, item: item.id)
            }
        }
    }

    private var description: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Description").font(TextStyle.label).foregroundStyle(Ink.tertiary)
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
            } else if descriptionText.trimmed.isEmpty {
                Text("Add why it matters and when it’s done.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            } else {
                ClampedText(descriptionText, lines: 6).font(TextStyle.body).foregroundStyle(Ink.secondary)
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
                        HealthDot(model.agents.first { $0.id == link.id }?.health?.state ?? .gone)
                        Text(link.id).font(TextStyle.itemID).foregroundStyle(Ink.tertiary)
                        Text(link.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                        Text(StageTrack.name(link.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                    }
                }
                ForEach(Array(others.enumerated()), id: \.offset) { _, part in
                    ListRow {
                        HealthDot(.gone)
                        Text(part.link.shown).font(TextStyle.itemID).foregroundStyle(Ink.tertiary)
                        Text("On \(part.link.laptop)").foregroundStyle(Ink.secondary).frame(maxWidth: .infinity, alignment: .leading)
                        Text(StageTrack.name(part.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                    }
                }
            }
            .padding(.horizontal, -10)
            .padding(.bottom, 4)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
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
            .padding(.horizontal, -10)
            .padding(.bottom, 4)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
        }
    }

    @ViewBuilder
    private var linksGroup: some View {
        let prs = detail?.detail.prs ?? links.flatMap(\.prs)
        let evidence = detail?.detail.evidence ?? links.flatMap(\.evidence)
        let handoff = detail?.handoff ?? links.compactMap(\.handoff).first
        let children = detail?.detail.children ?? []
        let proposed = detail?.detail.proposedPRs ?? []
        // A local item can always take a handoff note, so its section shows even before one is written.
        if !prs.isEmpty || !evidence.isEmpty || handoff != nil || !children.isEmpty || detail != nil {
            VStack(alignment: .leading, spacing: 0) {
                if !prs.isEmpty || !evidence.isEmpty || !proposed.isEmpty { SectionLabel("Links and evidence", top: 14).id(SearchOpening.Spot.links) }
                ForEach(prs) { pr in
                    Link(destination: pr.url) {
                        HStack(spacing: 10) {
                            Text("#\(String(pr.number))").font(TextStyle.itemID).foregroundStyle(Ink.tertiary)
                            Text(pr.title ?? pr.repo).foregroundStyle(Ink.label).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                            Text(pr.status).font(TextStyle.callout)
                                .foregroundStyle(pr.isFailing ? Ink.bad : Ink.tertiary)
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
                ForEach(proposed) { pr in
                    SuggestedPR(model: model, item: item.id, pr: pr)
                }
                ForEach(EvidenceInfo.byKind(evidence), id: \.latest.id) { line in
                    let mark = fact(line.latest.ok ? "checkmark" : "xmark", isFailure: !line.latest.ok, isPass: line.latest.ok, line.words)
                    if let link = line.link {
                        ListRow(inset: 0, action: { openURL(link) }) { mark }
                            .help([line.latest.body, link.absoluteString].filter { !$0.isEmpty }.joined(separator: "\n"))
                    } else {
                        mark.help(line.latest.body)
                    }
                }
                if !children.isEmpty {
                    SectionLabel("Parts", count: children.count, top: 14)
                    ForEach(children) { child in
                        ListRow(action: { open(.agent(child.id)) }) {
                            Text(child.id).font(TextStyle.itemID).foregroundStyle(Ink.tertiary)
                            Text(child.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                            Text(StageTrack.name(child.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                        }
                    }
                }
                if handoff != nil || detail != nil {
                    handoffNote(handoff).id(SearchOpening.Spot.handoff)
                }
            }
            .padding(.horizontal, -10)
            .padding(.bottom, 4)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
        }
    }

    /// The note the next session reads first. A local item's is the owner's to write or edit in place.
    @ViewBuilder
    private func handoffNote(_ handoff: HandoffNote?) -> some View {
        HStack {
            SectionLabel("Handoff note", top: 14)
            if let detail, !editingHandoff {
                IconButton("pencil", help: handoff == nil ? "Write a handoff note" : "Edit the handoff note") {
                    handoffDraft = handoff?.body ?? ""
                    editingHandoff = true
                }
                .padding(.top, 10)
                .padding(.trailing, 6)
                .accessibilityLabel(handoff == nil ? "Write a handoff note for \(detail.short)" : "Edit the handoff note")
            }
        }
        if editingHandoff {
            VStack(alignment: .trailing, spacing: 8) {
                TextEditor(text: $handoffDraft)
                    .font(TextStyle.body)
                    .scrollContentBackground(.hidden)
                    .frame(minHeight: 120)
                    .padding(8)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.card))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Ink.strongLine))
                HStack(spacing: 8) {
                    Button("Cancel") { editingHandoff = false }.buttonStyle(.quietLink)
                    ActionButton("Save Note", help: "Saves a new version; the next session on it reads it first") {
                        if await model.perform(.handoff(item.id, handoffDraft.trimmed)) { editingHandoff = false }
                    }
                    .buttonStyle(.primary)
                    .keyboardShortcut(.return, modifiers: .command)
                    .off(handoffDraft.trimmed.isEmpty ? "Write the note first" : nil)
                }
            }
            .padding(.horizontal, 10)
            .padding(.bottom, 10)
        } else if let handoff {
            VStack(alignment: .leading, spacing: 4) {
                Text(handoff.byline).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                ClampedText(handoff.body, lines: 6).font(TextStyle.callout).foregroundStyle(Ink.secondary)
            }
            .padding(.horizontal, 10)
            .padding(.bottom, 10)
        } else {
            Text("No handoff note yet. The next session on it reads one first.")
                .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                .padding(.horizontal, 10).padding(.bottom, 10)
        }
    }

    private func fact(_ symbol: String, isFailure: Bool, isPass: Bool = false, _ text: String) -> some View {
        HStack(spacing: 10) {
            FactMark(symbol: symbol, isFailure: isFailure, isPass: isPass)
            Text(text).foregroundStyle(Ink.secondary).lineLimit(2)
            Spacer(minLength: 0)
        }
        .font(TextStyle.callout)
        .padding(.horizontal, 10)
        .frame(minHeight: 30)
    }
}

extension HandoffNote {
    /// Who wrote it and when, short: "Ana · 17 Dec, 14:32".
    var byline: String {
        let who = PlainWords.actor(updatedBy)
        let when = updatedAt.loomDate.map { Clock.dayAndTime($0) }
        return [who.prefix(1).uppercased() + who.dropFirst(), when].compactMap { $0 }.joined(separator: " · ")
    }
}

/// A PR that names the item, from someone not on it: the owner links it or dismisses it, in its line.
private struct SuggestedPR: View {
    let model: TodayModel
    let item: String
    let pr: AgentDetail.Detail.ProposedPR
    @Environment(\.openURL) private var openURL

    var body: some View {
        HStack(spacing: 10) {
            Text("#\(String(pr.number))").font(TextStyle.itemID).foregroundStyle(Ink.tertiary)
            VStack(alignment: .leading, spacing: 1) {
                Text(pr.title ?? "Suggested pull request").foregroundStyle(Ink.label).lineLimit(1)
                Text(["Suggested", pr.author.map { "by \($0)" }, pr.repo].compactMap { $0 }.joined(separator: " · "))
                    .font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .help(pr.title ?? pr.url)
            if let url = URL(string: pr.url) {
                IconButton("arrow.up.right.square", help: "Open \(pr.url)") { openURL(url) }
            }
            ActionButton("Dismiss", help: "Not this item’s PR: it stops being suggested") {
                await model.perform(.dismissPR(pr.url, from: item))
            }
            .buttonStyle(.aside)
            ActionButton("Link", help: "This PR delivers the item: its CI and review count for it") {
                await model.perform(.linkPR(pr.url, to: item))
            }
            .buttonStyle(.secondary)
        }
        .font(TextStyle.body)
        .padding(.horizontal, 10)
        .frame(minHeight: 40)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Suggested pull request #\(pr.number)")
    }
}
