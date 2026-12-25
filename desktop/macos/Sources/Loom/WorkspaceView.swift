import SwiftUI

/// The window: the sidebar, the page beside it, and the open item in a panel on the right, all drawn by the app in one
/// row under a transparent title bar. The sidebar and the panel slide in and out and keep the widths they are
/// dragged to; ⌘K lays the search palette over everything.
struct WorkspaceView: View {
    @Bindable var model: TodayModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @AppStorage(Preference.sidebarWidth.rawValue) private var sidebarWidth = Metrics.sidebar
    @AppStorage(Preference.panelWidth.rawValue) private var panelWidth = Metrics.panel
    /// Set a moment after the window opens: from then on a new page rises into place.
    @State private var settled = false

    private var shell: Shell { model.shell }
    private var panelShown: Bool { model.selection != nil || model.shownPlan != nil }
    /// The sidebar shows unless the panel needs its room in a narrow window; hiding it so is not saved.
    private func sidebarHere(in width: CGFloat) -> Bool { shell.sidebarShown && !(panelShown && width < Metrics.roomForSidebarAndPanel) }
    /// In a window too narrow even without the sidebar, the panel floats over the page's right edge.
    private func panelFloats(in width: CGFloat) -> Bool {
        width - (sidebarHere(in: width) ? sidebarWidth : 0) - panelWidth < Metrics.narrowestPage
    }

    var body: some View {
        // The window's own width, whatever the columns would like: it decides whether the panel floats.
        GeometryReader { window in
            // Whether the sidebar is on screen now, which a narrow window with the panel open can differ from the
            // setting: the controls read the same answer as the columns, in the same pass.
            let sidebar = sidebarHere(in: window.size.width)
            columns(sidebar: sidebar, floating: panelFloats(in: window.size.width))
                .frame(width: window.size.width, height: window.size.height)
                .overlay(alignment: .topLeading) { WindowControls(model: model, sidebarShown: sidebar, lead: controlsLead) }
        }
        .background(Ink.window)
        .overlay { SearchPalette(model: model) }
        .overlay(alignment: .bottom) { ActionResult(model: model) }
        .background(WindowChrome(shell: shell))
        .environment(\.avatarHues, model.avatarHues)
        .ignoresSafeArea()
        // The first click on the window, coming from another app, also works the control under it.
        .allowsWindowActivationEvents(true)
        .sheet(isPresented: $model.create) { NewItemView(model: model) }
        .sheet(isPresented: $model.createLocal) { NewLocalItemView(model: model) }
        .modifier(StopConfirmation(model: model))
        .sheet(item: Binding(get: { model.shell.itemSheet }, set: { model.shell.itemSheet = $0 })) { sheet in
            ItemSheetView(model: model, sheet: sheet)
        }
        .sheet(item: $model.previewedHit) { hit in SearchPreview(model: model, hit: hit) }
        .sheet(item: $model.healthSheet) { which in
            switch which {
            case .clean: CleanSheet(model: model) { model.healthSheet = nil }
            case .idle: IdleSheet(model: model) { model.healthSheet = nil }
            }
        }
        .onOpenURL { url in Task { await model.open(url) } }
        // Done today ends at local midnight even while the window stays open.
        .onReceive(NotificationCenter.default.publisher(for: .NSCalendarDayChanged)) { _ in
            Task { await model.refresh() }
        }
        .onAppear { model.keepWatching() }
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

    private func columns(sidebar: Bool, floating: Bool) -> some View {
        HStack(spacing: 0) {
            if sidebar {
                SidebarView(model: model)
                    .frame(width: sidebarWidth)
                    .overlay(alignment: .trailing) {
                        Rectangle().fill(Ink.line).frame(width: 1)
                            .overlay { ResizeHandle(width: $sidebarWidth, range: Metrics.sidebarRange, growsRight: true) }
                    }
                    // Under Reduce Motion it is gone in the click's frame: fading, it would sit over the page that
                    // has already taken its room.
                    .transition(Motion.reduced ? .asymmetric(insertion: .opacity.animation(Motion.fade), removal: .identity)
                                               : .move(edge: .leading))
            }
            page
                .frame(minWidth: Metrics.narrowestPage, maxWidth: .infinity, maxHeight: .infinity)
                .environment(\.barLead, sidebar ? 0 : controlsLead + WindowControls.width - Metrics.barInset)
            if panelShown && !floating { panel }
        }
        .overlay(alignment: .trailing) {
            if panelShown && floating { panel.compositingGroup().elevation(.floating) }
        }
        .motion(sidebar ? Motion.sidebar : Motion.exit, value: sidebar)
        .closesOnEscape(panelShown) { model.select(nil) }
    }

    /// Where the window's controls start: after the traffic lights, or at the edge in full screen.
    private var controlsLead: CGFloat { shell.fullScreen ? 14 : 80 }

    private var panel: some View {
        ItemPanelColumn(model: model)
            .frame(width: panelWidth)
            .overlay(alignment: .leading) {
                Rectangle().fill(Ink.line).frame(width: 1)
                    .overlay { ResizeHandle(width: $panelWidth, range: Metrics.panelRange, growsRight: false) }
            }
            // It leaves as one piece, sliding off quicker than it came; under Reduce Motion it is gone in the click's frame.
            .transition(.asymmetric(insertion: .identity, removal: Motion.reduced ? .identity : .move(edge: .trailing).animation(Motion.exit)))
    }

    /// The page showing. The old one is gone at once; the new one's content rises under a bar that stays put
    /// (`PageFrame`), except for the first page the window shows.
    private var page: some View {
        ZStack {
            model.page.view(model: model)
                .id(model.page == .agent ? "agent:\(model.shownAgent ?? "")" : model.page.rawValue)
        }
        .environment(\.animatesPageEntrance, settled)
        .task {
            try? await Task.sleep(for: .seconds(1))
            settled = true
        }
        .overlay(alignment: .topTrailing) {
            if let hidden = model.snapshot?.hidden, hidden["reason"].string == "agent_session" {
                OpenedByAgent(session: hidden["session"].string ?? "an agent").padding(.top, 14).padding(.trailing, 16)
            }
        }
        .clipped()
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
            .help("\(session) started this copy of loom from a terminal. Your decisions are hidden here.")
    }
}

/// The sidebar button and search, pinned beside the traffic lights: they stay put while the sidebar slides in and out
/// under them, as in Mail and Finder.
private struct WindowControls: View {
    let model: TodayModel
    let sidebarShown: Bool
    let lead: CGFloat

    static let width: CGFloat = 28 * 2 + 2 + 8

    var body: some View {
        HStack(spacing: 2) {
            IconButton("sidebar.left", help: sidebarShown ? "Hide the Sidebar (⌃⌘S)" : "Show the Sidebar (⌃⌘S)") {
                // Hidden only for the panel's sake: showing it again closes the panel.
                if model.shell.sidebarShown && !sidebarShown { model.select(nil) } else { model.toggleSidebar() }
            }
            IconButton("magnifyingglass", help: "Search (⌘K)") { model.search = true }
        }
        .padding(.leading, lead)
        .frame(height: Metrics.bar)
    }
}
