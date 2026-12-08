import SwiftUI

struct WorkspaceView: View {
    @Bindable var model: TodayModel

    private var page: Binding<TodayModel.Page?> {
        Binding(get: { model.page }, set: { if let page = $0 { model.page = page } })
    }

    var body: some View {
        NavigationSplitView {
            List(selection: page) {
                ForEach(TodayModel.Page.allCases, id: \.self) { item in
                    Label(item.rawValue, systemImage: item.symbol).tag(item)
                }
            }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 155, ideal: 180)
        } detail: {
            HStack(spacing: 0) {
                switch model.page {
                case .today:
                    TodayView(model: model)
                case .shared:
                    SharedBoardView(model: model)
                case .agent:
                    AgentBoardView(model: model)
                }
                if model.selection != nil {
                    Divider()
                    ItemPanel(model: model)
                }
            }
            .toolbar {
                ToolbarItemGroup {
                    Button { model.search = true } label: { Label("Search", systemImage: "magnifyingglass") }
                    Button { model.create = true } label: { Label("New item", systemImage: "plus") }
                }
            }
        }
        .sheet(isPresented: $model.search) { SearchPalette(model: model) }
        .sheet(isPresented: $model.create) { NewItemView(model: model) }
        .safeAreaInset(edge: .bottom) {
            if let error = model.error, model.snapshot != nil {
                HStack {
                    Label(error, systemImage: "exclamationmark.circle")
                    Spacer()
                    Button("Dismiss") { model.error = nil }
                }
                .padding(10)
                .background(.bar)
            }
        }
        .onOpenURL { url in
            guard url.scheme == "loom", url.host == "item",
                  let id = url.pathComponents.last, id.hasPrefix("shared:") else { return }
            Task {
                await model.reloadShared()
                model.page = .shared
                model.select(.shared(id))
            }
        }
        // Done today ends at local midnight even while the window stays open.
        .onReceive(NotificationCenter.default.publisher(for: .NSCalendarDayChanged)) { _ in
            Task { await model.refresh() }
        }
        .task { await model.watch() }
    }
}

/// Agent work still going, grouped by its stage (from facts), newest first; Done shows the finished items.
private struct AgentBoardView: View {
    let model: TodayModel

    private static let stages = ["planned", "building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod", "cancelled"]

    private struct StageGroup: Identifiable {
        let stage: String
        let cards: [AgentCard]
        var id: String { stage }
    }

    private var groups: [StageGroup] {
        let unknown = Set(model.agents.map(\.stage)).subtracting(Self.stages).sorted()
        var groups: [StageGroup] = []
        for stage in Self.stages + unknown {
            let cards = model.agents.filter { $0.stage == stage }
            if !cards.isEmpty { groups.append(StageGroup(stage: stage, cards: cards)) }
        }
        return groups
    }

    private var emptyTitle: String {
        model.agentFilter == .active ? "No agent work in progress" : "Nothing finished yet"
    }

    private var filter: Binding<TodayModel.AgentFilter> {
        Binding(get: { model.agentFilter }, set: { model.showAgents($0) })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Picker("Show", selection: filter) {
                    Text("Active").tag(TodayModel.AgentFilter.active)
                    Text("Done").tag(TodayModel.AgentFilter.done)
                }
                .labelsHidden()
                .pickerStyle(.segmented)
                .frame(width: 170)
                Spacer()
                Text("\(model.agents.count) items").foregroundStyle(.secondary)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            Divider()
            if model.agents.isEmpty {
                ContentUnavailableView(emptyTitle, systemImage: "cpu")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 18) {
                        ForEach(groups) { group in
                            VStack(alignment: .leading, spacing: 2) {
                                SectionHeading(title: group.stage.words.capitalized, count: group.cards.count)
                                ForEach(group.cards) { card in AgentRow(card: card, model: model) }
                            }
                        }
                    }
                    .padding(16)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .navigationTitle("Agent board")
    }
}

private struct NewItemView: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var title = ""
    @State private var notes = ""
    @State private var assignee = ""
    @State private var parent = ""
    @State private var horizon = "now"
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("New shared item").font(.headline)
            TextField("Title", text: $title).focused($focused)
            Picker("Assignee", selection: $assignee) {
                Text("Nobody").tag("")
                ForEach(model.teammates) { person in Text(person.label).tag(person.id) }
            }
            Picker("Parent", selection: $parent) {
                Text("None").tag("")
                ForEach(model.shared) { item in Text(item.title).tag(item.id) }
            }
            Picker("Plan", selection: $horizon) {
                Text("Now").tag("now")
                Text("Next").tag("next")
                Text("Later").tag("later")
            }
            .pickerStyle(.segmented)
            TextField("Description", text: $notes, axis: .vertical).lineLimit(3...8)
            if let error = model.error { Text(error).foregroundStyle(.secondary) }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Create") {
                    Task {
                        let created = await model.newItem(
                            title: title, body: notes,
                            assignee: assignee.isEmpty ? nil : assignee,
                            parent: parent.isEmpty ? nil : parent,
                            horizon: horizon
                        )
                        if created { dismiss() }
                    }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || model.isActing)
            }
        }
        .padding(20)
        .frame(width: 440)
        .onAppear { focused = true }
        .task { await model.loadTeammates() }
    }
}
