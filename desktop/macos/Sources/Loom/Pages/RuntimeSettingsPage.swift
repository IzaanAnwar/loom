// Adapted from loom's web board settings page (routes/settings); layout after OpenBoard's settings (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// loom's own settings: where the config comes from, the machine guard, the builder and heavy-run limits, and every
/// runtime setting with where its value came from. Each change is the owner's and asks for Touch ID in loom's core.
struct RuntimeSettingsPage: View {
    let model: TodayModel
    @State private var info = PageData("settings.get")
    @State private var settings = PageData("settings.list")
    @State private var builders = 0
    @State private var heavy = 0
    @State private var why = ""

    var body: some View {
        PageBody(data: settings, title: "loom’s settings") { list in
            Form {
                if let value = info.value { capacity(value["capacity"]) }
                Section("Runtime") {
                    ForEach(list.array, id: \.["key"]) { setting in SettingRow(setting: setting, data: settings, model: model) }
                }
                if let value = info.value {
                    Section("This Mac") {
                        LabeledContent("Version", value: value["version"].text)
                        path("Config", value["config"].text)
                        path("Your config", value["user_config"].text)
                        ForEach(value["guard"].entries, id: \.key) { rule in LabeledContent(rule.key.sentence, value: rule.value.text) }
                    }
                }
            }
            .formStyle(.grouped)
        }
        .overlay(alignment: .bottom) {
            if let error = info.error { FloatingNote(text: error, isError: true) { info.error = nil } }
        }
        .keepsFresh(info, model, every: 30)
        .keepsFresh(settings, model, every: 30)
    }

    private func path(_ title: String, _ path: String) -> some View {
        LabeledContent(title) { Text(path).lineLimit(1).truncationMode(.middle).textSelection(.enabled).help(path) }
    }

    private func capacity(_ now: JSON) -> some View {
        Section("Capacity") {
            Stepper("Builders at once: \(builders)", value: $builders, in: 1...16)
                .help("\(now["builders_default"].text) unless you change it")
            Stepper("Heavy runs at once: \(heavy)", value: $heavy, in: 1...8)
                .help("\(now["heavy_default"].text) unless you change it")
            if builders != now["builders"].int || heavy != now["heavy"].int {
                TextField("Why", text: $why)
                ActionButton("Apply") {
                    let args = JSON.args([
                        "builders": builders == now["builders"].int ? nil : .number(Double(builders)),
                        "heavy": heavy == now["heavy"].int ? nil : .number(Double(heavy)),
                        "why": Optional(why).json,
                    ])
                    if await info.act(model, "capacity.set", args, done: "Capacity set") { why = "" }
                }
            }
        }
        .onChange(of: [now["builders"], now["heavy"]], initial: true) {
            builders = now["builders"].int ?? builders
            heavy = now["heavy"].int ?? heavy
        }
    }
}

private struct SettingRow: View {
    let setting: JSON
    let data: PageData
    let model: TodayModel
    @State private var draft = ""

    var body: some View {
        LabeledContent {
            if setting["kind"].string == "flag" {
                Toggle(setting["key"].text, isOn: Binding(get: { ["true", "on"].contains(setting["value"].string) }, set: { save($0 ? "true" : "false") }))
                    .labelsHidden()
                    .toggleStyle(.switch)
            } else {
                HStack(spacing: 8) {
                    TextField(setting["key"].text, text: $draft, prompt: Text(setting["default"].text))
                        .labelsHidden()
                        .frame(width: 130)
                        .onSubmit { save(draft) }
                    if draft != setting["value"].string ?? "" && !draft.isEmpty { Button("Set") { save(draft) } }
                }
            }
        } label: {
            Text(setting["key"].text.replacingOccurrences(of: ".", with: " ").sentence)
            Text(setting["about"].text + (setting["set_by"].string.map { " Set by \($0)\(setting["why"].string.map { ": \($0)" } ?? "")." } ?? ""))
        }
        .help("loom config: \(setting["key"].text)")
        .onChange(of: setting["value"], initial: true) { _, value in draft = value.string ?? "" }
    }

    private func save(_ value: String) {
        Task { await data.act(model, "settings.set", ["key": setting["key"], "value": .string(value)], done: "Setting saved") }
    }
}
