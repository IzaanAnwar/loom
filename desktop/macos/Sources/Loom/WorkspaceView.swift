import SwiftUI

/// The window: the sidebar, the page beside it, and the open item in a panel on the right, all drawn by the app in one
/// row under a transparent title bar. The sidebar and the panel slide in and out and keep the widths they are
/// dragged to; ⌘K lays the search palette over everything.
struct WorkspaceView: View {
    @Bindable var model: TodayModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @AppStorage(SettingKey.sidebarWidth) private var sidebarWidth = 236.0
    @AppStorage(SettingKey.panelWidth) private var panelWidth = 372.0

    @State private var width: CGFloat = 1280

    private var shell: Shell { model.shell }
    private var panelShown: Bool { model.selection != nil || model.shownPlan != nil }
    /// In a narrow window the panel floats over the page's right edge instead of taking room from it.
    private var panelFloats: Bool { width - (shell.sidebarShown ? sidebarWidth : 0) - panelWidth < 420 }

    var body: some View {
        // The window's own width, whatever the columns would like: it decides whether the panel floats.
        GeometryReader { window in
            columns
                .frame(width: window.size.width, height: window.size.height)
                .onChange(of: window.size.width, initial: true) { _, value in width = value }
        }
        .background(Ink.window)
        .overlay { SearchPalette(model: model) }
        .overlay(alignment: .bottom) { ActionResult(model: model) }
        .background(WindowChrome(shell: shell))
        .ignoresSafeArea()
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

    private var columns: some View {
        HStack(spacing: 0) {
            if shell.sidebarShown {
                SidebarView(model: model)
                    .frame(width: sidebarWidth)
                    .overlay(alignment: .trailing) {
                        Rectangle().fill(Ink.line).frame(width: 1)
                            .overlay { ResizeHandle(width: $sidebarWidth, range: 200...320, growsRight: true) }
                    }
                    .transition(.move(edge: .leading))
            }
            page
                .frame(minWidth: 420, maxWidth: .infinity, maxHeight: .infinity)
                .environment(\.barLead, BarLead(showsSidebarButton: !shell.sidebarShown,
                                                trafficLights: shell.fullScreen ? 0 : 66,
                                                toggleSidebar: { model.toggleSidebar() }))
            if panelShown && !panelFloats { panel }
        }
        .overlay(alignment: .trailing) {
            if panelShown && panelFloats { panel.compositingGroup().shadow(color: .black.opacity(0.18), radius: 20) }
        }
        .motion(Motion.panel, value: panelShown)
        .motion(Motion.sidebar, value: shell.sidebarShown)
    }

    private var panel: some View {
        ItemPanelColumn(model: model)
            .frame(width: panelWidth)
            .overlay(alignment: .leading) {
                Rectangle().fill(Ink.line).frame(width: 1)
                    .overlay { ResizeHandle(width: $panelWidth, range: 320...560, growsRight: false) }
            }
            .transition(.move(edge: .trailing))
    }

    /// The page showing. A new one rises into place as the old one fades out.
    private var page: some View {
        ZStack {
            model.page.view(model: model)
                .id(model.page == .agent ? "agent:\(model.shownAgent ?? "")" : model.page.rawValue)
                .transition(.pageEnter)
        }
        .motion(Motion.page, value: model.page == .agent ? "agent:\(model.shownAgent ?? "")" : model.page.rawValue)
        .overlay(alignment: .topTrailing) {
            if let hidden = model.snapshot?.hidden, hidden["reason"].string == "agent_session" {
                OpenedByAgent(session: hidden["session"].string ?? "an agent").padding(.top, 14).padding(.trailing, 16)
            }
        }
        .clipped()
    }
}

/// The item panel: the open item; another item cross-fades in while the panel stays where it is.
private struct ItemPanelColumn: View {
    let model: TodayModel

    var body: some View {
        ZStack {
            if let selection = model.selection {
                ItemDetail(model: model, selection: selection, isPanel: true)
                    .id(selection)
                    .transition(.opacity)
            } else if let plan = model.shownPlan {
                PlanPanel(model: model, ask: model.snapshot?.cards.first { $0["id"].string == plan }.map(Ask.init) ?? Ask(card: .null))
                    .id(plan)
                    .transition(.opacity)
            }
        }
        .animation(Motion.swap, value: "\(String(describing: model.selection))|\(model.shownPlan ?? "")")
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Ink.window)
    }
}

/// In a window an agent session opened: says so on every page.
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
        ZStack {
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
        .motion(Motion.panel, value: model.failure?.text ?? model.notice ?? (model.snapshot != nil ? model.error : nil))
    }
}

/// One line of feedback on a raised card at the foot of the window, with a way to dismiss it. It rises in and fades
/// out.
struct FloatingNote: View {
    let text: String
    let isError: Bool
    let dismiss: () -> Void

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 11, style: .continuous)
        HStack(spacing: 10) {
            Image(systemName: isError ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                .foregroundStyle(isError ? Ink.bad : Ink.ok)
            Text(text).foregroundStyle(Ink.label).lineLimit(4).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            IconButton("xmark", help: "Dismiss", action: dismiss).padding(.trailing, -6)
        }
        .font(TextStyle.body)
        .padding(.leading, 14)
        .padding(.trailing, 10)
        .padding(.vertical, 6)
        .frame(minHeight: 42)
        .frame(maxWidth: 560)
        .fixedSize(horizontal: false, vertical: true)
        .background(shape.fill(Ink.card).shadow(color: .black.opacity(0.16), radius: 18, y: 8))
        .overlay(shape.strokeBorder(Ink.line))
        .padding(26)
        .transition(.asymmetric(insertion: .opacity.combined(with: .offset(y: 18)), removal: .opacity))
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
