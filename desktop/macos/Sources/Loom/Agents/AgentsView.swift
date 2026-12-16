// CER-850: Agents. This laptop's agent work in columns that follow facts (runs, PRs, CI and merges), read-only;
// the live sessions on top with their health; and the sessions, runs, locks and capacity under Sessions.
import AppKit
import SwiftUI

struct AgentsView: View {
    let model: TodayModel
    @State private var tab = Tab.work

    enum Tab: String, CaseIterable, Hashable {
        case work = "Work"
        case sessions = "Sessions"
    }

    var body: some View {
        VStack(spacing: 0) {
            PageToolbar(model: model, title: "Agents", subtitle: "This Mac") {
                Segments(selection: $tab, options: Tab.allCases.map { ($0, $0.rawValue) })
                Spacer(minLength: 8)
                if let builders = model.builders, let limit = builders.limit {
                    Text("\(builders.load) of \(limit) builder slots in use")
                        .font(TextStyle.caption).monospacedDigit()
                        .foregroundStyle(builders.full ? Ink.ask : Ink.tertiary)
                }
                if tab == .work {
                    Button {
                        model.showAgents(model.agentFilter == .done ? .active : .done)
                    } label: {
                        PillLabel(title: model.agentFilter == .done ? "Done" : "Done today", symbol: model.agentFilter == .done ? "xmark" : nil,
                                  isOn: model.agentFilter == .done)
                    }
                    .buttonStyle(PressStyle())
                    .help(model.agentFilter == .done ? "Back to the work in flight" : "Show the finished items")
                }
                PanelToggle(model: model)
            }
            switch tab {
            case .work: AgentWork(model: model)
            case .sessions: AgentsPage(model: model)
            }
        }
        .background(Ink.window)
    }
}

/// The work: the live-session strip, the rule, then the fact columns (or the finished list).
private struct AgentWork: View {
    let model: TodayModel

    private var items: [AgentCard] { model.agents.filter { model.shell.inSpace(BoardItem($0)) } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if !model.liveSessions.isEmpty { SessionStrip(model: model) }
                if model.agentFilter == .done {
                    FinishedAgents(model: model, items: items)
                } else if items.isEmpty {
                    ContentUnavailableView("No agent work in flight", systemImage: "terminal",
                                           description: Text("Items your sessions work on show here, in columns that follow their facts."))
                        .frame(maxWidth: .infinity, minHeight: 280)
                } else {
                    Label("Columns follow facts: runs, PRs, CI and merges. Nothing here moves by drag.", systemImage: "info.circle")
                        .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                    FactColumns(model: model, items: items)
                }
            }
            .padding(.horizontal, Gap.xl)
            .padding(.vertical, 16)
        }
    }
}

/// The live sessions, each with its health and what it is on; the ones waiting or quiet come first.
private struct SessionStrip: View {
    let model: TodayModel

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 10) {
                ForEach(model.liveSessions) { session in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 6) {
                            HealthDot(word: session.state)
                            Text(session.name).font(TextStyle.headline).foregroundStyle(Ink.label).lineLimit(1)
                            Spacer(minLength: 6)
                            Text(Self.words(session)).font(TextStyle.caption)
                                .foregroundStyle(session.state == "working" ? Ink.tertiary : Ink.ask)
                        }
                        Text(session.work?.title ?? "No item").font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(1)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .frame(width: 220, alignment: .leading)
                    .surface()
                    .contentShape(Rectangle())
                    .onTapGesture { if let work = session.work { model.select(.agent(work.id)) } }
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isButton)
                }
            }
            .padding(1)
        }
        .scrollIndicators(.never)
        .accessibilityLabel("Live sessions")
    }

    static func words(_ session: AgentBoard.LiveSession) -> String {
        switch session.state {
        case "waits": "waits on you"
        case "quiet": "quiet \(session.minutes) min"
        default: session.minutes < 1 ? "working · now" : "working · \(session.minutes) min"
        }
    }
}

/// Waiting on you, Building, In review, and Merged waiting to ship: each item in the column its facts put it in.
private struct FactColumns: View {
    let model: TodayModel
    let items: [AgentCard]
    @State private var showsAllMerged = false

    private var columns: [(title: String, cards: [AgentCard])] {
        let waiting = items.filter { $0.ask != nil }
        let rest = items.filter { $0.ask == nil }
        return [
            ("Waiting on you", waiting),
            ("Building", rest.filter { !["in_pr", "merged", "on_qa", "qa_verified", "in_prod"].contains($0.stage) }),
            ("In review", rest.filter { $0.stage == "in_pr" }),
            ("Merged, waiting to ship", rest.filter { ["merged", "on_qa", "qa_verified"].contains($0.stage) }),
        ]
    }

    var body: some View {
        HStack(alignment: .top, spacing: Board.laneSpacing) {
            ForEach(columns, id: \.title) { column in
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Text(column.title).font(TextStyle.headline).foregroundStyle(Ink.label)
                        Text("\(column.cards.count)").font(.system(size: 13, weight: .medium)).monospacedDigit().foregroundStyle(Ink.tertiary)
                    }
                    .padding(.horizontal, 4)
                    .accessibilityAddTraits(.isHeader)
                    let merged = column.title.hasPrefix("Merged")
                    let shown = merged && !showsAllMerged ? Array(column.cards.prefix(3)) : column.cards
                    ForEach(shown) { card in AgentWorkCard(model: model, card: card, merged: merged) }
                    if column.cards.isEmpty {
                        Text(column.title == "Waiting on you" ? "Nothing waits on you." : "None")
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 4)
                    }
                    if merged && column.cards.count > 3 {
                        Button {
                            withAnimation(.easeOut(duration: 0.2)) { showsAllMerged.toggle() }
                        } label: {
                            HStack {
                                Text(showsAllMerged ? "Show less" : "\(column.cards.count - 3) more")
                                Spacer()
                                Image(systemName: showsAllMerged ? "chevron.up" : "chevron.down").font(.system(size: 10, weight: .semibold))
                            }
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Ink.secondary)
                            .padding(.horizontal, 10)
                            .frame(height: 32)
                            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Ink.line))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(PressStyle())
                    }
                    if merged && !column.cards.isEmpty {
                        Text("They leave this column when a release takes them to QA or prod.")
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 4)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(minWidth: 220, maxWidth: .infinity, alignment: .topLeading)
                .accessibilityElement(children: .contain)
                .accessibilityLabel("\(column.title), \(column.cards.count)")
            }
        }
    }
}

/// One agent item: its id and session, its title, the shared item it carries out (or Link…), and its facts.
private struct AgentWorkCard: View {
    let model: TodayModel
    let card: AgentCard
    let merged: Bool
    @State private var linking = false
    @State private var messaging = false
    @State private var message = ""

    private var session: AgentBoard.LiveSession? {
        guard let name = card.health?.session else { return nil }
        return model.liveSessions.first { $0.name == name }
    }

    var body: some View {
        let isSelected = model.selection == .agent(card.id)
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 6) {
                Text(card.id).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                Spacer(minLength: 4)
                if merged, let pr = card.pr {
                    ToneChip("#\(pr.number)", tone: .merged)
                } else if let health = card.health {
                    HStack(spacing: 5) {
                        HealthDot(word: health.state)
                        Text(health.state == "quiet" ? "\(health.session), \(health.minutes) min" : health.session).lineLimit(1)
                    }
                    .font(TextStyle.caption)
                    .foregroundStyle(health.state == "working" ? Ink.secondary : Ink.ask)
                } else if !merged {
                    HStack(spacing: 5) { HealthDot(.off); Text("No session") }.font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                }
            }
            Text(card.title).font(TextStyle.headline).foregroundStyle(Ink.label).lineLimit(3)
                .frame(maxWidth: .infinity, alignment: .leading)
            if !merged { carriesOut }
            let chips = footChips
            if !chips.isEmpty || card.health?.state == "quiet" {
                FlowLayout(spacing: 6) {
                    ForEach(chips, id: \.0) { chip in ToneChip(chip.0, tone: chip.1) }
                    if card.health?.state == "quiet", let session {
                        Button("Message \(session.name)") { messaging = true }
                            .buttonStyle(.loom(.secondary, small: true))
                            .popover(isPresented: $messaging, arrowEdge: .bottom) { messageForm(session) }
                    }
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(CardSurface(style: .solid, isSelected: isSelected, isHovered: false))
        .contentShape(Rectangle())
        .onTapGesture { model.select(.agent(card.id)) }
        .simultaneousGesture(TapGesture(count: 2).onEnded { model.openWindow(.agent(card.id)) })
        .contextMenu { ItemMenu(model: model, item: BoardItem(card)) }
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { model.select(.agent(card.id)) }
    }

    private var footChips: [(String, Tone)] {
        var chips: [(String, Tone)] = []
        if !merged, let pr = card.pr { chips.append((pr.words, pr.tone)) }
        switch card.ask {
        case "merge_gate"?: chips.append(("Merge gate", .ask))
        case "gate"?: chips.append(("Gate", .ask))
        case "review"?: chips.append(("Review", .ask))
        case nil: break
        default: chips.append(("Decision", .ask))
        }
        return chips
    }

    @ViewBuilder
    private var carriesOut: some View {
        if let shared = card.sharedID {
            Button {
                model.page = .board
                model.select(.shared(shared))
            } label: {
                Text("\(model.title(ofShared: shared).map { "“\($0)”" } ?? "A shared item") on the shared board")
                    .lineLimit(1)
            }
            .buttonStyle(.plain)
            .font(TextStyle.caption)
            .foregroundStyle(Ink.tertiary)
            .help("Open the shared item it carries out")
        } else {
            HStack(spacing: 6) {
                Text("Not linked to a shared item").foregroundStyle(Ink.tertiary)
                Button("Link…") { linking = true }
                    .buttonStyle(.plain)
                    .foregroundStyle(Ink.accent)
                    .help("Link it to the shared item it carries out")
                    .popover(isPresented: $linking, arrowEdge: .bottom) { LinkPicker(model: model, card: card) { linking = false } }
            }
            .font(TextStyle.caption)
        }
    }

    private func messageForm(_ session: AgentBoard.LiveSession) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Message \(session.name)").font(TextStyle.headline)
            TextField("It reads this after its next step", text: $message, axis: .vertical).lineLimit(2...5).frame(width: 280)
            HStack {
                Spacer()
                Button("Cancel") { messaging = false }.buttonStyle(.loomSecondary).keyboardShortcut(.cancelAction)
                Button("Send") {
                    let text = message.trimmed
                    messaging = false
                    Task { if await model.act("session.message", ["id": .string(session.id), "text": .string(text)], done: "Sent to \(session.name)") { message = "" } }
                }
                .buttonStyle(.loomPrimary)
                .keyboardShortcut(.defaultAction)
                .disabled(message.trimmed.isEmpty)
            }
        }
        .padding(14)
    }
}

/// Picks the shared item an agent item carries out.
private struct LinkPicker: View {
    let model: TodayModel
    let card: AgentCard
    let done: () -> Void
    @State private var query = ""

    var body: some View {
        let open = model.shared.filter { $0.isOpen && $0.archivedAt == nil }
        let matches = query.isEmpty ? open : open.filter { $0.title.localizedCaseInsensitiveContains(query) }
        VStack(alignment: .leading, spacing: 8) {
            Text("Link \(card.id) to a shared item").font(TextStyle.headline)
            TextField("Search the shared board", text: $query).textFieldStyle(.roundedBorder)
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if matches.isEmpty {
                        Text(model.sharedError == nil ? "No shared item matches." : "Link this Mac to a hub to see the shared board.")
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(8)
                    }
                    ForEach(matches) { item in
                        ListRow(action: {
                            done()
                            Task { await model.act("agent.link", ["id": .string(card.id), "shared": .string(item.id)], done: "\(card.id) now carries out “\(item.title)”") }
                        }) {
                            Text(item.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                            Text(StageTrack.name(item.stage)).font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                        }
                    }
                }
            }
            .frame(height: 220)
        }
        .padding(14)
        .frame(width: 340)
    }
}

/// The finished items, newest first.
private struct FinishedAgents: View {
    let model: TodayModel
    let items: [AgentCard]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(items.map(BoardItem.init)) { item in
                ItemRow(model: model, item: item).contextMenu { ItemMenu(model: model, item: item) }
            }
            if items.isEmpty {
                Text("Nothing finished yet.").font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(12)
            }
        }
        .surface(Radius.group)
    }
}
