import AppKit
import SwiftUI

/// Settings, as a Mac settings window: its sections in a sidebar with a search field that finds any setting by its
/// name or words, each section a column of grouped rows. loom's own settings come from its registry
/// (`settings.list`), so one loom adds shows here with no app change.
struct SettingsView: View {
    let model: TodayModel
    @AppStorage(Preference.settingsPane.rawValue) private var pane = SettingsSection.general
    @State private var query = ""
    @State private var settings = PageData(.settingsList)
    @State private var info = PageData(.settingsGet)
    @FocusState private var searching: Bool
    @FocusState private var sidebarFocused: Bool

    static let defaultSize = CGSize(width: 1000, height: 700)
    static let minimumSize = CGSize(width: 860, height: 580)

    var body: some View {
        let data = SettingsData(model: model, settings: settings, info: info)
        HStack(spacing: 0) {
            sidebar(data)
            Rectangle().fill(Ink.line).frame(width: 1).ignoresSafeArea()
            Group {
                if !query.trimmingCharacters(in: .whitespaces).isEmpty {
                    SettingsResults(query: query.trimmingCharacters(in: .whitespaces), data: data) { section in
                        query = ""
                        pane = section
                    }
                } else {
                    PageBody(data: settings, title: "loom’s settings") { _ in content(data) }
                }
            }
            .id(query.isEmpty ? pane.rawValue : "search")
            .transition(.pageEnter)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.window)
            .safeAreaInset(edge: .bottom, spacing: 0) { note }
            .motion(Motion.panel, value: model.failure?.text ?? model.notice)
        }
        .motion(Motion.page, value: pane)
        .frame(minWidth: Self.minimumSize.width, idealWidth: Self.defaultSize.width, maxWidth: .infinity,
               minHeight: Self.minimumSize.height, idealHeight: Self.defaultSize.height, maxHeight: .infinity)
        .background(WindowFrame(name: "LoomSettings", size: Self.defaultSize, minimum: Self.minimumSize))
        .keepsFresh(settings, model, every: 30)
        .keepsFresh(info, model, every: 30)
    }

    private func sidebar(_ data: SettingsData) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            TextField("Search settings", text: $query, prompt: Text("Search settings"))
                .textFieldStyle(.roundedBorder)
                .focused($searching)
                .onExitCommand { query = "" }
                .accessibilityLabel("Search settings")
                .padding(.horizontal, 10)
            Button("Find") { searching = true }
                .keyboardShortcut("f")
                .opacity(0)
                .allowsHitTesting(false)
                .frame(width: 0, height: 0)
                .accessibilityHidden(true)
            ScrollView {
                VStack(alignment: .leading, spacing: 1) {
                    ForEach(SettingsSection.allCases) { section in sectionRow(section, found: hits(section, data)) }
                }
                .padding(.horizontal, 10)
            }
            // Up and down move between sections, as in System Settings.
            .focusable()
            .focused($sidebarFocused)
            .focusEffectDisabled()
            .onMoveCommand { direction in move(direction) }
            // A click on a section gives the sidebar the keyboard, so the arrows work from there.
            .simultaneousGesture(TapGesture().onEnded { sidebarFocused = true })
        }
        .padding(.top, 12)
        .frame(width: 220)
        .frame(maxHeight: .infinity)
        .background(Ink.side.ignoresSafeArea())
    }

    private func sectionRow(_ section: SettingsSection, found: Int?) -> some View {
        let picked = query.isEmpty && pane == section
        return Button { query = ""; pane = section } label: {
            HStack(spacing: 8) {
                Image(systemName: section.symbol).font(Glyph.pane).foregroundStyle(Ink.secondary).frame(width: 20)
                Text(section.title).font(picked ? TextStyle.rowTitle : TextStyle.body)
                    .foregroundStyle(found == 0 ? Ink.tertiary : Ink.label)
                Spacer(minLength: 4)
                if let found, found > 0 { Text("\(found)").font(TextStyle.caption).monospacedDigit().foregroundStyle(Ink.secondary) }
            }
            .padding(.horizontal, 8)
            .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: picked))
        // The focus ring System Settings draws on the picked row while the sidebar has the keyboard.
        .overlay {
            if picked && sidebarFocused {
                RoundedRectangle(cornerRadius: Radius.row, style: .continuous).strokeBorder(Ink.accent, lineWidth: 2)
            }
        }
        .accessibilityLabel(section.title)
        .accessibilityValue(found.map { "\($0) match\($0 == 1 ? "" : "es")" } ?? "")
        .accessibilityAddTraits(picked ? .isSelected : [])
    }

    private func move(_ direction: MoveCommandDirection) {
        let all = SettingsSection.allCases
        guard let at = all.firstIndex(of: pane) else { return }
        switch direction {
        case .up where at > all.startIndex: pane = all[all.index(before: at)]
        case .down where all.index(after: at) < all.endIndex: pane = all[all.index(after: at)]
        default: return
        }
        query = ""
    }

    /// While searching, how many settings in `section` match; nil otherwise.
    private func hits(_ section: SettingsSection, _ data: SettingsData) -> Int? {
        let query = query.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty else { return nil }
        return data.rows(in: section).filter { $0.matches(query) }.count
            + SettingsPlace.all.filter { $0.section == section && $0.matches(query) }.count
    }

    @ViewBuilder
    private func content(_ data: SettingsData) -> some View {
        switch pane {
        case .general: GeneralPane()
        case .notifications: NotificationSettings()
        case .autonomy: AutonomyPane(data: data)
        case .machine: MachinePane(data: data)
        case .github:
            GitHubSettingsView(model: model) {
                FollowedRepos(model: model)
                SettingRows(title: "Syncing GitHub", rows: data.rows(in: .github), data: settings, model: model)
            }
        case .advanced: AdvancedPane(data: data)
        case .sessions, .team, .agents: RegistryPane(section: pane, data: data)
        }
    }
}

extension SettingsView {
    /// What a change did, or why it failed, at the foot of the pane: this window has its own.
    @ViewBuilder
    private var note: some View {
        if let failure = model.failure {
            FloatingNote(text: failure.text, isError: true) { model.failure = nil }
        } else if let notice = model.notice {
            FloatingNote(text: notice, isError: false) { model.notice = nil }
        }
    }
}

extension TodayModel {
    /// Opens Settings on one section.
    func openSettings(_ section: SettingsSection) {
        UserDefaults.standard.set(section.rawValue, for: .settingsPane)
        openSettings()
    }
}

/// Gives the window it is in a remembered frame: resizable, at least `minimum`, `size` the first time.
private struct WindowFrame: NSViewRepresentable {
    let name: String
    let size: CGSize
    let minimum: CGSize

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        DispatchQueue.main.async { [weak view] in configure(view?.window) }
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {}

    private func configure(_ window: NSWindow?) {
        guard let window, window.frameAutosaveName != name else { return }
        window.styleMask.insert(.resizable)
        window.contentMinSize = minimum
        if !window.setFrameUsingName(name) {
            window.setContentSize(size)
            window.center()
        }
        window.setFrameAutosaveName(name)
    }
}

/// A pane's scrolling column: its title, a line under it, then its groups.
struct SettingsPane<Content: View>: View {
    let title: String
    var lead: String?
    @ViewBuilder var content: () -> Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(TextStyle.heading).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
                    if let lead { Text(lead).font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true) }
                }
                content()
            }
            .padding(.horizontal, 28)
            .padding(.top, 22)
            .padding(.bottom, 40)
            // Rows stay a readable width however wide the window is.
            .frame(maxWidth: 780, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Rows that belong together on one raised card, under a small heading and over a note.
struct SettingsGroup<Content: View>: View {
    var title: String?
    var note: String?
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let title { Text(title).font(TextStyle.label).foregroundStyle(Ink.tertiary).padding(.leading, 12).accessibilityAddTraits(.isHeader) }
            VStack(alignment: .leading, spacing: 0) {
                Group(subviews: content()) { rows in
                    ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                        row
                        if index < rows.count - 1 { Rectangle().fill(Ink.line).frame(height: 1).padding(.leading, 12) }
                    }
                }
            }
            .surface(Radius.group)
            if let note { Text(note).font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 12).fixedSize(horizontal: false, vertical: true) }
        }
    }
}

/// One setting: its name and what it does on the left, its control on the right.
struct SettingsLine<Control: View>: View {
    let title: String
    var detail: String?
    @ViewBuilder var control: () -> Control

    var body: some View {
        HStack(alignment: .center, spacing: 16) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(TextStyle.body).foregroundStyle(Ink.label)
                if let detail, !detail.isEmpty {
                    Text(detail).font(TextStyle.detail).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            control()
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .frame(minHeight: 44)
    }
}
