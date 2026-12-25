import AppKit
import SwiftUI

/// The owner's limits, beside what they hold back: builders at once (or no ceiling, following the machine's measured
/// room) and heavy runs at once, set through `capacity.set` with why. `info` is loom's `settings.get`.
struct CapacityEditor: View {
    let model: TodayModel
    let info: PageData
    @State private var builders = 0
    @State private var heavy = 1
    @State private var why = ""

    var body: some View {
        let now = info.value?["capacity"] ?? .null
        let current = now["builders"].int
        let changed = builders != (current ?? 0) || heavy != now["heavy"].int
        SettingsGroup(title: "Your limits", note: "Builders past the limit wait in the queue; heavy runs take the machine’s slots one at a time.") {
            SettingsLine(title: "Follow the machine", detail: "No builder ceiling: the machine’s measured room decides") {
                Toggle("Follow the machine", isOn: Binding(get: { builders == 0 }, set: { builders = $0 ? 0 : (current ?? 2) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .controlSize(.small)
            }
            if builders > 0 {
                SettingsLine(title: "Builders at once", detail: now["builders_default"].isNull ? "loom.toml sets no ceiling" : "\(now["builders_default"].text) unless you change it") {
                    Stepper(value: $builders, in: 1...16) { Text("\(builders)").monospacedDigit().frame(minWidth: 20, alignment: .trailing) }
                        .accessibilityLabel("Builders at once")
                        .accessibilityValue("\(builders)")
                }
            }
            SettingsLine(title: "Heavy runs at once", detail: "\(now["heavy_default"].text) unless you change it") {
                Stepper(value: $heavy, in: 1...8) { Text("\(heavy)").monospacedDigit().frame(minWidth: 20, alignment: .trailing) }
                    .accessibilityLabel("Heavy runs at once")
                    .accessibilityValue("\(heavy)")
            }
            if changed {
                SettingsLine(title: "Why", detail: "Kept with the change, for the record") {
                    TextField("Why", text: $why, prompt: Text("Say why")).textFieldStyle(.roundedBorder).labelsHidden().frame(width: 220)
                    ActionButton("Apply") {
                        let act = OwnerAct.capacity(builders: builders, was: current, heavy: heavy, wasHeavy: now["heavy"].int, why: why)
                        if await info.perform(act, model) { why = "" }
                    }
                    .buttonStyle(.primary)
                    .keyboardShortcut(.defaultAction)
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
}

/// The guards that protect the machine (the free disk floor, memory, swap, load): shown with their values, and
/// changed only by the owner, by hand in loom.toml. The app opens the file and never writes them.
struct GuardRows: View {
    let info: PageData

    var body: some View {
        if let value = info.value, !value["guard"].entries.isEmpty {
            SettingsGroup(title: "Guards", note: "loom holds builds back when the Mac runs short. Only you change these, in loom.toml; the app never writes them.") {
                ForEach(Self.shown, id: \.key) { key, title in
                    let rule = value["guard"][key]
                    if !rule.isNull {
                        SettingsLine(title: title) {
                            Text(rule.text).font(TextStyle.body).monospacedDigit().foregroundStyle(Ink.secondary)
                        }
                    }
                }
                let file = LoomToml.file(value)
                SettingsLine(title: "Change them", detail: file?.path ?? "No loom.toml on this Mac yet") {
                    Button("Edit in loom.toml") { if let file { NSWorkspace.shared.open(file) } }
                        .buttonStyle(.secondary)
                        .off(file == nil ? "No loom.toml on this Mac yet" : nil)
                        .help("Opens loom.toml in your editor")
                }
            }
        }
    }

    /// The guards a person reads, in order, by their loom.toml keys.
    static let shown: [(key: String, title: String)] = [
        ("min_disk_gb", "Free disk floor, in GB"),
        ("min_free_memory_pct", "Free memory floor, in %"),
        ("max_swap_gb", "Most swap while memory is short, in GB"),
        ("max_load_1m", "Highest load"),
        ("wait", "How long a heavy run waits for the machine"),
    ]
}

/// The loom.toml a guard is edited in: the owner's own, else the one this loom runs on, whichever exists.
enum LoomToml {
    static func file(_ settings: JSON) -> URL? {
        [settings["user_config"].string, settings["config"].string].compactMap { $0 }
            .map { URL(fileURLWithPath: $0) }
            .first { FileManager.default.fileExists(atPath: $0.path) }
    }
}
