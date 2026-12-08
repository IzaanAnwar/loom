import SwiftUI

struct SettingsView: View {
    let model: TodayModel

    var body: some View {
        TabView {
            GeneralSettingsView(model: model)
                .tabItem { Label("General", systemImage: "gearshape") }
            GitHubSettingsView(model: model)
                .tabItem { Label("GitHub", systemImage: "arrow.triangle.pull") }
        }
    }
}

struct GeneralSettingsView: View {
    let model: TodayModel
    @State private var key = ""
    @State private var value = ""
    @State private var feedback: String?

    var body: some View {
        Form {
            TextField("Setting", text: $key, prompt: Text("room.window"))
            TextField("Value", text: $value, prompt: Text("24h"))
            Button("Apply") {
                Task { feedback = await model.setSetting(key: key, value: value) }
            }
            .disabled(key.isEmpty || model.isActing)
            if let feedback { Text(feedback).foregroundStyle(.secondary) }
        }
        .padding(20)
        .frame(width: 410)
    }
}
