// Settings tabs adapted from OpenBoard's SettingsView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

struct SettingsView: View {
    let model: TodayModel

    var body: some View {
        TabView {
            Tab("General", systemImage: "gearshape") { GeneralSettingsView(model: model) }
            Tab("Loom", systemImage: "slider.horizontal.3") { RuntimeSettingsPage(model: model) }
            Tab("GitHub", systemImage: "arrow.triangle.pull") { GitHubSettingsView(model: model) }
        }
        .frame(width: 580)
        .frame(minHeight: 420, maxHeight: 720)
    }
}

private struct GeneralSettingsView: View {
    let model: TodayModel
    @AppStorage(SettingKey.appearance) private var appearance: AppAppearance = .system
    @AppStorage(SettingKey.accent) private var accent: AccentChoice = .system
    @AppStorage(SettingKey.density) private var density: CardDensity = .comfortable
    @AppStorage(SettingKey.flightLimit) private var flightLimit = 4
    @AppStorage(SettingKey.shipDays) private var shipDays = 2

    var body: some View {
        Form {
            Section("Look") {
                Picker("Appearance", selection: $appearance) {
                    ForEach(AppAppearance.allCases) { Text($0.title).tag($0) }
                }
                Picker("Accent colour", selection: $accent) {
                    ForEach(AccentChoice.allCases) { Text($0 == .system ? "Same as macOS" : $0.title).tag($0) }
                }
                Picker("Board cards", selection: $density) {
                    ForEach(CardDensity.allCases) { Text($0.title).tag($0) }
                }
            }
            Section {
                Stepper("Warn past \(flightLimit) building and in review per person", value: $flightLimit, in: 1...20)
                Stepper("Nudge when merged work waits more than \(plural(shipDays, "day"))", value: $shipDays, in: 1...30)
            } header: {
                Text("Today")
            } footer: {
                Text("Merged work never counts against the limit; it gets its own nudge.")
            }
            .onChange(of: [flightLimit, shipDays]) { Task { await model.refresh() } }
        }
        .formStyle(.grouped)
    }
}
