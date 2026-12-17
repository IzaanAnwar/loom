import SwiftUI

/// The window: the places in the sidebar, the page beside it, and the selected item in the inspector. The toolbar
/// holds each page's own controls and the search field, whose results cover the page while there is a query.
struct WorkspaceView: View {
    @Bindable var model: TodayModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        @Bindable var shell = model.shell
        NavigationSplitView(columnVisibility: $shell.columns) {
            SidebarView(model: model)
                .navigationSplitViewColumnWidth(min: 190, ideal: 220, max: 320)
        } detail: {
            model.page.view(model: model)
                .frame(minWidth: 420, maxWidth: .infinity, maxHeight: .infinity)
                .overlay {
                    if !model.query.trimmed.isEmpty { SearchResults(model: model) }
                }
                .overlay(alignment: .bottom) { ActionResult(model: model) }
                .toolbar {
                    if let hidden = model.snapshot?.hidden, hidden["reason"].string == "agent_session" {
                        ToolbarItem(placement: .status) { OpenedByAgent(session: hidden["session"].string ?? "an agent") }
                    }
                }
                .searchable(text: $model.query, isPresented: $model.search, placement: .toolbar, prompt: "Search")
                // Last: outside it, the search field makes the page's toolbar show twice.
                .inspector(isPresented: Binding(get: { model.selection != nil }, set: { if !$0 { model.select(nil) } })) {
                    Group {
                        if let selection = model.selection { ItemDetail(model: model, selection: selection, isPanel: true).id(selection) }
                    }
                    .inspectorColumnWidth(min: 320, ideal: 380, max: 520)
                }
        }
        // The first click on the window, coming from another app, also works the control under it.
        .allowsWindowActivationEvents(true)
        .sheet(isPresented: $model.create) { NewItemView(model: model) }
        .onOpenURL { url in Task { await model.open(url) } }
        // Done today ends at local midnight even while the window stays open.
        .onReceive(NotificationCenter.default.publisher(for: .NSCalendarDayChanged)) { _ in
            Task { await model.refresh() }
        }
        .task { await model.watch() }
        .task(id: model.client != nil) { await model.loadTeammates() }
        .onChange(of: model.windowRequest) { _, request in
            guard let request else { return }
            model.windowRequest = nil
            switch request {
            case .agent(let id), .shared(let id): openWindow(id: "item", value: id)
            }
        }
        .onChange(of: model.settingsRequests) { openSettings() }
    }
}

/// In the toolbar of a window an agent session opened: says so on every page.
private struct OpenedByAgent: View {
    let session: String

    var body: some View {
        Label("Opened by \(session)", systemImage: "lock.fill")
            .labelStyle(.titleAndIcon)
            .foregroundStyle(Ink.ask)
            .padding(.horizontal, 8)
            .help("\(session) started this copy of Loom from a terminal. Your decisions are hidden here.")
    }
}

/// An item in its own window (⌘O, double-click, Open in Window): its full page.
struct ItemWindow: View {
    let model: TodayModel
    let id: String

    private var selection: TodayModel.Selection { id.hasPrefix("shared:") ? .shared(id) : .agent(id) }

    var body: some View {
        ItemDetail(model: model, selection: selection)
            .overlay(alignment: .bottom) { if model.failure?.on != id { ActionResult(model: model) } }
            .navigationTitle(model.title(ofShared: id) ?? model.agents.first { $0.id == id }?.title ?? "Item")
    }
}

/// What the last action did, for a few seconds, or why it failed, until it is dismissed. It floats over the page, so
/// nothing under it moves.
private struct ActionResult: View {
    let model: TodayModel

    var body: some View {
        Group {
            if let failure = model.failure, !model.showsInPlace(failure) {
                FloatingNote(text: failure.text, isError: true) { model.failure = nil }
            } else if let notice = model.notice {
                FloatingNote(text: notice, isError: false) { model.notice = nil }
                    .task(id: notice) {
                        try? await Task.sleep(for: .seconds(4))
                        if model.notice == notice { model.notice = nil }
                    }
            } else if model.snapshot != nil, let error = model.error {
                FloatingNote(text: "Not up to date: \(error)", isError: true) { model.error = nil }
            }
        }
        .animation(.easeOut(duration: 0.2), value: model.failure?.text ?? model.notice)
    }
}

/// One line of feedback on glass, with a way to dismiss it.
struct FloatingNote: View {
    let text: String
    let isError: Bool
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: isError ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                .foregroundStyle(isError ? Ink.bad : Ink.ok)
            Text(text).lineLimit(4).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            Button("Dismiss", systemImage: "xmark", action: dismiss)
                .labelStyle(.iconOnly).buttonStyle(.borderless).help("Dismiss")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: 560)
        .fixedSize(horizontal: false, vertical: true)
        .glassEffect(.regular, in: .rect(cornerRadius: 14))
        .padding(16)
        .transition(.opacity)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.updatesFrequently)
    }
}

/// A new item for the shared board.
struct NewItemView: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var title = ""
    @State private var notes = ""
    @State private var assignee = ""
    @State private var parent = ""
    @State private var horizon = Lane.now
    @State private var labels = ""
    @State private var failure: String?
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section {
                    TextField("Title", text: $title, prompt: Text("What should be different when it’s done")).focused($focused)
                    TextField("Description", text: $notes, prompt: Text("Why it matters"), axis: .vertical).lineLimit(3...8)
                }
                Section {
                    Picker("Plan", selection: $horizon) {
                        ForEach(Lane.allCases) { lane in Text(lane.title).tag(lane) }
                    }
                    .pickerStyle(.segmented)
                    Picker("Assignee", selection: $assignee) {
                        Text("No one").tag("")
                        ForEach(model.teammates) { person in Text(person.label).tag(person.id) }
                    }
                    Picker("Module", selection: $parent) {
                        Text("None").tag("")
                        ForEach(model.shared.filter { $0.isOpen && $0.archivedAt == nil }) { item in Text(item.title).tag(item.id) }
                    }
                    TextField("Labels", text: $labels, prompt: Text("docs, release"))
                    if let space = model.shell.space { LabeledContent("Repo", value: space.name) }
                }
                if let failure {
                    Label(failure, systemImage: "exclamationmark.circle.fill").foregroundStyle(Ink.bad)
                }
            }
            .formStyle(.grouped)
            .fixedSize(horizontal: false, vertical: true)
        }
        .frame(width: 480)
        .navigationTitle("New Shared Item")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel", role: .cancel) { dismiss() } }
            ToolbarItem(placement: .confirmationAction) {
                ActionButton("Create") { await create() }
                    .off(title.trimmed.isEmpty ? "Give it a title first" : nil)
            }
        }
        .onAppear { focused = true }
        .task { await model.loadTeammates() }
    }

    private func create() async {
        failure = await model.newItem(
            title: title, body: notes,
            assignee: assignee.nilIfEmpty, parent: parent.nilIfEmpty, horizon: horizon.rawValue,
            labels: labels.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        )
        if failure == nil { dismiss() }
    }
}

private extension TodayModel {
    /// Whether the open item or the page shows this failure on the thing it is about.
    func showsInPlace(_ failure: Failure) -> Bool {
        guard let id = failure.on else { return false }
        if selectedItem?.id == id { return true }
        guard [.today, .room].contains(page), let snapshot else { return false }
        return snapshot.cards.contains { $0["id"].string == id } || snapshot.asks.contains { $0.id == id }
    }
}
