// Item panel adapted from OpenBoard's TaskDetailView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

/// The selected item in a panel on the right, on the window's themed background, its parts on glass. Details edits
/// what people own (title, plan, assignee, labels, module, space, description, comments) and shows what facts say
/// (stage, PRs with CI and review, evidence, the handoff note). History lists every change, old to new.
struct ItemPanel: View {
    let model: TodayModel
    @State private var tab = Tab.details
    @AppStorage(SettingKey.themeTint) private var tint: ThemeTint = .off
    @Environment(\.colorScheme) private var systemScheme

    enum Tab: String, CaseIterable {
        case details = "Details"
        case history = "History"
    }

    static let width: CGFloat = 340

    var body: some View {
        VStack(spacing: 10) {
            HStack(spacing: 8) {
                Segments(selection: $tab, options: Tab.allCases.map { ($0, $0.rawValue) })
                Button {
                    model.select(nil)
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 26, height: 26)
                        .contentShape(Circle())
                        .liquidGlass(in: Circle(), interactive: true)
                }
                .buttonStyle(.plain)
                .focusEffectDisabled()
                .help("Close (Escape)")
            }
            .padding(.horizontal, 12)
            .padding(.top, 12)
            ScrollView {
                VStack(spacing: 10) {
                    if let card = model.selectedShared {
                        if tab == .details { SharedDetails(model: model, card: card) } else { HistoryList(changes: card.history) }
                    } else if let detail = model.agentDetail {
                        if tab == .details { AgentDetails(model: model, detail: detail) } else { HistoryList(changes: detail.history) }
                    } else {
                        ProgressView().padding(.top, 40)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 12)
            }
            .scrollIndicators(.never)
        }
        .frame(width: Self.width)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(Ink.grouped)
        .overlay(alignment: .leading) { Rectangle().fill(Ink.line).frame(width: 1) }
        .environment(\.colorScheme, model.spaceScheme(tint: tint) ?? systemScheme)
        .onExitCommand { model.select(nil) }
    }
}

// MARK: Shared item

private struct SharedDetails: View {
    let model: TodayModel
    let card: SharedCard
    @State private var notes = ""
    @State private var comment = ""
    @State private var newLabel = ""

    private var item: BoardItem { BoardItem(card) }

    var body: some View {
        ContentGroup {
            VStack(alignment: .leading, spacing: 8) {
                Breadcrumb(model: model, item: item, link: card.link.absoluteString)
                TitleLine(model: model, item: item)
                if card.archivedAt != nil {
                    Label("Archived", systemImage: "archivebox").font(.caption).foregroundStyle(.secondary)
                }
            }
            .padding(12)
        }

        ContentGroup {
            VStack(spacing: 0) {
                PropertyRow("Stage", symbol: "circle.dashed") {
                    StageBadge(stage: card.stage, ended: card.ended)
                }
                PropertyRow("Plan", symbol: "calendar") { PlanPicker(model: model, item: item) }
                PropertyRow("Assignee", symbol: "person") {
                    Menu {
                        Button("Nobody") { Task { await model.editShared(card.id, ["assignee": .null]) } }
                        ForEach(model.teammates) { person in
                            Button(person.label) { Task { await model.editShared(card.id, ["assignee": .string(person.id)]) } }
                        }
                    } label: {
                        Text(card.assignee ?? "Nobody")
                    }
                    .loomMenu()
                    .controlSize(.small)
                }
                PropertyRow("Labels", symbol: "tag", wraps: true) { labels }
                PropertyRow("Module", symbol: "shippingbox") {
                    Menu {
                        Button("None") { Task { await model.editShared(card.id, ["parent": .null]) } }
                        ForEach(model.shared.filter { $0.id != card.id && $0.isOpen && $0.archivedAt == nil }) { other in
                            Button(other.title) { Task { await model.editShared(card.id, ["parent": .string(other.id)]) } }
                        }
                    } label: {
                        Text(model.title(ofShared: card.parent) ?? "None").lineLimit(1)
                    }
                    .loomMenu()
                    .controlSize(.small)
                }
                PropertyRow("Space", symbol: "folder", isLast: true) {
                    Menu {
                        Button("None") { Task { await model.editShared(card.id, ["repo": .null]) } }
                        ForEach(model.shell.spaces) { space in
                            Button(space.name) { Task { await model.editShared(card.id, ["repo": .string(space.key)]) } }
                        }
                    } label: {
                        Text(model.shell.spaces.first { $0.holds(card.repo) }?.name ?? card.repo ?? "None").lineLimit(1)
                    }
                    .loomMenu()
                    .controlSize(.small)
                }
            }
        }

        ContentGroup {
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("Description").font(.subheadline.weight(.semibold))
                    Spacer()
                    if notes != card.body {
                        Button("Save") { Task { await model.editShared(card.id, ["body": .string(notes)]) } }
                            .loomButton(prominent: true)
                            .controlSize(.small)
                    }
                }
                TextEditor(text: $notes)
                    .font(.body)
                    .scrollContentBackground(.hidden)
                    .frame(minHeight: 90)
            }
            .padding(12)
        }
        .onChange(of: card.id, initial: true) { _, _ in notes = card.body }
        .onChange(of: card.body) { old, new in if notes == old { notes = new } }

        LinksGroup(model: model, card: card)

        ContentGroup {
            VStack(alignment: .leading, spacing: 8) {
                Text("Comments").font(.subheadline.weight(.semibold))
                ForEach(card.comments ?? []) { comment in
                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text(comment.author).font(.caption.weight(.semibold))
                            Spacer()
                            Text(comment.at.shortTime).font(.caption).foregroundStyle(.secondary)
                        }
                        Text(comment.body).textSelection(.enabled)
                    }
                    Divider()
                }
                HStack(alignment: .bottom) {
                    TextField("Add a comment", text: $comment, axis: .vertical)
                        .textFieldStyle(.plain)
                        .lineLimit(1...5)
                        .onSubmit(send)
                    Button("Send", action: send)
                        .loomButton(prominent: true)
                        .controlSize(.small)
                        .disabled(comment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            .padding(12)
        }

        HStack {
            if card.archivedAt == nil {
                Button("Archive") { Task { await model.setArchived(card.id, true) } }.loomButton()
            } else {
                Button("Restore") { Task { await model.setArchived(card.id, false) } }.loomButton(prominent: true)
            }
            Spacer()
            ShareLink(item: card.link).loomButton()
        }
        .controlSize(.small)
        .task { await model.loadTeammates() }
    }

    private func send() {
        let text = comment
        Task {
            if await model.comment(on: card.id, text: text) { comment = "" }
        }
    }

    private var labels: some View {
        HStack(spacing: 6) {
            if card.labels.isEmpty {
                Text("None").foregroundStyle(.secondary)
            } else {
                FlowLayout(spacing: 4) { ForEach(card.labels, id: \.self) { LabelChip(label: $0) } }
            }
            Menu {
                ForEach(Array(Set(model.allLabels + card.labels)).sorted(), id: \.self) { label in
                    Toggle(label, isOn: Binding(
                        get: { card.labels.contains(label) },
                        set: { _ in Task { await model.toggleLabel(label, on: item) } }
                    ))
                }
            } label: {
                Image(systemName: "plus").font(.system(size: 10, weight: .semibold))
            }
            .loomMenu(circle: true)
            .controlSize(.small)
            .help("Add or remove labels")
            TextField("New", text: $newLabel)
                .textFieldStyle(.plain)
                .frame(width: 50)
                .onSubmit {
                    let label = newLabel.trimmingCharacters(in: .whitespaces).lowercased()
                    newLabel = ""
                    guard !label.isEmpty, !card.labels.contains(label) else { return }
                    Task { await model.editShared(card.id, ["labels": .strings(card.labels + [label])]) }
                }
        }
        .padding(.vertical, 6)
    }
}

/// What the item links to: its module and parts, the agent items carrying it out (with their PRs, CI, review,
/// evidence and handoff notes on this Mac), and the parts on other laptops.
private struct LinksGroup: View {
    let model: TodayModel
    let card: SharedCard

    var body: some View {
        let children = model.shared.filter { $0.parent == card.id }
        ContentGroup {
            VStack(alignment: .leading, spacing: 8) {
                Text("Links").font(.subheadline.weight(.semibold))
                if let parent = card.parent, let title = model.title(ofShared: parent) {
                    LinkRow(symbol: "shippingbox", title: "Part of \(title)") { model.select(.shared(parent)) }
                }
                ForEach(children) { child in
                    LinkRow(symbol: "square.stack", title: child.title, detail: child.stage.words) { model.select(.shared(child.id)) }
                }
                ForEach(model.shell.links) { link in
                    LinkedWorkView(model: model, link: link)
                }
                let local = Set(model.shell.links.map(\.id))
                ForEach(Array(card.parts.enumerated()), id: \.offset) { entry in
                    let part = entry.element
                    if !local.contains(part.link.localID) {
                        Label("\(part.link.localID) · \(part.stage.words) · another laptop", systemImage: "cpu")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                }
                if card.parent == nil && children.isEmpty && card.parts.isEmpty && model.shell.links.isEmpty {
                    Text("No agent items or parts yet. Its stage moves once an agent item linked to it has facts.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(12)
        }
    }
}

private struct LinkedWorkView: View {
    let model: TodayModel
    let link: LinkedWork

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            LinkRow(symbol: "cpu", title: "\(link.id) · \(link.title)", detail: link.stage.words) {
                model.page = .agents
                model.select(.agent(link.id))
            }
            Facts(prs: link.prs, evidence: link.evidence, handoff: link.handoff)
                .padding(.leading, 22)
        }
    }
}

/// PRs with CI and review, evidence and the handoff note.
private struct Facts: View {
    let prs: [PullRequestInfo]
    let evidence: [EvidenceInfo]
    let handoff: HandoffNote?

    var body: some View {
        ForEach(prs) { pr in
            Link(destination: pr.url) {
                HStack(spacing: 6) {
                    Image(systemName: "arrow.triangle.pull")
                    Text("#\(pr.number)").monospacedDigit()
                    Text(pr.title ?? pr.repo).lineLimit(1)
                    Spacer(minLength: 4)
                    CIDot(state: pr.ci)
                    Text(pr.state.words).foregroundStyle(.secondary)
                }
                .font(.callout)
            }
            .help("CI \(pr.ci.words) · review \(pr.review.words)")
            if pr.review != "none" {
                Label("Review: \(pr.review.words)", systemImage: "checkmark.bubble")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        ForEach(evidence) { item in
            Label {
                Text("\(item.kind.words)\(item.reference.map { " · \($0)" } ?? "")").lineLimit(1)
            } icon: {
                Image(systemName: item.ok ? "checkmark.seal" : "xmark.seal").foregroundStyle(item.ok ? .green : .red)
            }
            .font(.caption)
            .help(item.body)
        }
        if let handoff {
            VStack(alignment: .leading, spacing: 2) {
                Label("Handoff · \(handoff.updatedBy) · \(handoff.updatedAt.shortTime)", systemImage: "arrow.right.doc.on.clipboard")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text(handoff.body).font(.callout).textSelection(.enabled)
            }
        }
    }
}

private struct LinkRow: View {
    let symbol: String
    let title: String
    var detail: String?
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: symbol).frame(width: 16)
                Text(title).lineLimit(1)
                Spacer(minLength: 4)
                if let detail { Text(detail).foregroundStyle(.secondary) }
            }
            .font(.callout)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: Agent item

private struct AgentDetails: View {
    let model: TodayModel
    let detail: AgentDetail

    var body: some View {
        let work = detail.detail.work
        let item = model.agentItems.first { $0.id == work.id }
        ContentGroup {
            VStack(alignment: .leading, spacing: 8) {
                if let item {
                    Breadcrumb(model: model, item: item, link: nil)
                    TitleLine(model: model, item: item)
                } else {
                    Text(work.id).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    Text(work.title).font(.title3.weight(.semibold))
                }
            }
            .padding(12)
        }
        ContentGroup {
            VStack(spacing: 0) {
                PropertyRow("Stage", symbol: "circle.dashed") { StageBadge(stage: work.stage) }
                if let item {
                    PropertyRow("Plan", symbol: "calendar") { PlanPicker(model: model, item: item) }
                }
                PropertyRow("Areas", symbol: "tag", wraps: true) {
                    let areas = work.areas ?? []
                    if areas.isEmpty { Text("None").foregroundStyle(.secondary) } else {
                        FlowLayout(spacing: 4) { ForEach(areas, id: \.self) { LabelChip(label: $0) } }
                    }
                }
                PropertyRow("Repo", symbol: "folder") { Text(work.repo ?? "None").foregroundStyle(.secondary) }
                PropertyRow("Shared item", symbol: "square.grid.2x2", isLast: true) {
                    if let id = detail.sharedID, let title = model.title(ofShared: id) {
                        Button(title) {
                            model.page = .board
                            model.select(.shared(id))
                        }
                        .buttonStyle(.link)
                        .lineLimit(1)
                    } else {
                        Text("Not linked").foregroundStyle(.secondary)
                    }
                }
            }
        }
        if let body = work.body, !body.isEmpty {
            ContentGroup {
                Text(body).textSelection(.enabled).padding(12)
            }
        }
        ContentGroup {
            VStack(alignment: .leading, spacing: 8) {
                Text("Links").font(.subheadline.weight(.semibold))
                if let parent = work.parentID {
                    LinkRow(symbol: "shippingbox", title: "Part of \(parent)") { model.select(.agent(parent)) }
                }
                ForEach(detail.detail.children) { child in
                    LinkRow(symbol: "square.stack", title: "\(child.id) · \(child.title)", detail: child.stage.words) {
                        model.select(.agent(child.id))
                    }
                }
                Facts(prs: detail.detail.prs, evidence: detail.detail.evidence, handoff: detail.handoff)
                if detail.detail.prs.isEmpty && detail.detail.evidence.isEmpty && detail.handoff == nil && detail.detail.children.isEmpty {
                    Text("No PRs, evidence or handoff note yet.").font(.callout).foregroundStyle(.secondary)
                }
            }
            .padding(12)
        }
        if !detail.detail.comments.isEmpty {
            ContentGroup {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Comments").font(.subheadline.weight(.semibold))
                    ForEach(detail.detail.comments) { comment in
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                Text(comment.actorID).font(.caption.weight(.semibold))
                                Spacer()
                                Text(comment.createdAt.shortTime).font(.caption).foregroundStyle(.secondary)
                            }
                            Text(comment.body).textSelection(.enabled)
                        }
                    }
                }
                .padding(12)
            }
        }
    }
}

// MARK: Parts shared by both

/// The space, the id and a copy button above the title.
private struct Breadcrumb: View {
    let model: TodayModel
    let item: BoardItem
    let link: String?

    var body: some View {
        HStack(spacing: 6) {
            if let space = model.shell.spaces.first(where: { $0.holds(item.repo) }) {
                Text(space.name)
                Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(.tertiary)
            }
            Text(item.shortID).monospacedDigit()
            Spacer()
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(link ?? item.id, forType: .string)
            } label: {
                Image(systemName: "doc.on.doc")
            }
            .loomButton(circle: true)
            .controlSize(.mini)
            .help(link == nil ? "Copy ID" : "Copy Link")
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(.secondary)
    }
}

/// The title, renamed in place with a double-click or ⇧⌘R.
private struct TitleLine: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        if model.shell.renaming == item.selection {
            TitleField(title: item.title, font: .title3.weight(.semibold)) { title in
                if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
            }
        } else {
            HStack(alignment: .firstTextBaseline) {
                Text(item.title)
                    .font(.title3.weight(.semibold))
                    .textSelection(.enabled)
                    .onTapGesture(count: 2) { model.shell.renaming = item.selection }
                Spacer(minLength: 4)
                Button {
                    model.shell.renaming = item.selection
                } label: {
                    Image(systemName: "pencil")
                }
                .buttonStyle(.borderless)
                .help("Rename (⇧⌘R)")
            }
        }
    }
}

private struct PlanPicker: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        Menu {
            ForEach(Lane.allCases) { lane in
                Button(lane.title) { Task { await model.move(item, to: lane, before: nil) } }
                    .disabled(lane == item.lane)
            }
        } label: {
            Label(item.lane.title, systemImage: item.lane.symbol)
        }
        .loomMenu()
        .controlSize(.small)
        .help("Plan: moves the item between lanes (⌘] and ⌘[); its stage stays what the facts say")
    }
}

/// Every change, newest first: what changed, from what, to what, who and when.
private struct HistoryList: View {
    let changes: [FieldChange]

    var body: some View {
        if changes.isEmpty {
            ContentUnavailableView("No changes yet", systemImage: "clock.arrow.circlepath",
                                   description: Text("Edits, plan moves and stage changes show here."))
                .padding(.top, 40)
        } else {
            LazyVStack(spacing: 8) {
                ForEach(Array(changes.enumerated()), id: \.offset) { _, change in
                    ContentGroup { ChangeRow(change: change) }
                }
            }
        }
    }
}

private struct ChangeRow: View {
    let change: FieldChange

    private var symbol: String {
        switch change.field {
        case "title": "textformat"
        case "body", "body_md": "text.alignleft"
        case "stage": "circle.dashed"
        case "horizon", "plan": "calendar"
        case "rank": "arrow.up.arrow.down"
        case "assignee", "accountable_id": "person"
        case "labels", "areas": "tag"
        case "parent", "parent_id": "shippingbox"
        case "repo": "folder"
        case "archived": "archivebox"
        default: "pencil"
        }
    }

    private var title: String {
        switch change.field {
        case "body", "body_md": "Description"
        case "horizon": "Plan"
        case "rank": "Order"
        case "parent", "parent_id": "Module"
        case "repo": "Space"
        default: change.field.words.capitalized
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: symbol).foregroundStyle(.secondary).frame(width: 16)
                Text(title).font(.subheadline.weight(.semibold))
                Spacer()
                Text(change.at.shortTime).font(.caption).foregroundStyle(.secondary)
            }
            VStack(alignment: .leading, spacing: 3) {
                value(change.old.label, isOld: true)
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Image(systemName: "arrow.turn.down.right").font(.caption).foregroundStyle(.tertiary)
                    value(change.new.label, isOld: false)
                }
            }
            .font(.callout)
            Text(change.actor).font(.caption).foregroundStyle(.secondary)
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func value(_ text: String, isOld: Bool) -> some View {
        let empty = text.isEmpty || text == "—"
        return Text(empty ? "None" : text.words)
            .lineLimit(change.field.hasPrefix("body") ? 4 : 2)
            .foregroundStyle(isOld ? .secondary : .primary)
            .strikethrough(isOld && !empty, color: .secondary)
            .italic(empty)
    }
}

/// A property line: icon and name on the left, its control on the right.
private struct PropertyRow<Control: View>: View {
    let title: String
    let symbol: String
    var isLast = false
    var wraps = false
    @ViewBuilder let control: () -> Control

    init(_ title: String, symbol: String, isLast: Bool = false, wraps: Bool = false, @ViewBuilder control: @escaping () -> Control) {
        self.title = title
        self.symbol = symbol
        self.isLast = isLast
        self.wraps = wraps
        self.control = control
    }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: symbol).foregroundStyle(.secondary).frame(width: 18)
            Text(title).fixedSize(horizontal: wraps, vertical: false)
            Spacer(minLength: 8)
            control().fixedSize(horizontal: !wraps, vertical: true)
        }
        .padding(.horizontal, 12)
        .frame(minHeight: 38)
        .overlay(alignment: .bottom) {
            if !isLast { Divider().padding(.leading, 38) }
        }
    }
}

extension String {
    /// A loom timestamp as a short date and time.
    var shortTime: String {
        loomDate?.formatted(date: .abbreviated, time: .shortened) ?? self
    }
}
