import AppKit
import SwiftUI

/// What every pane reads: loom's settings (`settings.list`), the rest of its setup (`settings.get`) and the window's
/// model. The Settings window loads them once for all its panes, so search sees every setting.
struct SettingsData {
    let model: TodayModel
    let settings: PageData
    let info: PageData

    var rows: [SettingRowModel] { (settings.value?.array ?? []).map(SettingRowModel.init) }

    func rows(in section: SettingsSection) -> [SettingRowModel] { rows.filter { $0.section == section } }

    /// The loom.toml a hand-only limit is edited in: the user's own, else the one this loom runs on.
    var configFile: URL? {
        let path = info.value?["user_config"].string ?? info.value?["config"].string
        return path.map { URL(fileURLWithPath: $0) }
    }
}

/// A section of loom settings with nothing besides its rows, grouped by what their keys start with.
struct RegistryPane: View {
    let section: SettingsSection
    let data: SettingsData

    var body: some View {
        let rows = data.rows(in: section)
        SettingsPane(title: section.title, lead: section.lead) {
            if rows.isEmpty {
                Text("loom has no settings here yet.").font(TextStyle.body).foregroundStyle(Ink.secondary)
            }
            ForEach(Self.groups(rows), id: \.title) { group in
                SettingRows(title: group.title, rows: group.rows, data: data.settings, model: data.model)
            }
        }
    }

    /// Rows by the first part of their key ("delivery", "session"), in the order loom lists them.
    static func groups(_ rows: [SettingRowModel]) -> [(title: String, rows: [SettingRowModel])] {
        var out: [(title: String, rows: [SettingRowModel])] = []
        for row in rows {
            let title = groupTitle(row.key)
            if let at = out.firstIndex(where: { $0.title == title }) { out[at].rows.append(row) } else { out.append((title, [row])) }
        }
        return out
    }

    private static func groupTitle(_ key: String) -> String {
        switch key.components(separatedBy: ".").first ?? "" {
        case "cockpit": "Questions to you"
        case "delivery": "Messages between agents"
        case "room": "Room"
        case "rules": "Repo rules in agents’ context"
        case "session": "Sessions"
        case "owner": "Proving it’s you"
        case "team": "What teammates may do"
        case "sync": "Syncing GitHub"
        case "cards": "Agent cards"
        case "scheduler", "clean": "Builds and clean-up"
        case "capacity", "load": "Load"
        case let prefix: prefix.isEmpty ? "More" : prefix.sentence
        }
    }
}

struct GeneralPane: View {
    @AppStorage(Preference.appearance.rawValue) private var appearance = Appearance.system
    @AppStorage(Preference.accent.rawValue) private var accent = Accent.system

    var body: some View {
        SettingsPane(title: SettingsSection.general.title, lead: SettingsSection.general.lead) {
            SettingsGroup {
                SettingsLine(title: "Appearance", detail: appearance == .system ? "Follows macOS" : nil) {
                    Segments(selection: $appearance, options: Appearance.allCases.map { ($0, $0.title) })
                }
                SettingsLine(title: "Accent colour", detail: accent.title) {
                    HStack(spacing: 7) {
                        ForEach(Accent.allCases) { choice in
                            Button { accent = choice } label: {
                                Circle()
                                    .fill(choice.color.map(AnyShapeStyle.init) ?? AnyShapeStyle(AngularGradient(colors: [.red, .orange, .yellow, .green, .blue, .purple, .red], center: .center)))
                                    .frame(width: 16, height: 16)
                                    .overlay(Circle().strokeBorder(.black.opacity(0.12)))
                                    .padding(3)
                                    .overlay(Circle().strokeBorder(accent == choice ? Ink.strongLine : .clear, lineWidth: 2))
                            }
                            .buttonStyle(.plain(scale: 0.9))
                            .help(choice.title)
                            .accessibilityLabel(choice.title)
                            .accessibilityAddTraits(accent == choice ? .isSelected : [])
                        }
                    }
                }
            }
        }
    }
}

/// What agents may do without the owner: full throttle, who decides and merges, the principle checks, laws,
/// agents' full access and the workshop yard.
struct AutonomyPane: View {
    let data: SettingsData
    @State private var laws = PageData(.townLaws)

    var body: some View {
        let rows = data.rows(in: .autonomy)
        let keyed = { (keys: [String]) in rows.filter { keys.contains($0.key) } }
        let whoDecides = rows.filter { $0.key.hasPrefix("decide.") || $0.key.hasPrefix("merge.") || $0.key.hasPrefix("gates.") }
        let principles = rows.filter { $0.key.hasPrefix("principles.") }
        let shown = Set((keyed(["self.github_logins"]) + whoDecides + principles).map(\.key))
        SettingsPane(title: SettingsSection.autonomy.title, lead: SettingsSection.autonomy.lead) {
            SettingsGroup(title: "Full throttle", note: "Each choice asks for your Touch ID. It covers only repos under your GitHub logins.") {
                FullThrottleSwitch(model: data.model)
                ForEach(keyed(["self.github_logins"])) { row in
                    SettingRow(row: row, data: data.settings, model: data.model,
                               inForce: ThrottleState(data.model.snapshot?.throttle).reach.inForce)
                }
            }
            SettingRows(title: "Who decides and merges", rows: whoDecides, data: data.settings, model: data.model)
            SettingRows(title: "Principles", note: "Checks loom holds plans, reviews and agents’ reports to.", rows: principles,
                        data: data.settings, model: data.model)
            lawsGroup
            SettingsGroup(title: "Agents’ full access") {
                if let info = data.info.value { grant(info["grant"]) } else { reading }
            }
            SettingsGroup(title: "Workshop yard") {
                if let info = data.info.value { yard(info["yard"]) } else { reading }
            }
            SettingRows(title: "More", rows: rows.filter { !shown.contains($0.key) }, data: data.settings, model: data.model)
        }
        .keepsFresh(laws, data.model, every: 30)
    }

    private var lawsGroup: some View {
        SettingsGroup(title: "Laws", note: "A law answers every ask of its kind for you. You make one from an ask; revoking it sends those asks back to you.") {
            let all = laws.value?.array ?? []
            if all.isEmpty {
                SettingsLine(title: laws.value == nil ? "Reading laws" : "No laws yet",
                             detail: laws.loadError.map { "loom can’t read its laws: \($0)" }) { EmptyView() }
            }
            ForEach(all, id: \.["id"].text) { law in
                let revoked = !law["revoked_at"].isNull
                SettingsLine(title: law["label"].text, detail: Self.lawLine(law)) {
                    if !revoked {
                        ActionButton("Revoke", help: "Asks of this kind wait for you again") {
                            await laws.act(data.model, .townLawRevoke, ["law": law["id"]], done: "Law revoked")
                        }
                        .buttonStyle(.secondary)
                        .accessibilityLabel("Revoke the law \(law["label"].text)")
                    }
                }
            }
        }
    }

    private var reading: some View {
        SettingsLine(title: "Reading…", detail: data.info.loadError.map { "loom can’t read it: \($0)" }) { EmptyView() }
    }

    /// "Answered 4 asks, made 19 Dec" and "Revoked" when it was.
    static func lawLine(_ law: JSON) -> String {
        let uses = law["uses"].int ?? 0
        var line = "Answered \(uses) ask\(uses == 1 ? "" : "s")"
        if let made = law["made_at"].date { line += ", made \(Clock.when(made))" }
        if let revoked = law["revoked_at"].date { line += ". Revoked \(Clock.when(revoked))" }
        return line
    }

    @ViewBuilder
    private func grant(_ grant: JSON) -> some View {
        if grant.isNull {
            SettingsLine(title: "No agent has full access",
                         detail: "Agents pass none of your owner checks. Granting it is a critical act you take in a terminal, with Touch ID.") { EmptyView() }
        } else {
            let until = grant["until"].date.map { " until \(Clock.when($0))" } ?? ""
            SettingsLine(title: "Agents have full access\(until)",
                         detail: "Granted by \(grant["granted_by"].text). They pass your everyday owner checks; critical acts still ask you.") { EmptyView() }
        }
    }

    @ViewBuilder
    private func yard(_ yard: JSON) -> some View {
        if !yard.isNull {
            SettingsLine(title: "\(yard["used"].int ?? 0) of \(yard["slots"].int ?? 0) plots open",
                         detail: "\(yard["spent"].int ?? 0) of \(yard["budget"].int ?? 0) minutes of the yard’s budget spent. The budget is loom’s own, not a setting.") { EmptyView() }
        }
    }
}

/// How much this Mac builds at once, its build and clean-up settings, and the guards only loom.toml sets.
struct MachinePane: View {
    let data: SettingsData

    var body: some View {
        let rows = data.rows(in: .machine)
        SettingsPane(title: SettingsSection.machine.title, lead: SettingsSection.machine.lead) {
            if let info = data.info.value { CapacityGroup(model: data.model, info: data.info, now: info["capacity"]) }
            ForEach(RegistryPane.groups(rows), id: \.title) { group in
                SettingRows(title: group.title, rows: group.rows, data: data.settings, model: data.model)
            }
            if let guards = data.info.value?["guard"], !guards.entries.isEmpty {
                SettingsGroup(title: "Disk, memory and load guards",
                              note: "loom holds builds back when the Mac runs short. Only you change these, by hand in loom.toml: an agent can’t change them from here.") {
                    ForEach(guards.entries, id: \.key) { rule in
                        SettingsLine(title: Self.guardTitles[rule.key] ?? rule.key.replacingOccurrences(of: "_", with: " ").sentence) {
                            Text(Self.shown(rule.value)).font(TextStyle.body).monospacedDigit().foregroundStyle(Ink.secondary)
                        }
                    }
                    SettingsLine(title: "Change them", detail: data.configFile?.path) {
                        Button("Edit in loom.toml") { ConfigFile.open(data.configFile) }
                            .buttonStyle(.secondary)
                            .disabled(data.configFile == nil)
                    }
                }
            }
        }
    }

    static let guardTitles = [
        "min_disk_gb": "Free disk floor, in GB",
        "min_free_memory_gb": "Free memory floor, in GB",
        "max_swap_gb": "Most swap in use, in GB",
        "max_load": "Highest load average",
    ]

    private static func shown(_ value: JSON) -> String {
        switch value {
        case .null: "Not set"
        case .array(let items): items.map(\.text).joined(separator: ", ")
        case .object: "Set"
        default: value.text
        }
    }
}

/// Builders at once and heavy runs at once, with why, through `capacity.set`. Builders at 0 means no ceiling.
private struct CapacityGroup: View {
    let model: TodayModel
    let info: PageData
    let now: JSON
    @State private var builders = 0
    @State private var heavy = 0
    @State private var why = ""

    var body: some View {
        let current = now["builders"].int
        let changed = builders != (current ?? 0) || heavy != now["heavy"].int
        SettingsGroup(title: "Builders and heavy runs", note: "Builders past the limit wait in the queue; heavy runs take the machine lock one at a time.") {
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
}

/// Everything else, and where loom's files are.
struct AdvancedPane: View {
    let data: SettingsData

    var body: some View {
        SettingsPane(title: SettingsSection.advanced.title, lead: SettingsSection.advanced.lead) {
            ForEach(RegistryPane.groups(data.rows(in: .advanced)), id: \.title) { group in
                SettingRows(title: group.title, rows: group.rows, data: data.settings, model: data.model)
            }
            if let value = data.info.value {
                SettingsGroup(title: "This Mac") {
                    SettingsLine(title: "Version") { Text(value["version"].text).monospacedDigit().foregroundStyle(Ink.secondary) }
                    path("Team config", value["config"].text)
                    path("Your config", value["user_config"].text)
                }
            }
        }
    }

    private func path(_ title: String, _ path: String) -> some View {
        SettingsLine(title: title, detail: path) {
            CopyButton(help: "Copy the path") { path }
            IconButton("folder", help: "Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) }
        }
    }
}

/// What search found, by section: loom settings editable in place, and the other places with a way there.
struct SettingsResults: View {
    let query: String
    let data: SettingsData
    let show: (SettingsSection) -> Void

    var body: some View {
        let rows = data.rows.filter { $0.matches(query) }
        let places = SettingsPlace.all.filter { $0.matches(query) }
        SettingsPane(title: "Results for “\(query)”", lead: rows.isEmpty && places.isEmpty ? "No setting matches. Try fewer or other words." : nil) {
            ForEach(SettingsSection.allCases) { section in
                let found = places.filter { $0.section == section }
                let settings = rows.filter { $0.section == section }
                if !found.isEmpty || !settings.isEmpty {
                    SettingsGroup(title: section.title) {
                        ForEach(found) { place in
                            SettingsLine(title: place.title, detail: "In \(section.title)") {
                                Button("Show") { show(section) }
                                    .buttonStyle(.secondary)
                                    .accessibilityLabel("Show \(place.title) in \(section.title)")
                            }
                        }
                        ForEach(settings) { SettingRow(row: $0, data: data.settings, model: data.model) }
                    }
                }
            }
        }
    }
}

/// The repos loom follows, as configured, whether or not GitHub is signed in, each with the clone loom reads it in.
struct FollowedRepos: View {
    let model: TodayModel
    /// The last Change… that failed: the repo and why.
    @State private var failed: (repo: String, why: String)?

    var body: some View {
        SettingsGroup(title: "Repos loom follows",
                      note: "From [gh.repos] in loom.toml. Repos you pick above are added there. loom finds each repo’s clone in the folders your sessions work in; Change… picks it yourself.") {
            if model.shell.spaces.isEmpty {
                SettingsLine(title: "No repos yet", detail: "Connect GitHub above and pick the repos loom should follow.") { EmptyView() }
            }
            ForEach(model.shell.spaces) { space in
                SettingsLine(title: space.repo, detail: Self.detail(space)) {
                    ActionButton("Change…", help: "Choose the folder of this repo’s clone") { await change(space) }
                        .buttonStyle(.secondary)
                        .accessibilityLabel("Change the clone of \(space.repo)")
                }
                if let failed, failed.repo == space.repo {
                    SettingsLine(title: "The clone of \(space.repo) did not change", detail: failed.why) { EmptyView() }
                }
            }
        }
    }

    /// "Called app in loom. Clone: ~/src/app, found by loom", or why it has none.
    static func detail(_ space: Space) -> String {
        var parts: [String] = []
        if space.key != space.name { parts.append("Called \(space.key) in loom") }
        switch (space.clone, space.cloneFound ?? false, space.cloneConfigured) {
        case let (dir?, true, _): parts.append("Clone: \(dir), found by loom")
        case let (dir?, false, _): parts.append("Clone: \(dir)")
        case let (nil, _, set?): parts.append("loom.toml names \(set) as its clone, which isn’t a checkout here: Change… picks another")
        case (nil, _, nil): parts.append("No clone yet: loom finds one once a session works in it")
        }
        return parts.joined(separator: ". ")
    }

    private func change(_ space: Space) async {
        guard let client = model.client else {
            fail(space, "loom isn’t open in this window yet. Try again in a moment.")
            return
        }
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Use This Clone"
        panel.message = "Choose the folder of your clone of \(space.repo)"
        if let dir = space.clone ?? space.cloneConfigured { panel.directoryURL = URL(fileURLWithPath: dir) }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let _: Space = try await client.call(.githubCloneSet, arguments: CloneSet(key: space.key, dir: url.path))
            failed = nil
            await model.loadSpaces()
        } catch {
            fail(space, error.localizedDescription)
        }
    }

    private func fail(_ space: Space, _ why: String) {
        failed = (space.repo, why)
        AccessibilityNotification.Announcement("The clone of \(space.repo) did not change. \(why)").post()
    }
}

private nonisolated struct CloneSet: Encodable, Sendable {
    let key: String
    let dir: String
}
