// Settings panes adapted from OpenBoard's SettingsView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Settings, drawn like the main window: its panes in a quiet sidebar, each pane a column of grouped rows.
struct SettingsView: View {
    let model: TodayModel
    @AppStorage("settingsPane") private var pane = Pane.general

    enum Pane: String, CaseIterable, Identifiable {
        case general, loom, github

        var id: Self { self }

        var title: String {
            switch self {
            case .general: "General"
            case .loom: "Loom"
            case .github: "GitHub"
            }
        }

        var symbol: String {
            switch self {
            case .general: "gearshape"
            case .loom: "slider.horizontal.3"
            case .github: "arrow.triangle.branch"
            }
        }
    }

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 1) {
                ForEach(Pane.allCases) { item in
                    Button { pane = item } label: {
                        HStack(spacing: 8) {
                            Image(systemName: item.symbol).font(.system(size: 15)).foregroundStyle(Ink.secondary).frame(width: 20)
                            Text(item.title).font(.system(size: 13, weight: pane == item ? .medium : .regular)).foregroundStyle(Ink.label)
                        }
                            .padding(.horizontal, 8)
                            .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.row(selected: pane == item, scale: 0.985))
                    .accessibilityAddTraits(pane == item ? .isSelected : [])
                }
                Spacer()
            }
            .padding(.horizontal, 10)
            .padding(.top, 12)
            .frame(width: 188)
            .frame(maxHeight: .infinity)
            .background(Ink.side.ignoresSafeArea())
            .overlay(alignment: .trailing) { Rectangle().fill(Ink.line).frame(width: 1).ignoresSafeArea() }
            Group {
                switch pane {
                case .general: GeneralSettingsView()
                case .loom: RuntimeSettingsPage(model: model)
                case .github: GitHubSettingsView(model: model)
                }
            }
            .id(pane)
            .transition(.pageEnter)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.window)
            .safeAreaInset(edge: .bottom, spacing: 0) { note }
            .motion(Motion.panel, value: model.failure?.text ?? model.notice)
        }
        .motion(Motion.page, value: pane)
        .frame(width: 720)
        .frame(minHeight: 480, idealHeight: 600, maxHeight: 800)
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

/// A pane's scrolling column: its title, a line under it, then its groups.
struct SettingsPane<Content: View>: View {
    let title: String
    var lead: String?
    @ViewBuilder var content: () -> Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.system(size: 17, weight: .semibold)).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
                    if let lead { Text(lead).font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true) }
                }
                content()
            }
            .padding(.horizontal, 28)
            .padding(.top, 22)
            .padding(.bottom, 40)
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
            if let title { Text(title).font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.tertiary).padding(.leading, 12).accessibilityAddTraits(.isHeader) }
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
                    Text(detail).font(.system(size: 11.5)).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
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

private struct GeneralSettingsView: View {
    @AppStorage(SettingKey.appearance) private var appearance: AppAppearance = .system
    @AppStorage(SettingKey.accent) private var accent: AccentChoice = .system

    var body: some View {
        SettingsPane(title: "General", lead: "How Loom looks on this Mac.") {
            SettingsGroup {
                SettingsLine(title: "Appearance", detail: appearance == .system ? "Follows macOS" : nil) {
                    Segments(selection: $appearance, options: AppAppearance.allCases.map { ($0, $0 == .system ? "Auto" : $0.title) })
                }
                SettingsLine(title: "Accent colour", detail: accent == .system ? "Same as macOS" : accent.title) {
                    HStack(spacing: 7) {
                        ForEach(AccentChoice.allCases) { choice in
                            Button { accent = choice } label: {
                                Circle()
                                    .fill(choice.color.map(AnyShapeStyle.init) ?? AnyShapeStyle(AngularGradient(colors: [.red, .orange, .yellow, .green, .blue, .purple, .red], center: .center)))
                                    .frame(width: 16, height: 16)
                                    .overlay(Circle().strokeBorder(.black.opacity(0.12)))
                                    .padding(3)
                                    .overlay(Circle().strokeBorder(accent == choice ? Ink.strongLine : .clear, lineWidth: 2))
                            }
                            .buttonStyle(.plain(scale: 0.9))
                            .help(choice == .system ? "Same as macOS" : choice.title)
                            .accessibilityLabel(choice == .system ? "Same as macOS" : choice.title)
                            .accessibilityAddTraits(accent == choice ? .isSelected : [])
                        }
                    }
                }
            }
        }
    }
}
