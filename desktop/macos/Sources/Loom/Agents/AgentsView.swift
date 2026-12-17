import AppKit
import SwiftUI

/// This Mac's agent work: the items in columns that follow facts (runs, PRs, CI and merges) with the live sessions on
/// top; the sessions and their runs; and what they share of this machine.
struct AgentsView: View {
    let model: TodayModel
    @State private var tab = Tab.work

    enum Tab: String, CaseIterable, Hashable {
        case work = "Work"
        case sessions = "Sessions"
        case coordination = "Coordination"
        case capacity = "Capacity"
    }

    var body: some View {
        ItemHost(model: model) {
            Group {
                switch tab {
                case .work: AgentWork(model: model)
                case .sessions: AgentTree(model: model)
                case .coordination: AgentsCoord(model: model)
                case .capacity: AgentsCapacity(model: model)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .navigationTitle("Agents")
        .navigationSubtitle(subtitle)
        .toolbar {
            ToolbarItemGroup {
                Segments(selection: $tab, options: Tab.allCases.map { ($0, $0.rawValue) })
                if tab == .work {
                    Picker("Show", selection: Binding(get: { model.agentFilter }, set: { model.showAgents($0) })) {
                        Text("In flight").tag(TodayModel.AgentFilter.active)
                        Text("Finished").tag(TodayModel.AgentFilter.done)
                    }
                    .pickerStyle(.menu)
                    .help("Show the work in flight or the finished items")
                    RepoPicker(model: model)
                }
            }
        }
    }

    private var subtitle: String {
        guard let builders = model.builders, let limit = builders.limit else { return "" }
        return builders.full ? "All \(limit) builder slots in use" : "\(builders.load) of \(limit) builder slots in use"
    }
}

/// The work: the live sessions, then the fact columns (or the finished list).
private struct AgentWork: View {
    let model: TodayModel

    private var items: [AgentCard] { model.agents.filter { model.shell.inSpace(BoardItem($0)) } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if !model.liveSessions.isEmpty { SessionStrip(model: model) }
                if model.agentsShown == .done {
                    FinishedAgents(model: model, items: items)
                } else if items.isEmpty {
                    ContentUnavailableView("No agent work in flight", systemImage: "terminal",
                                           description: Text("Items your sessions work on show here."))
                        .frame(maxWidth: .infinity, minHeight: 280)
                } else {
                    FactColumns(model: model, items: items)
                }
            }
            .padding(.horizontal, Gap.xl)
            .padding(.vertical, Gap.l)
        }
    }
}

/// The live sessions, each with its health and what it is on. One opens its item, or its chat in Room when it has none.
private struct SessionStrip: View {
    let model: TodayModel
    @State private var messaging: String?

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 10) {
                ForEach(model.liveSessions) { session in
                    Button {
                        if let work = session.work { model.select(.agent(work.id)) } else { model.showSession(session.id) }
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 6) {
                                HealthDot(word: session.state)
                                Text(session.name).font(TextStyle.headline).foregroundStyle(Ink.label).lineLimit(1)
                                Spacer(minLength: 6)
                                Text(Self.words(session)).font(TextStyle.caption)
                                    .foregroundStyle(session.state == "waits" ? Ink.ask : Ink.tertiary)
                            }
                            if let work = session.work {
                                Text(work.title).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(1)
                            } else {
                                Text("Between items").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 10)
                        .frame(width: 220, alignment: .leading)
                        .surface()
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(session.work.map { "Open \($0.id)" } ?? "Open \(session.name)’s chat")
                    .contextMenu {
                        Button("Message \(session.name)…") { messaging = session.id }
                        Button("Open Its Chat") { model.showSession(session.id) }
                    }
                    .popover(isPresented: Binding(get: { messaging == session.id }, set: { if !$0 { messaging = nil } }), arrowEdge: .bottom) {
                        SessionMessage(model: model, session: session) { messaging = nil }
                    }
                }
            }
            .padding(1)
        }
        .scrollIndicators(.never)
        .accessibilityLabel("Live sessions")
    }

    static func words(_ session: AgentBoard.LiveSession) -> String {
        switch session.state {
        case "waits": "Waits on you"
        case "quiet": "Quiet \(span(minutes: session.minutes))"
        default: "Working"
        }
    }
}

/// A message to one session; a refused one keeps what was typed.
private struct SessionMessage: View {
    let model: TodayModel
    let session: AgentBoard.LiveSession
    let close: () -> Void
    @State private var text = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Message \(session.name)").font(.headline)
            TextField("It reads this after its next step", text: $text, axis: .vertical).lineLimit(2...5).frame(width: 280)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: close).keyboardShortcut(.cancelAction)
                ActionButton("Send") {
                    if await model.act("session.message", ["id": .string(session.id), "text": .string(text.trimmed)], done: "Sent to \(session.name)") { close() }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(text.trimmed.isEmpty)
            }
        }
        .padding(14)
    }
}

/// Waiting on you, Building, In review, and Merged waiting to ship: each item in the column its facts put it in, with
/// what is only planned folded below.
private struct FactColumns: View {
    let model: TodayModel
    let items: [AgentCard]
    @State private var showsAllMerged = false
    @State private var showsPlanned = false
    @State private var width: CGFloat = 0

    private struct Column: Identifiable {
        let title: String
        let cards: [AgentCard]
        var isMerged = false
        var id: String { title }
    }

    private var columns: [Column] {
        let rest = items.filter { $0.ask == nil }
        return [
            Column(title: "Waiting on you", cards: items.filter { $0.ask != nil }),
            Column(title: "Building", cards: rest.filter { $0.stage == "building" }),
            Column(title: "In review", cards: rest.filter { $0.stage == "in_pr" }),
            Column(title: "Merged, waiting to ship", cards: rest.filter { ["merged", "on_qa", "qa_verified"].contains($0.stage) }, isMerged: true),
        ]
    }

    var body: some View {
        let planned = items.filter { $0.ask == nil && $0.stage == "planned" }
        VStack(alignment: .leading, spacing: 18) {
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(minimum: 150), spacing: Board.laneSpacing, alignment: .top), count: width < 700 ? 2 : 4),
                      alignment: .leading, spacing: 18) {
                ForEach(columns) { column in self.column(column) }
            }
            if !planned.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    more("Planned, not started", count: planned.count, isOpen: $showsPlanned)
                    if showsPlanned {
                        ForEach(planned.map(BoardItem.init)) { item in
                            ItemRow(model: model, item: item).contextMenu { ItemMenu(model: model, item: item) }
                        }
                    }
                }
                .surface(Radius.group)
            }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private func column(_ column: Column) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(column.title).font(TextStyle.headline).foregroundStyle(Ink.label).lineLimit(1)
                Text("\(column.cards.count)").font(.system(size: 13, weight: .medium)).monospacedDigit().foregroundStyle(Ink.tertiary)
            }
            .padding(.horizontal, 4)
            .accessibilityAddTraits(.isHeader)
            .help("Follows runs, PRs, CI and merges. Nothing here moves by drag.")
            ForEach(column.isMerged && !showsAllMerged ? Array(column.cards.prefix(3)) : column.cards) { card in
                AgentWorkCard(model: model, card: card, merged: column.isMerged)
            }
            if column.cards.isEmpty {
                Text("None").font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 4)
            }
            if column.isMerged && column.cards.count > 3 {
                more(showsAllMerged ? "Show fewer" : "\(column.cards.count - 3) more", isOpen: $showsAllMerged).surface(8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(column.title), \(column.cards.count)")
    }

    private func more(_ title: String, count: Int? = nil, isOpen: Binding<Bool>) -> some View {
        Button { isOpen.wrappedValue.toggle() } label: {
            HStack(spacing: 8) {
                Text(title)
                if let count { Text("\(count)").monospacedDigit().foregroundStyle(Ink.tertiary) }
                Spacer()
                Image(systemName: isOpen.wrappedValue ? "chevron.up" : "chevron.down").font(.system(size: 10, weight: .semibold))
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(Ink.secondary)
            .padding(.horizontal, 12)
            .frame(height: 34)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// One agent item: its id and session, its title, the shared item it carries out (or Link…), and its facts.
private struct AgentWorkCard: View {
    let model: TodayModel
    let card: AgentCard
    let merged: Bool
    @State private var linking = false
    @State private var messaging = false

    private var session: AgentBoard.LiveSession? {
        guard let name = card.health?.session else { return nil }
        return model.liveSessions.first { $0.name == name }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 6) {
                Text(card.id).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
                Spacer(minLength: 4)
                if merged, let pr = card.pr {
                    ToneChip("#\(pr.number)", tone: .merged)
                } else if let health = card.health {
                    HStack(spacing: 5) {
                        HealthDot(word: health.state)
                        Text(health.state == "quiet" ? "\(health.session), \(span(minutes: health.minutes))" : health.session).lineLimit(1)
                    }
                    .font(TextStyle.caption)
                    .foregroundStyle(health.state == "waits" ? Ink.ask : Ink.secondary)
                    .help(health.words)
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
                            .controlSize(.small)
                            .popover(isPresented: $messaging, arrowEdge: .bottom) {
                                SessionMessage(model: model, session: session) { messaging = false }
                            }
                    }
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(CardSurface(isSelected: model.selection == .agent(card.id)))
        .contentShape(Rectangle())
        // A tap, not a button: the card holds buttons of its own.
        .onTapGesture { model.select(.agent(card.id)) }
        .simultaneousGesture(TapGesture(count: 2).onEnded { model.openWindow(.agent(card.id)) })
        .contextMenu {
            ItemMenu(model: model, item: BoardItem(card))
            if card.sharedID == nil && !model.shared.isEmpty { Button("Link to a Shared Item…") { linking = true } }
        }
        .popover(isPresented: $linking, arrowEdge: .bottom) { LinkPicker(model: model, card: card) { linking = false } }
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
                let title = model.title(ofShared: shared)
                Label(title.flatMap { $0 == card.title ? nil : $0 } ?? "On the shared board", systemImage: "rectangle.split.3x1").lineLimit(1)
            }
            .buttonStyle(.plain)
            .font(TextStyle.caption)
            .foregroundStyle(Ink.tertiary)
            .help("Open the shared item it carries out")
        }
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
            Text("Link to a shared item").font(.headline)
            TextField("Search the shared board", text: $query).textFieldStyle(.roundedBorder)
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if matches.isEmpty {
                        Text("No shared item matches.")
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(8)
                    }
                    ForEach(matches) { item in
                        ListRow(action: {
                            done()
                            Task { await model.act("agent.link", ["id": .string(card.id), "shared": .string(item.id)], done: "Linked to “\(item.title)”") }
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
