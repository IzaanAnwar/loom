// Settings tabs adapted from OpenBoard's SettingsView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

struct SettingsView: View {
    let model: TodayModel

    var body: some View {
        TabView {
            Tab("General", systemImage: "gearshape") { GeneralSettingsView() }
            Tab("Loom", systemImage: "slider.horizontal.3") { RuntimeSettingsPage(model: model) }
            Tab("GitHub", systemImage: "arrow.triangle.pull") { GitHubSettingsView(model: model) }
        }
        .frame(width: 580)
        .frame(minHeight: 420, maxHeight: 720)
    }
}

private struct GeneralSettingsView: View {
    @AppStorage(SettingKey.appearance) private var appearance: AppAppearance = .system
    @AppStorage(SettingKey.accent) private var accent: AccentChoice = .system

    var body: some View {
        Form {
            Section("Look") {
                Picker("Appearance", selection: $appearance) {
                    ForEach(AppAppearance.allCases) { Text($0.title).tag($0) }
                }
                Picker("Accent colour", selection: $accent) {
                    ForEach(AccentChoice.allCases) { Text($0 == .system ? "Same as macOS" : $0.title).tag($0) }
                }
            }
        }
        .formStyle(.grouped)
    }
}
