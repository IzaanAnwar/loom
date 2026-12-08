// Window layout adapted from OpenBoard's ContentView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

/// The window: the sidebar and the page side by side on one themed background. The page sits on a rounded card
/// with the space's theme around it, and the item panel opens on the right. The window has no title bar; the
/// traffic lights sit over the sidebar and hide with it.
struct WorkspaceView: View {
    @Bindable var model: TodayModel
    @AppStorage(SettingKey.sidebarWidth) private var sidebarWidth = Sidebar.defaultWidth
    @AppStorage(SettingKey.pageFrame) private var showsFrame = true
    @AppStorage(SettingKey.pageFrameWidth) private var frameWidth = PageFrame.defaultWidth
    @AppStorage(SettingKey.pageCornerRadius) private var cornerRadius = PageFrame.defaultCornerRadius
    @AppStorage(SettingKey.sidebarAutoHides) private var autoHides = true
    @State private var isPeeking = false

    private var inset: CGFloat {
        showsFrame ? frameWidth.clamped(to: PageFrame.widths) : 0
    }

    var body: some View {
        let width = sidebarWidth.clamped(to: Sidebar.widths)
        let sidebarShown = model.shell.isSidebarVisible
        ZStack(alignment: .leading) {
            HStack(spacing: 0) {
                if sidebarShown {
                    SidebarView(model: model)
                        .frame(width: width)
                        .overlay(alignment: .trailing) {
                            SidebarResizeHandle(width: $sidebarWidth)
                                .offset(x: inset + SidebarResizeHandle.hitWidth / 2)
                        }
                        .transition(.move(edge: .leading))
                        .zIndex(1)
                }
                PageCard(model: model, inset: inset, cornerRadius: cornerRadius)
                if model.selection != nil {
                    ItemPanel(model: model)
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
            .animation(.snappy(duration: 0.25), value: model.selection)
            if !sidebarShown && autoHides {
                if isPeeking {
                    PeekingSidebar(model: model, width: width) { isPeeking = false }
                        .transition(.move(edge: .leading).combined(with: .opacity))
                        .zIndex(2)
                } else {
                    // A thin strip along the left edge: pointing at it slides the sidebar in.
                    Color.clear
                        .frame(width: 6)
                        .frame(maxHeight: .infinity)
                        .contentShape(Rectangle())
                        .onHover { if $0 { isPeeking = true } }
                }
            }
        }
        .animation(.snappy(duration: 0.22), value: isPeeking)
        .onChange(of: model.shell.isSidebarVisible) { _, _ in isPeeking = false }
        .background(WindowControls(isHidden: !sidebarShown && !isPeeking))
        .background { WindowBackground(model: model) }
        .ignoresSafeArea()
        .overlay {
            if model.search {
                SearchPalette(model: model)
                    .transition(.opacity.combined(with: .scale(scale: 0.98, anchor: .top)))
            }
        }
        .animation(.snappy(duration: 0.18), value: model.search)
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

/// The hidden sidebar, slid in over the page while the pointer is on it.
private struct PeekingSidebar: View {
    let model: TodayModel
    let width: CGFloat
    let dismiss: () -> Void
    @State private var leaveTask: Task<Void, Never>?

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        SidebarView(model: model)
            .frame(width: width)
            .background { WindowBackground(model: model).clipShape(shape) }
            .clipShape(shape)
            .overlay(shape.strokeBorder(.separator.opacity(0.7), lineWidth: 0.5))
            .shadow(color: .black.opacity(0.25), radius: 18, y: 6)
            .padding(4)
            .onHover { inside in
                leaveTask?.cancel()
                guard !inside else { return }
                // A short grace period, so crossing to a popover or menu doesn't close it.
                leaveTask = Task {
                    try? await Task.sleep(for: .milliseconds(350))
                    if !Task.isCancelled { dismiss() }
                }
            }
    }
}

/// The sidebar material with the space's theme over it, behind the whole window. Empty parts of it (the frame
/// around the page) drag the window, as a title bar would.
private struct WindowBackground: View {
    let model: TodayModel
    @AppStorage(SettingKey.themeTint) private var tint: ThemeTint = .window
    @Environment(\.colorScheme) private var systemScheme

    var body: some View {
        ZStack {
            SidebarMaterial()
            if tint != .off {
                ThemeBackground(theme: model.spaceTheme)
            }
        }
        .environment(\.colorScheme, model.spaceScheme(tint: tint) ?? systemScheme)
        .contentShape(Rectangle())
        .gesture(WindowDragGesture())
    }
}

/// The page on a rounded card inset by the frame width, under a slim header with its title and space.
private struct PageCard: View {
    let model: TodayModel
    let inset: CGFloat
    let cornerRadius: Double
    @AppStorage(SettingKey.themeTint) private var tint: ThemeTint = .window

    var body: some View {
        let card = RoundedRectangle(cornerRadius: inset > 0 ? cornerRadius.clamped(to: PageFrame.cornerRadii) : 0, style: .continuous)
        VStack(spacing: 0) {
            PageHeader(model: model)
            Divider()
            model.page.view(model: model)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background {
            ZStack {
                Color(nsColor: .windowBackgroundColor)
                if tint == .window { ThemeBackground(theme: model.spaceTheme, isWash: true) }
            }
        }
        .clipShape(card)
        .overlay {
            if inset > 0 { card.strokeBorder(.separator.opacity(0.7), lineWidth: 0.5) }
        }
        .shadow(color: .black.opacity(inset > 0 ? 0.12 : 0), radius: 2, y: 1)
        .padding(inset)
    }
}

/// The page's breadcrumb: the sidebar button while the sidebar is hidden, the space, then the page.
private struct PageHeader: View {
    let model: TodayModel

    var body: some View {
        HStack(spacing: 10) {
            if !model.shell.isSidebarVisible {
                Color.clear.frame(width: Sidebar.trafficLightsWidth - 20)
                SidebarToggle(model: model)
            }
            if let space = model.shell.space {
                Label(space.name, systemImage: model.shell.style(of: space.key)?.icon.nilIfEmpty ?? "folder")
                    .foregroundStyle(.secondary)
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
            Label(model.page.title, systemImage: model.page.symbol)
                .font(.system(size: 13, weight: .semibold))
            Spacer()
        }
        .font(.system(size: 13))
        .padding(.horizontal, 16)
        .frame(height: 40)
        .contentShape(Rectangle())
        .gesture(WindowDragGesture())
    }
}

extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

/// Drags the sidebar's inner edge to resize it.
private struct SidebarResizeHandle: View {
    static let hitWidth: CGFloat = 9
    @Binding var width: Double
    @State private var startWidth: Double?
    @State private var isHovered = false

    var body: some View {
        let isActive = isHovered || startWidth != nil
        Capsule()
            .fill(startWidth != nil ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary.opacity(0.6)))
            .frame(width: 2)
            .padding(.vertical, 24)
            .opacity(isActive ? 1 : 0)
            .animation(.easeOut(duration: 0.15), value: isActive)
            .frame(width: Self.hitWidth)
            .frame(maxHeight: .infinity)
            .contentShape(Rectangle())
            .pointerStyle(.columnResize)
            .onHover { isHovered = $0 }
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { value in
                        let start = startWidth ?? width
                        startWidth = start
                        width = (start + value.translation.width).clamped(to: Sidebar.widths)
                    }
                    .onEnded { _ in startWidth = nil }
            )
            .help("Drag to resize the sidebar")
    }
}

/// Shows or hides the window's close, minimize and zoom buttons.
private struct WindowControls: NSViewRepresentable {
    let isHidden: Bool

    func makeNSView(context: Context) -> NSView { NSView() }

    func updateNSView(_ view: NSView, context: Context) {
        let hidden = isHidden
        DispatchQueue.main.async {
            for kind in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
                view.window?.standardWindowButton(kind)?.isHidden = hidden
            }
        }
    }
}

/// The agent board: this laptop's agent items, in plan lanes like the shared board, or the finished ones.
struct AgentBoardView: View {
    let model: TodayModel

    var body: some View {
        BoardView(model: model, kind: .agent)
    }
}

/// The shared board: the team's items on the hub, in plan lanes.
struct SharedBoardView: View {
    let model: TodayModel

    var body: some View {
        BoardView(model: model, kind: .shared)
            .task {
                while !Task.isCancelled {
                    await model.reloadShared()
                    try? await Task.sleep(for: .seconds(2))
                }
            }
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
    @State private var labels = ""
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("New shared item").font(.headline)
            TextField("Title", text: $title).focused($focused)
            Picker("Assignee", selection: $assignee) {
                Text("Nobody").tag("")
                ForEach(model.teammates) { person in Text(person.label).tag(person.id) }
            }
            Picker("Module", selection: $parent) {
                Text("None").tag("")
                ForEach(model.shared.filter { $0.isOpen }) { item in Text(item.title).tag(item.id) }
            }
            Picker("Plan", selection: $horizon) {
                ForEach(Lane.allCases) { lane in Text(lane.title).tag(lane.rawValue) }
            }
            .pickerStyle(.segmented)
            TextField("Labels", text: $labels, prompt: Text("docs, release"))
            TextField("Description", text: $notes, axis: .vertical).lineLimit(3...8)
            if let space = model.shell.space {
                Label("In \(space.name)", systemImage: "folder").font(.caption).foregroundStyle(.secondary)
            }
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
                            horizon: horizon,
                            labels: labels.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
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
