import SwiftUI

struct WorkspaceView: View {
    @Bindable var model: TodayModel

    var body: some View {
        NavigationSplitView {
            List {
                Button { model.page = .today } label: { Label("Today", systemImage: "sun.max") }
                Button { model.page = .shared } label: { Label("Shared board", systemImage: "square.grid.2x2") }
            }
            .buttonStyle(.plain)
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
                    List(model.agents) { item in AgentRow(card: item, select: model.select) }
                        .navigationTitle("Agent board")
                }
                if model.selection != nil {
                    Divider()
                    ItemPanel(model: model)
                }
            }
            .toolbar {
                ToolbarItemGroup {
                    Button { model.page = model.page == .agent ? .today : .agent } label: {
                        Label("Agent board", systemImage: "cpu")
                    }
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
        .task { await model.watch() }
    }
}

private struct NewItemView: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var title = ""
    @State private var notes = ""
    @State private var assignee = ""
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("New shared item").font(.headline)
            TextField("Title", text: $title).focused($focused)
            TextField("Assignee", text: $assignee)
            TextField("Description", text: $notes, axis: .vertical).lineLimit(3...8)
            if let error = model.error { Text(error).foregroundStyle(.secondary) }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Create") {
                    Task { if await model.newItem(title: title, body: notes, assignee: assignee) { dismiss() } }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || model.isActing)
            }
        }
        .padding(20)
        .frame(width: 420)
        .onAppear { focused = true }
    }
}
