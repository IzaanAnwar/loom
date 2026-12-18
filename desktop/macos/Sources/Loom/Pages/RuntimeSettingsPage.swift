// Adapted from loom's web board settings page (routes/settings); layout after OpenBoard's settings (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// loom's own settings: how many builders and heavy runs go at once, every runtime setting with where its value came
/// from, and this Mac's version, config files and guard. Each change is the owner's and asks for Touch ID in loom's
/// core.
struct RuntimeSettingsPage: View {
    let model: TodayModel
    @State private var info = PageData("settings.get")
    @State private var settings = PageData("settings.list")
    @State private var builders = 0
    @State private var heavy = 0
    @State private var why = ""

    var body: some View {
        PageBody(data: settings, title: "loom’s settings") { list in
            SettingsPane(title: "Loom", lead: "Limits and rules for the agents on this Mac. Each change asks for your Touch ID.") {
                if let value = info.value { capacity(value["capacity"]) }
                ForEach(SettingCopy.groups, id: \.title) { group in
                    let rows = list.array.filter { SettingCopy.group(of: $0["key"].text) == group.title }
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

    private func capacity(_ now: JSON) -> some View {
        let changed = builders != now["builders"].int || heavy != now["heavy"].int
        return SettingsGroup(title: "Capacity", note: "Builders past the limit wait in the queue; heavy runs take the machine lock one at a time.") {
            SettingsLine(title: "Builders at once", detail: "\(now["builders_default"].text) unless you change it") {
                Stepper(value: $builders, in: 1...16) { Text("\(builders)").monospacedDigit().frame(minWidth: 20, alignment: .trailing) }
            }
            SettingsLine(title: "Heavy runs at once", detail: "\(now["heavy_default"].text) unless you change it") {
                Stepper(value: $heavy, in: 1...8) { Text("\(heavy)").monospacedDigit().frame(minWidth: 20, alignment: .trailing) }
            }
            if changed {
                SettingsLine(title: "Why") {
                    TextField("Why", text: $why, prompt: Text("Say why, for the record")).textFieldStyle(.roundedBorder).labelsHidden().frame(width: 220)
                    ActionButton("Apply") {
                        let args = JSON.args([
                            "builders": builders == now["builders"].int ? nil : .number(Double(builders)),
                            "heavy": heavy == now["heavy"].int ? nil : .number(Double(heavy)),
                            "why": Optional(why).json,
                        ])
                        if await info.act(model, "capacity.set", args, done: "Capacity set") { why = "" }
                    }
                    .buttonStyle(.primary)
                }
                .transition(.opacity)
            }
        }
        .motion(Motion.fold, value: changed)
        .onChange(of: [now["builders"], now["heavy"]], initial: true) {
            builders = now["builders"].int ?? builders
            heavy = now["heavy"].int ?? heavy
        }
    }
}

/// One runtime setting: its name, what it does and who set it, and a switch or a field.
private struct SettingRow: View {
    let setting: JSON
    let data: PageData
    let model: TodayModel
    @State private var draft = ""

    var body: some View {
        let copy = SettingCopy.words[setting["key"].text]
        SettingsLine(title: copy?.title ?? setting["key"].text.replacingOccurrences(of: ".", with: " ").replacingOccurrences(of: "_", with: " ").sentence,
                     detail: (copy?.detail ?? setting["about"].text) + by) {
            if setting["kind"].string == "flag" {
                Toggle(setting["key"].text, isOn: Binding(get: { ["true", "on"].contains(setting["value"].string) }, set: { save($0 ? "true" : "false") }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .controlSize(.small)
            } else {
                HStack(spacing: 8) {
                    if draft != setting["value"].string ?? "" && !draft.isEmpty {
                        Button("Set") { save(draft) }.buttonStyle(.secondary).transition(.opacity)
                    }
                    TextField(setting["key"].text, text: $draft, prompt: Text(setting["default"].text))
                        .textFieldStyle(.roundedBorder)
                        .labelsHidden()
                        .multilineTextAlignment(.trailing)
                        .frame(width: 120)
                        .onSubmit { save(draft) }
                }
                .motion(Motion.hover, value: draft != setting["value"].string ?? "")
            }
        }
        .help("loom config: \(setting["key"].text)")
        .onChange(of: setting["value"], initial: true) { _, value in draft = value.string ?? "" }
    }

    /// Who set it and why, when it is not the default.
    private var by: String {
        guard let who = setting["set_by"].string ?? setting["from"].string, !who.isEmpty, who != "default" else { return "" }
        return " Set by \(who)\(setting["why"].string.map { ": \($0)" } ?? "")."
    }

    private func save(_ value: String) {
        Task { await data.act(model, "settings.set", ["key": setting["key"], "value": .string(value)], done: "Setting saved") }
    }
}

/// Each runtime setting in plain words, grouped as a person thinks of them. A key loom adds later shows its own words
/// under "More".
enum SettingCopy {
    struct Group { let title: String; let note: String? }

    static let groups = [
        Group(title: "Questions to you", note: "How agents put questions to you, and when a question counts as already asked."),
        Group(title: "Messages between agents", note: nil),
        Group(title: "Your team", note: "What teammates’ laptops may send yours, and what yours shares with them."),
        Group(title: "GitHub", note: nil),
        Group(title: "This Mac", note: nil),
        Group(title: "More", note: nil),
    ]

    static func group(of key: String) -> String {
        switch key.components(separatedBy: ".").first ?? "" {
        case "cockpit", "gates": "Questions to you"
        case "delivery", "room", "cards": "Messages between agents"
        case "team": "Your team"
        case "sync": "GitHub"
        case "scheduler", "clean", "capacity", "load", "rules": "This Mac"
        default: "More"
        }
    }

    static let words: [String: (title: String, detail: String)] = [
        "cards.fresh_for": ("How long an agent’s request counts as new", "Requests newer than this show as waiting on an agent’s card."),
        "sync.gh_timeout": ("Give up on a GitHub call after", "A call that takes longer counts as a failed sync."),
        "sync.stale_after": ("GitHub data is stale after", "Older data is marked stale, with why and how to fix it."),
        "room.window": ("Room shows channels active within", "Repos and items with messages this recent get a channel in Room."),
        "room.page": ("Messages per page in Room", "How many messages a channel shows before Show Earlier Messages."),
        "cockpit.recent_window": ("Count a question as answered for", "A new question like one answered this recently takes that answer instead of asking you again."),
        "cockpit.min_question_words": ("Words a question to you needs", "So every question carries enough context to answer without looking anything up."),
        "cockpit.distinct_words": ("Words that make two questions different", "Two questions naming different ones of these are asked separately, however alike."),
        "cockpit.similar_pct": ("How alike two questions must be to count as one", "Shared words in percent; sharing an item or an asker counts extra."),
        "cockpit.hold": ("How long a question waits while you are away", "Before it goes to the session that stands in for you."),
        "gates.owner_only": ("Only you approve merges", "No agent, check or rule can pass a merge gate for you."),
        "cockpit.away_after": ("You count as away after", "Time with no prompt from you in a terminal."),
        "delivery.reply_by": ("Send an unanswered request again after", "The request is sent once more and its recipient woken."),
        "delivery.escalate_after": ("Pass an unanswered request up after", "It goes to the supervisor, and Today shows who isn’t answering."),
        "delivery.decision_stuck_after": ("Remind an agent of your open question after", "The agent that asked sees it once more and can put it to you again."),
        "delivery.unreachable_after": ("An agent counts as unreachable after", "Silence this long marks it unreachable, with the cause and the fix."),
        "scheduler.cache_ttl": ("Reuse a passing heavy run for", "The same command on the same code is not run again within this time."),
        "capacity.laptop_builders": ("Builders on this laptop", "All pools and accounts together; 0 means each pool keeps its own limit only."),
        "rules.loom_repo": ("The repo loom’s own code lives in", "Rules about loom itself apply to this repo."),
        "scheduler.target_root": ("Where builds go", "Each worktree builds into its own folder here."),
        "clean.auto_below_gb": ("Free disk at which loom cleans up by itself, in GB", "Below this, loom removes what is safe before a heavy run and says so in Room."),
        "clean.worktrees": ("Where agents’ worktrees live", "Merged, unchanged and unclaimed ones are removed when loom cleans up."),
        "rules.reinject_every": ("Remind agents of a repo’s rules every", "Tool calls between reminders, and after each compaction; 0 turns it off."),
        "rules.reinject_chars": ("Longest rules reminder, in characters", "The most one reminder may add to an agent’s context."),
        "load.max_items": ("Items one person or agent can hold now", "More than this shows them as overloaded."),
        "clean.build_idle": ("Remove a build folder idle for", "Once its worktree is gone."),
        "team.asks": ("Teammates’ agents may ask yours", "Off: their asks wait for you, and yours can’t ask them."),
        "team.handoffs": ("Teammates may hand you work", "Off: hand-overs and assignments wait for you."),
        "team.secrets": ("Teammates may send you secrets", "End-to-end encrypted, shown to you once."),
        "team.files": ("Teammates may send you files", "Up to 10 MB, end-to-end encrypted."),
        "team.by_work": ("Agents may reach teammates by item", "A message to an item, pull request or repo reaches the teammate’s session that holds it."),
        "team.claims": ("Share what your agents are working on", "Teammates see your claims, and a push into one of theirs warns."),
        "team.handoff_context": ("Hand-overs carry their context", "The handoff note, branch, pull requests and open asks go with the item."),
        "team.deps": ("Your items may wait on teammates’ items", "The agent holding yours hears when theirs merges or ships."),
        "team.attachments": ("Agents may send teammates’ agents files", "Logs, screenshots and diffs, up to 10 MB, end-to-end encrypted."),
        "team.receipts": ("Read receipts with teammates", "They see when you read their messages, and you see the same."),
    ]
}
