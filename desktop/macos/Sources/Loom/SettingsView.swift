// Settings tabs adapted from OpenBoard's SettingsView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

struct SettingsView: View {
    let model: TodayModel

    var body: some View {
        TabView {
            AppearanceSettings()
                .tabItem { Label("Appearance", systemImage: "paintpalette") }
            BoardSettings()
                .tabItem { Label("Board", systemImage: "rectangle.split.3x1") }
            GeneralSettingsView(model: model)
                .tabItem { Label("General", systemImage: "gearshape") }
            GitHubSettingsView(model: model)
                .tabItem { Label("GitHub", systemImage: "arrow.triangle.pull") }
        }
        .frame(width: 480)
    }
}

/// Light or dark, the accent, the space theme's reach and the page frame.
private struct AppearanceSettings: View {
    @AppStorage(SettingKey.appearance) private var appearance: AppAppearance = .system
    @AppStorage(SettingKey.accent) private var accent: AccentChoice = .system
    @AppStorage(SettingKey.themeTint) private var tint: ThemeTint = .off
    @AppStorage(SettingKey.pageFrame) private var showsFrame = false
    @AppStorage(SettingKey.pageFrameWidth) private var frameWidth = PageFrame.defaultWidth
    @AppStorage(SettingKey.pageCornerRadius) private var cornerRadius = PageFrame.defaultCornerRadius
    @AppStorage(SettingKey.sidebarAutoHides) private var autoHides = true

    var body: some View {
        Form {
            Picker("Theme", selection: $appearance) {
                ForEach(AppAppearance.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            LabeledContent("Accent color") {
                HStack(spacing: 8) {
                    ForEach(AccentChoice.allCases) { choice in
                        Button {
                            accent = choice
                        } label: {
                            Circle()
                                .fill(choice.color.map { AnyShapeStyle($0.gradient) } ?? AnyShapeStyle(.tint))
                                .frame(width: 18, height: 18)
                                .overlay {
                                    if accent == choice {
                                        Circle().strokeBorder(.primary.opacity(0.8), lineWidth: 2).padding(-3)
                                    }
                                }
                        }
                        .buttonStyle(.plain)
                        .help(choice == .system ? "Use the system accent color" : choice.title)
                    }
                }
            }
            Picker("Space theme", selection: $tint) {
                ForEach(ThemeTint.allCases) { Text($0.title).tag($0) }
            }
            Toggle("Show the hidden sidebar when pointing at the left edge", isOn: $autoHides)
            Section {
                Toggle("Frame around the page", isOn: $showsFrame)
                LabeledContent("Frame width") {
                    Slider(value: $frameWidth, in: PageFrame.widths, step: 1).frame(width: 160)
                }
                .disabled(!showsFrame)
                LabeledContent("Page corners") {
                    Slider(value: $cornerRadius, in: PageFrame.cornerRadii, step: 1).frame(width: 160)
                }
                .disabled(!showsFrame)
            } header: {
                Text("Page frame")
            } footer: {
                Text("Each space's colors, light or dark sidebar, transparency and grain: right-click its icon at the bottom of the sidebar, or ⇧⌘T.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}

/// Card density, style and the fields cards show.
private struct BoardSettings: View {
    @AppStorage(SettingKey.density) private var density: CardDensity = .comfortable
    @AppStorage(SettingKey.cardStyle) private var style: CardStyle = .solid
    @AppStorage(SettingKey.workLayout) private var layout: WorkLayout = .kanban

    var body: some View {
        Form {
            Picker("Layout", selection: $layout) {
                ForEach(WorkLayout.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            Picker("Cards", selection: $style) {
                ForEach(CardStyle.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            Picker("Card density", selection: $density) {
                ForEach(CardDensity.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            Section("Show on cards") { CardFieldToggles() }
        }
        .formStyle(.grouped)
    }
}

struct GeneralSettingsView: View {
    let model: TodayModel
    @State private var key = ""
    @State private var value = ""
    @State private var feedback: String?

    var body: some View {
        Form {
            Section {
                TextField("Setting", text: $key, prompt: Text("room.window"))
                TextField("Value", text: $value, prompt: Text("24h"))
                Button("Apply") {
                    Task { feedback = await model.setSetting(key: key, value: value) }
                }
                .disabled(key.isEmpty || model.isActing)
                if let feedback { Text(feedback).foregroundStyle(.secondary) }
            } header: {
                Text("loom setting")
            } footer: {
                Text("Owner-only settings ask for Touch ID with the words loom shows.").font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}
