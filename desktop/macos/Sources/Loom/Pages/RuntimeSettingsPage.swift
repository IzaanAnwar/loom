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
        PageBody(data: settings, title: "Loom settings") { list in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if let value = info.value {
                        PageHeading(title: "Configuration")
                        Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 4) {
                            GridRow { Text("Config").foregroundStyle(.secondary); Text(value["config"].text).textSelection(.enabled) }
                            GridRow { Text("Your config file").foregroundStyle(.secondary); Text(value["user_config"].text).textSelection(.enabled) }
                            GridRow { Text("Version").foregroundStyle(.secondary); Text(value["version"].text) }
                            GridRow {
                                Text("Machine guard").foregroundStyle(.secondary)
                                Text(value["guard"].entries.map { "\($0.key.words) \($0.value.text)" }.joined(separator: " · "))
                            }
                        }
                        .pagePanel()
                        PageHeading(title: "Capacity")
                        VStack(alignment: .leading, spacing: 8) {
                            // CER-919 review r1 (C12): the stepper only shows while a ceiling is set (1 to 16); the toggle
                            // drops it, as the board's "Follow the machine" does.
                            Toggle("Follow the machine (no builder ceiling)", isOn: Binding(
                                get: { builders == 0 },
                                set: { builders = $0 ? 0 : (value["capacity"]["builders"].int ?? 2) }
                            ))
                            if builders > 0 {
                                Stepper(builderLabel(value["capacity"]), value: $builders, in: 1...16)
                            } else {
                                Text(builderLabel(value["capacity"])).foregroundStyle(.secondary)
                            }
                            Stepper("Heavy runs at once: \(heavy) (default \(value["capacity"]["heavy_default"].text))", value: $heavy, in: 1...8)
                            HStack {
                                TextField("Why", text: $why)
                                Button("Apply") {
                                    let current = value["capacity"]["builders"].int
                                    let args = JSON.args([
                                        "builders": builders == 0 || builders == current ? nil : .number(Double(builders)),
                                        "clear_builders": builders == 0 && current != nil ? .bool(true) : nil,
                                        "heavy": heavy == value["capacity"]["heavy"].int ? nil : .number(Double(heavy)),
                                        "why": Optional(why).json,
                                    ])
                                    Task { if await info.act(model, "capacity.set", args, done: "Capacity set") { why = "" } }
                                }
                                .disabled(info.acting || (builders == (value["capacity"]["builders"].int ?? 0) && heavy == value["capacity"]["heavy"].int))
                            }
                            if let error = info.error { Text(error).foregroundStyle(.orange) }
                        }
                        .pagePanel()
                        .onAppear { syncCapacity(value) }
                        .onChange(of: info.value) { _, new in if let new { syncCapacity(new) } }
                    }
                    PageHeading(title: "Runtime settings", count: list.count)
                    ForEach(Array(list.array.enumerated()), id: \.offset) { _, setting in
                        SettingRow(setting: setting, data: settings, model: model)
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(info, model, every: 30)
        .keepsFresh(settings, model, every: 30)
    }

    /// CER-919: no ceiling (0 here) means builders follow the machine's measured room.
    private func builderLabel(_ capacity: JSON) -> String {
        let now = builders == 0 ? "no ceiling, the machine decides" : "\(builders)"
        let file = capacity["builders_default"].isNull ? "" : " (loom.toml sets \(capacity["builders_default"].text))"
        return "Builders at once: \(now)\(file)"
    }

    private func syncCapacity(_ value: JSON) {
        builders = value["capacity"]["builders"].int ?? 0
        heavy = value["capacity"]["heavy"].int ?? heavy
    }
}

private struct SettingRow: View {
    let setting: JSON
    let data: PageData
    let model: TodayModel
    @State private var draft = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text(setting["key"].text).font(.callout.monospaced())
                if setting["from"].string == "set" { StateChip("set", tint: .blue) }
                Spacer()
                if setting["kind"].string == "flag" {
                    Toggle("", isOn: Binding(get: { setting["value"].string == "true" || setting["value"].string == "on" }, set: { on in
                        save(on ? "true" : "false")
                    }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                } else {
                    TextField(setting["default"].text, text: $draft)
                        .frame(width: 180)
                        .onSubmit { save(draft) }
                    Button("Set") { save(draft) }.disabled(draft.isEmpty || draft == setting["value"].string || data.acting)
                }
            }
            Text(setting["about"].text).font(.caption).foregroundStyle(.secondary)
            if let by = setting["set_by"].string {
                Text("Set by \(by)\(setting["why"].string.map { ": \($0)" } ?? "")").font(.caption2).foregroundStyle(.tertiary)
            }
        }
        .padding(.vertical, 4)
        .onAppear { draft = setting["value"].string ?? "" }
        .onChange(of: setting["value"]) { _, value in draft = value.string ?? "" }
    }

    private func save(_ value: String) {
        Task { await data.act(model, "settings.set", ["key": setting["key"], "value": .string(value)], done: "\(setting["key"].text) set") }
    }
}
