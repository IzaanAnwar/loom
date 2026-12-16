// Settings tabs adapted from OpenBoard's SettingsView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

struct SettingsView: View {
    let model: TodayModel

    var body: some View {
        TabView {
            GeneralSettingsView(model: model)
                .tabItem { Label("General", systemImage: "gearshape") }
            RuntimeSettingsPage(model: model)
                .frame(minHeight: 420)
                .tabItem { Label("Loom", systemImage: "slider.horizontal.3") }
            GitHubSettingsView(model: model)
                .tabItem { Label("GitHub", systemImage: "arrow.triangle.pull") }
            AdvancedSettings(model: model)
                .tabItem { Label("Advanced", systemImage: "paintpalette") }
        }
        .frame(width: 560)
    }
}

/// openboard's customisation, kept for those who want it and off by default: the accent picker, space themes, the
/// page frame and the card look.
private struct AdvancedSettings: View {
    let model: TodayModel
    @AppStorage(SettingKey.accent) private var accent: AccentChoice = .system
    @AppStorage(SettingKey.themeTint) private var tint: ThemeTint = .off
    @AppStorage(SettingKey.pageFrame) private var showsFrame = false
    @AppStorage(SettingKey.pageFrameWidth) private var frameWidth = PageFrame.defaultWidth
    @AppStorage(SettingKey.pageCornerRadius) private var cornerRadius = PageFrame.defaultCornerRadius
    @AppStorage(SettingKey.density) private var density: CardDensity = .comfortable
    @AppStorage(SettingKey.cardStyle) private var style: CardStyle = .solid
    @State private var editing: String?

    var body: some View {
        Form {
            Section {
                LabeledContent("Accent colour") {
                    HStack(spacing: 8) {
                        ForEach(AccentChoice.allCases) { choice in
                            Button {
                                accent = choice
                            } label: {
                                Circle()
                                    .fill(choice.color.map { AnyShapeStyle($0) } ?? AnyShapeStyle(.tint))
                                    .frame(width: 18, height: 18)
                                    .overlay {
                                        if accent == choice {
                                            Circle().strokeBorder(.primary.opacity(0.8), lineWidth: 2).padding(-3)
                                        }
                                    }
                            }
                            .buttonStyle(.plain)
                            .help(choice == .system ? "Follow the system accent colour" : choice.title)
                            .accessibilityLabel(choice == .system ? "System accent" : choice.title)
                        }
                    }
                }
            } footer: {
                Text("Loom follows the accent colour in System Settings unless you pick one here.").font(.caption).foregroundStyle(.secondary)
            }
            Section("Repo themes") {
                Picker("Tint the window with the repo’s theme", selection: $tint) {
                    ForEach(ThemeTint.allCases) { Text($0.title).tag($0) }
                }
                ForEach(model.shell.spaces) { space in
                    LabeledContent(space.name) {
                        Button("Edit theme…") { editing = space.key }
                            .disabled(tint == .off)
                            .popover(isPresented: Binding(get: { editing == space.key }, set: { if !$0 { editing = nil } })) {
                                ThemeEditor(model: model, key: space.key)
                            }
                    }
                }
            }
            Section("Page frame") {
                Toggle("Frame the page on a rounded card", isOn: $showsFrame)
                LabeledContent("Frame width") {
                    Slider(value: $frameWidth, in: PageFrame.widths, step: 1).frame(width: 160)
                }
                .disabled(!showsFrame)
                LabeledContent("Page corners") {
                    Slider(value: $cornerRadius, in: PageFrame.cornerRadii, step: 1).frame(width: 160)
                }
                .disabled(!showsFrame)
            }
            Section("Cards") {
                Picker("Cards", selection: $style) {
                    ForEach(CardStyle.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                Picker("Density", selection: $density) {
                    ForEach(CardDensity.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
            }
        }
        .formStyle(.grouped)
    }
}

struct GeneralSettingsView: View {
    let model: TodayModel
    @AppStorage(SettingKey.appearance) private var appearance: AppAppearance = .system
    @AppStorage(SettingKey.sidebarAutoHides) private var autoHides = true
    @AppStorage(SettingKey.flightLimit) private var flightLimit = 4
    @AppStorage(SettingKey.shipDays) private var shipDays = 2
    @State private var key = ""
    @State private var value = ""
    @State private var feedback: String?

    var body: some View {
        Form {
            Section {
                Picker("Appearance", selection: $appearance) {
                    ForEach(AppAppearance.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                Toggle("Show the hidden sidebar when pointing at the left edge", isOn: $autoHides)
            }
            Section {
                Stepper("Warn past \(flightLimit) building and in review per person", value: $flightLimit, in: 1...20)
                Stepper("Nudge when merged work waits more than \(plural(shipDays, "day"))", value: $shipDays, in: 1...30)
            } header: {
                Text("Today")
            } footer: {
                Text("Merged work never counts against the limit; it gets its own nudge.").font(.caption).foregroundStyle(.secondary)
            }
            .onChange(of: flightLimit) { _, _ in Task { await model.refresh() } }
            .onChange(of: shipDays) { _, _ in Task { await model.refresh() } }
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
