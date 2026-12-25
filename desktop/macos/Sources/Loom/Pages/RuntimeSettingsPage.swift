import SwiftUI

/// loom's own settings: how many builders and heavy runs go at once, every runtime setting with where its value came
/// from, and this Mac's version, config files and guard. Each change is the owner's; loom's core says which ask for
/// Touch ID (`needs_proof`), and only those carry the mark.
struct RuntimeSettingsPage: View {
    let model: TodayModel
    @State private var info = PageData(.settingsGet)
    @State private var settings = PageData(.settingsList)
    @State private var builders = 0
    @State private var heavy = 0
    @State private var why = ""

    var body: some View {
        PageBody(data: settings, title: "loom’s settings") { list in
            SettingsPane(title: "loom", lead: SettingProof.lead(list.array)) {
                if let value = info.value { capacity(value["capacity"]) }
                ForEach(PlainWords.Setting.groups, id: \.title) { group in
                    let rows = list.array.filter { PlainWords.Setting.group(of: $0["key"].text) == group.title }
                    if !rows.isEmpty {
                        SettingsGroup(title: group.title, note: group.note) {
                            ForEach(rows, id: \.["key"]) { setting in SettingRow(setting: setting, data: settings, model: model) }
                        }
                    }
                }
                if let value = info.value {
                    SettingsGroup(title: "This Mac") {
                        SettingsLine(title: "Version") { Text(value["version"].text).monospacedDigit().foregroundStyle(Ink.secondary) }
                        path("Team config", value["config"].text)
                        path("Your config", value["user_config"].text)
                        ForEach(value["guard"].entries, id: \.key) { rule in
                            SettingsLine(title: rule.key.sentence) { Text(rule.value.text).foregroundStyle(Ink.secondary) }
                        }
                    }
                }
            }
        }
        .keepsFresh(info, model, every: 30)
        .keepsFresh(settings, model, every: 30)
    }

    private func path(_ title: String, _ path: String) -> some View {
        SettingsLine(title: title, detail: path) {
            CopyButton(help: "Copy the path") { path }
            IconButton("folder", help: "Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) }
        }
    }

    /// Builders at 0 means no ceiling: they follow the machine's measured room.
    private func capacity(_ now: JSON) -> some View {
        let current = now["builders"].int
        let changed = builders != (current ?? 0) || heavy != now["heavy"].int
        return SettingsGroup(title: "Capacity", note: "Builders past the limit wait in the queue; heavy runs take the machine lock one at a time.") {
            SettingsLine(title: "Follow the machine", detail: "No builder ceiling: the machine's measured room decides") {
                Toggle("Follow the machine", isOn: Binding(get: { builders == 0 }, set: { builders = $0 ? 0 : (current ?? 2) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .controlSize(.small)
            }
            if builders > 0 {
                SettingsLine(title: "Builders at once", detail: builderDefault(now)) {
                    Stepper(value: $builders, in: 1...16) { Text("\(builders)").monospacedDigit().frame(minWidth: 20, alignment: .trailing) }
                }
            }
            SettingsLine(title: "Heavy runs at once", detail: "\(now["heavy_default"].text) unless you change it") {
                Stepper(value: $heavy, in: 1...8) { Text("\(heavy)").monospacedDigit().frame(minWidth: 20, alignment: .trailing) }
            }
            if changed {
                SettingsLine(title: "Why") {
                    TextField("Why", text: $why, prompt: Text("Say why, for the record")).textFieldStyle(.roundedBorder).labelsHidden().frame(width: 220)
                    ActionButton("Apply") {
                        let args = JSON.args([
                            "builders": builders == 0 || builders == current ? nil : .number(Double(builders)),
                            "clear_builders": builders == 0 && current != nil ? .bool(true) : nil,
                            "heavy": heavy == now["heavy"].int ? nil : .number(Double(heavy)),
                            "why": Optional(why).json,
                        ])
                        if await info.act(model, .capacitySet, args, done: "Capacity set") { why = "" }
                    }
                    .buttonStyle(.primary)
                }
                .transition(.opacity)
            }
        }
        .motion(Motion.fold, value: changed)
        .onChange(of: [now["builders"], now["heavy"]], initial: true) {
            builders = now["builders"].int ?? 0
            heavy = now["heavy"].int ?? heavy
        }
    }

    private func builderDefault(_ now: JSON) -> String {
        now["builders_default"].isNull ? "loom.toml sets no ceiling" : "\(now["builders_default"].text) unless you change it"
    }
}

/// One runtime setting: its name, what it does and who set it, and a switch or a field.
private struct SettingRow: View {
    let setting: JSON
    let data: PageData
    let model: TodayModel
    @State private var draft = ""

    var body: some View {
        let copy = PlainWords.Setting.words[setting["key"].text]
        SettingsLine(title: copy?.title ?? setting["key"].text.replacingOccurrences(of: ".", with: " ").replacingOccurrences(of: "_", with: " ").sentence,
                     detail: (copy?.detail ?? setting["about"].text) + by) {
            if SettingProof.needed(setting) { proofMark }
            if setting["kind"].string == "flag" {
                Toggle(setting["key"].text, isOn: Binding(get: { ["true", "on"].contains(setting["value"].string) }, set: { save($0 ? "true" : "false") }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .controlSize(.small)
            } else {
                HStack(spacing: 8) {
                    if draft != shown && !draft.isEmpty {
                        Button("Set") { save(draft) }.buttonStyle(.secondary).transition(.opacity)
                    }
                    TextField(setting["key"].text, text: $draft, prompt: Text(setting["default"].text))
                        .textFieldStyle(.roundedBorder)
                        .labelsHidden()
                        .multilineTextAlignment(.trailing)
                        .frame(width: isList ? 240 : 120)
                        .onSubmit { save(draft) }
                }
                .motion(Motion.hover, value: draft != shown)
            }
        }
        .help("loom config: \(setting["key"].text)")
        .onChange(of: setting["value"], initial: true) { _, _ in draft = shown }
    }

    /// Beside the control, for a setting whose change asks for Touch ID.
    private var proofMark: some View {
        Image(systemName: "touchid")
            .foregroundStyle(Ink.tertiary)
            .help("Changing it asks for your Touch ID")
            .accessibilityLabel("Asks for Touch ID")
    }

    /// A list setting ("qa,prod,production") reads as words, "qa, prod, production", in a field wide enough for it.
    private var isList: Bool { (setting["value"].string ?? setting["default"].text).contains(",") }
    private var shown: String {
        let value = setting["value"].string ?? ""
        return isList ? value.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.joined(separator: ", ") : value
    }

    /// Who set it and why, when it is not the default.
    private var by: String {
        guard let who = setting["set_by"].string ?? setting["from"].string, !who.isEmpty, who != "default" else { return "" }
        return " Set by \(who)\(setting["why"].string.map { ": \($0)" } ?? "")."
    }

    private func save(_ value: String) {
        let value = isList ? value.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: ",") : value
        Task { await data.act(model, .settingsSet, ["key": setting["key"], "value": .string(value)], done: "Setting saved") }
    }
}

/// Which settings ask for Touch ID, as loom says it on each (`needs_proof`); the app never judges it.
enum SettingProof {
    static func needed(_ setting: JSON) -> Bool { setting["needs_proof"].bool }

    /// The page's lead: what a change asks for, only as far as loom says it does.
    static func lead(_ settings: [JSON]) -> String {
        let lead = "Limits and rules for the agents on this Mac."
        return settings.contains(where: needed) ? lead + " A change marked with Touch ID asks for it first; the rest save at once." : lead
    }
}
