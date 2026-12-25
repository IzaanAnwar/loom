import AppKit
import SwiftUI

/// The owner's limits, beside what they hold back: builders at once (or no ceiling, following the machine's measured
/// room) and heavy runs at once, set through `capacity.set` with why. `info` is loom's `settings.get`; until it has
/// answered there is nothing to show, so nothing can be applied over values the owner never saw.
struct CapacityEditor: View {
    let model: TodayModel
    let info: PageData

    var body: some View {
        if let now = info.value?["capacity"], !now.isNull {
            CapacityLines(model: model, info: info, now: now)
        }
    }
}

private struct CapacityLines: View {
    let model: TodayModel
    let info: PageData
    let now: JSON
    @State private var builders = 0
    @State private var heavy = 1
    @State private var why = ""

    var body: some View {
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
                if let file = LoomToml.file(value) {
                    SettingsLine(title: "Change them", detail: file.path) {
                        Button("Edit in loom.toml") { LoomToml.open(file) }
                            .buttonStyle(.secondary)
                            .help("Opens loom.toml in your editor")
                    }
                } else if let file = LoomToml.userFile(value) {
                    SettingsLine(title: "Change them", detail: "No loom.toml yet. Create one at \(file.path) with these values commented out, then uncomment what you change.") {
                        Button("Create loom.toml") {
                            if LoomToml.create(file, guards: value["guard"]) { LoomToml.open(file) }
                        }
                        .buttonStyle(.secondary)
                        .help("Writes a loom.toml whose lines are all comments, and opens it")
                    }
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

    /// Where the owner's own loom.toml goes when there is none yet.
    static func userFile(_ settings: JSON) -> URL? {
        settings["user_config"].string.map { URL(fileURLWithPath: $0) }
    }

    /// A new loom.toml holding only comments, each guard at its value now, so nothing changes until the owner
    /// uncomments a line. Never replaces a file that is there.
    static func template(_ guards: JSON) -> String {
        var lines = ["# loom's settings on this Mac. Each line is a comment: remove the # to change a value.", "", "[guard]"]
        for (key, title) in GuardRows.shown where !guards[key].isNull {
            let value = guards[key].string.map { "\"\($0)\"" } ?? guards[key].text
            lines += ["# \(title)", "# \(key) = \(value)"]
        }
        return lines.joined(separator: "\n") + "\n"
    }

    static func create(_ file: URL, guards: JSON) -> Bool {
        guard !FileManager.default.fileExists(atPath: file.path) else { return true }
        do {
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(template(guards).utf8).write(to: file, options: .withoutOverwriting)
            return true
        } catch {
            return false
        }
    }

    /// In the app the Mac opens .toml files with, else TextEdit.
    static func open(_ file: URL) {
        if NSWorkspace.shared.urlForApplication(toOpen: file) != nil {
            NSWorkspace.shared.open(file)
        } else {
            NSWorkspace.shared.open([file], withApplicationAt: URL(fileURLWithPath: "/System/Applications/TextEdit.app"),
                                    configuration: NSWorkspace.OpenConfiguration())
        }
    }
}
