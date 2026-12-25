import Foundation

/// The Settings window's sections, in the order its sidebar lists them.
nonisolated enum SettingsSection: String, CaseIterable, Identifiable, Sendable {
    case general, notifications, autonomy, machine, sessions, team, github, agents, advanced

    var id: Self { self }

    var title: String {
        switch self {
        case .general: "General"
        case .notifications: "Notifications"
        case .autonomy: "Autonomy"
        case .machine: "Capacity and Machine"
        case .sessions: "Accounts and Sessions"
        case .team: "Team"
        case .github: "GitHub and Repos"
        case .agents: "Agents and Models"
        case .advanced: "Advanced"
        }
    }

    var symbol: String {
        switch self {
        case .general: "gearshape"
        case .notifications: "bell.badge"
        case .autonomy: "bolt"
        case .machine: "cpu"
        case .sessions: "person.crop.circle"
        case .team: "person.2"
        case .github: "arrow.triangle.branch"
        case .agents: "sparkles"
        case .advanced: "slider.horizontal.3"
        }
    }

    /// The line under the section's title.
    var lead: String {
        switch self {
        case .general: "How loom looks on this Mac."
        case .notifications: "How loom reaches you when you aren’t looking: notifications, the Dock and the menu bar."
        case .autonomy: "What agents may do without asking you, and what always waits for you."
        case .machine: "How much this Mac builds at once, and the limits that protect it."
        case .sessions: "How loom proves it is you, and how sessions reach you and each other."
        case .team: "What teammates’ laptops may send yours, and what yours shares with them."
        case .github: "Your GitHub account, the repos loom follows, and how it syncs them."
        case .agents: "How agents put questions to you, and what loom keeps in their context."
        case .advanced: "Everything else loom lets you change, and where its files are."
        }
    }

    /// The section a loom setting belongs in. A key loom adds later and nobody placed lands in Advanced, so every
    /// setting shows somewhere with no app change.
    static func of(key: String) -> SettingsSection {
        if let placed = placed[key] { return placed }
        switch key.components(separatedBy: ".").first ?? "" {
        case "principles", "decide", "merge", "gates": return .autonomy
        case "capacity", "scheduler", "clean", "load": return .machine
        case "session", "delivery", "owner": return .sessions
        case "team": return .team
        case "sync", "gh": return .github
        case "rules", "room", "cockpit", "cards": return .agents
        default: return .advanced
        }
    }

    /// Keys whose prefix alone puts them in the wrong place.
    private static let placed: [String: SettingsSection] = [
        "self.github_logins": .autonomy,
        "self.github_skip_orgs": .autonomy,
        "cockpit.away_after": .sessions,
        "cockpit.hold": .sessions,
        "rules.loom_repo": .github,
    ]
}

/// The kinds of value loom's settings hold (`settings::Kind`).
nonisolated enum SettingKind: String, Sendable {
    case duration, count, text, flag, list
}

/// One loom setting as its row shows it, from `settings.list`.
nonisolated struct SettingRowModel: Identifiable, Equatable, Sendable {
    let key: String
    let kind: SettingKind
    let value: String
    let defaultValue: String
    let title: String
    let detail: String
    /// Set by someone, not at loom's or loom.toml's default.
    let isChanged: Bool
    let setBy: String?
    let setAt: Date?
    let why: String?
    /// Changing it asks for Touch ID, as loom says (`needs_proof`).
    let needsProof: Bool

    var id: String { key }
    var section: SettingsSection { SettingsSection.of(key: key) }

    init(_ json: JSON) {
        key = json["key"].string ?? ""
        kind = SettingKind(rawValue: json["kind"].string ?? "") ?? .text
        value = json["value"].string ?? ""
        defaultValue = json["default"].string ?? ""
        let plain = Self.words[key]
        title = plain?.title ?? Self.title(of: key)
        detail = plain?.detail ?? (json["about"].string ?? "").replacingOccurrences(of: "`", with: "")
        isChanged = json["from"].string == "set"
        setBy = json["set_by"].string
        setAt = json["set_at"].date
        why = json["why"].string
        needsProof = json["needs_proof"].bool
    }

    /// A flag is on unless it says off, as loom reads it (`settings::flag`).
    var isOn: Bool { value.trimmingCharacters(in: .whitespaces) != "off" }

    /// The value a flag's switch sends.
    static func flagValue(_ on: Bool) -> String { on ? "on" : "off" }

    /// A list reads as "qa, prod, staging"; other values as they are.
    var shownValue: String { kind == .list ? Self.spaced(Self.withoutRepoIDs(value)) : value }

    /// A repo grant stores GitHub's id beside each name ("acme/app@123#ab12"); the row shows the names, which loom
    /// takes back unchanged.
    static func withoutRepoIDs(_ list: String) -> String {
        list.replacingOccurrences(of: #"@\d+(#[0-9a-fA-F]+)?"#, with: "", options: .regularExpression)
    }

    /// "Default 30m", or "No default" for an empty one.
    var defaultLine: String {
        let shown = kind == .list ? Self.spaced(defaultValue) : defaultValue
        if kind == .flag { return "Default: \(shown.isEmpty ? "on" : shown)" }
        return shown.isEmpty ? "Empty by default" : "Default: \(shown)"
    }

    /// "Changed by sam, 25 Dec, 14:02: why · Default: 30m", or nil at the default, where a row says nothing more.
    func changedLine(now: Date = .now, calendar: Calendar = .current) -> String? {
        guard isChanged else { return nil }
        var line = "Changed"
        if let setBy, !setBy.isEmpty { line += " by \(setBy)" }
        if let setAt { line += ", \(Clock.when(setAt, now: now, calendar: calendar))" }
        if let why, !why.isEmpty { line += ": \(why)" }
        return "\(line) · \(defaultLine)"
    }

    /// What VoiceOver says for its value, with the state in words.
    var spokenValue: String {
        let current = kind == .flag ? (isOn ? "On" : "Off") : (value.isEmpty ? "Empty" : shownValue)
        return isChanged ? "\(current), changed from the default" : "\(current), the default"
    }

    /// What the field sends: a list's entries trimmed and joined with commas, any other value trimmed.
    func stored(_ typed: String) -> String {
        guard kind == .list else { return typed.trimmingCharacters(in: .whitespaces) }
        return typed.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: ",")
    }

    /// Whether every word of `query` is in its title, description, key or value.
    func matches(_ query: String) -> Bool {
        SettingsSearch.matches(query, in: [title, detail, key, section.title, shownValue])
    }

    /// Edited as a list of entries, one row each: list settings and the comma-separated logins.
    var editsAsList: Bool { kind == .list || key == "self.github_logins" }

    /// Its entries, as the list editor shows them.
    var entries: [String] { SettingList.entries(kind == .list ? Self.withoutRepoIDs(value) : value) }

    /// The reset link's words: "Reset to 30m", "Reset to empty".
    var resetTitle: String {
        let shown = kind == .list ? Self.spaced(defaultValue) : defaultValue
        return "Reset to \(shown.isEmpty ? "empty" : shown)"
    }

    private static func spaced(_ list: String) -> String {
        list.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.joined(separator: ", ")
    }

    /// "cards.fresh_for" as "Cards fresh for", for a key with no plain words yet.
    static func title(of key: String) -> String {
        key.replacingOccurrences(of: ".", with: " ").replacingOccurrences(of: "_", with: " ").sentence
    }

    /// Plain titles and descriptions; a key missing here shows loom's own description.
    static let words: [String: (title: String, detail: String)] = [
        "owner.unlock_for": ("One Touch ID unlocks everyday acts for", "Critical acts (grants, full throttle, prod, secrets, money, who merges, deletes) still ask every time. At most 24h; 0 asks every time."),
        "self.github_logins": ("Your GitHub logins", "Full throttle lets agents merge in repos under these logins and the organisations they belong to. Comma-separated."),
        "self.github_skip_orgs": ("Organisations full throttle never covers", "Organisations of your logins whose repos always wait for you."),
        "decide.critical_only": ("Agents answer routine code questions themselves", "Naming, structure, style, tests and the like take the agent’s recommended option and are listed for you; anything about prod, money, secrets, deletes or access still waits."),
        "merge.agent_repos": ("Repos where agents merge their own ready PRs", "Every other repo’s ready PR waits for you to merge. * means every repo."),
        "merge.local_proof_repos": ("Repos that may merge on loom’s own checks", "When GitHub won’t start CI, loom’s passing local runs of the repo’s checks count instead; a red CI still blocks."),
        "principles.first_principles": ("Ask for first principles", "Plans, reviews and agents’ questions to you must say what they inherited and why it is right, or loom refuses them."),
        "principles.no_self_limits": ("No self-limiting", "A subagent that claims it can’t, with nothing tried, is sent back once to do the work or prove the limit."),
        "principles.skip_repos": ("Repos without the principle checks", "Both checks stay off in these repos even when switched on."),
        "cards.fresh_for": ("How long an agent’s request counts as new", "Requests newer than this show as waiting on an agent’s card."),
        "sync.gh_timeout": ("Give up on a GitHub call after", "A call that takes longer counts as a failed sync."),
        "sync.ci_settle": ("Wait for late checks for", "A PR’s CI counts as green only this long after GitHub first showed it, so checks that register late are waited for."),
        "sync.stale_after": ("GitHub data is stale after", "Older data is marked stale, with why and how to fix it."),
        "room.window": ("Room shows channels active within", "Repos and items with messages this recent get a channel in Room."),
        "room.page": ("Messages per page in Room", "How many messages a channel shows before Show Earlier Messages."),
        "cockpit.recent_window": ("Count a question as answered for", "A new question like one answered this recently takes that answer instead of asking you again."),
        "cockpit.min_question_words": ("Words a question to you needs", "So every question carries enough context to answer without looking anything up."),
        "cockpit.distinct_words": ("Words that make two questions different", "Two questions naming different ones of these are asked separately, however alike."),
        "cockpit.similar_pct": ("How alike two questions must be to count as one", "Shared words in percent; sharing an item or an asker counts extra."),
        "cockpit.hold": ("How long a question waits while you are away", "Before it goes to the session that stands in for you."),
        "cockpit.away_after": ("You count as away after", "Time with no prompt from you in a terminal."),
        "delivery.reply_by": ("Send an unanswered request again after", "The request is sent once more and its recipient woken."),
        "delivery.escalate_after": ("Pass an unanswered request up after", "It goes to the supervisor, and Today shows who isn’t answering."),
        "delivery.decision_stuck_after": ("Remind an agent of your open question after", "The agent that asked sees it once more and can put it to you again."),
        "delivery.unreachable_after": ("An agent counts as unreachable after", "Silence this long marks it unreachable, with the cause and the fix."),
        "session.terminal": ("Terminal for resumed sessions", "ghostty, terminal or iterm; empty picks one that is installed."),
        "session.restore_within": ("Restore sessions cut off within", "Restore reopens sessions cut off this close to the latest one."),
        "session.describe_account": ("Claude account for session descriptions", "The account folder that pays for refreshing descriptions, such as .claude-two; empty uses the session’s own."),
        "scheduler.cache_ttl": ("Reuse a passing heavy run for", "The same command on the same code is not run again within this time."),
        "capacity.laptop_builders": ("Builders on this laptop", "All pools and accounts together; 0 means each pool keeps its own limit only."),
        "rules.loom_repo": ("The repo loom’s own code lives in", "Rules about loom itself apply to this repo."),
        "scheduler.target_root": ("Where builds go", "A repo’s worktrees share one build folder per toolchain here; empty is off."),
        "clean.auto_below_gb": ("Clean up by itself below, in GB of free disk", "Below this, loom removes what is safe before a heavy run and says so in Room."),
        "clean.build_idle": ("Remove a build folder idle for", "Once its worktree is gone."),
        "clean.worktrees": ("Where agents’ worktrees live", "Merged, unchanged and unclaimed ones are removed when loom cleans up."),
        "clean.shared_keep_gb": ("Shared build space to keep, in GB", "The oldest build outputs go first when the disk runs short."),
        "rules.reinject_every": ("Remind agents of a repo’s rules every", "Tool calls between reminders, and after each compaction; 0 turns it off."),
        "rules.reinject_chars": ("Longest rules reminder, in characters", "The most one reminder may add to an agent’s context."),
        "load.max_items": ("Items one person or agent can hold now", "More than this shows them as overloaded."),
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

/// Settings that are not loom's runtime settings, so search finds them too: each names where it lives.
nonisolated struct SettingsPlace: Identifiable, Equatable, Sendable {
    let title: String
    let words: String
    let section: SettingsSection

    var id: String { "\(section.rawValue).\(title)" }

    func matches(_ query: String) -> Bool { SettingsSearch.matches(query, in: [title, words, section.title]) }

    static let all: [SettingsPlace] = [
        SettingsPlace(title: "Appearance", words: "light dark mode theme look", section: .general),
        SettingsPlace(title: "Accent colour", words: "color tint highlight", section: .general),
        SettingsPlace(title: "Notifications", words: "alerts notify banner security prod gate focus stuck agents", section: .notifications),
        SettingsPlace(title: "Dock badge", words: "dock icon count badge needs you", section: .notifications),
        SettingsPlace(title: "Show loom in the menu bar", words: "menu bar status item extra icon", section: .notifications),
        SettingsPlace(title: "Full throttle", words: "merge deploy qa without asking autonomy touch id hours", section: .autonomy),
        SettingsPlace(title: "Laws", words: "standing answers asks rules revoke", section: .autonomy),
        SettingsPlace(title: "Agents’ full access", words: "grant access owner checks", section: .autonomy),
        SettingsPlace(title: "Workshop yard", words: "yard plots budget minutes", section: .autonomy),
        SettingsPlace(title: "Builders and heavy runs", words: "capacity builders heavy runs parallel limit", section: .machine),
        SettingsPlace(title: "Disk, memory and load guards", words: "guard disk floor memory swap load loom.toml", section: .machine),
        SettingsPlace(title: "Version and config files", words: "version loom.toml config path", section: .advanced),
        SettingsPlace(title: "GitHub account", words: "connect sign in login repositories repos", section: .github),
    ]
}

/// A list setting's entries: stored comma-separated, edited one by one.
nonisolated enum SettingList {
    static func entries(_ value: String) -> [String] {
        value.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    static func joined(_ entries: [String]) -> String { entries.joined(separator: ",") }

    /// The entries with each typed one (comma-separated) added once, in order.
    static func adding(_ typed: String, to entries: [String]) -> [String] {
        entries + Self.entries(typed).reduce(into: [String]()) { new, entry in
            if !entries.contains(entry) && !new.contains(entry) { new.append(entry) }
        }
    }
}

/// Settings search: every word typed must appear in one of a setting's texts, in any case.
nonisolated enum SettingsSearch {
    static func matches(_ query: String, in texts: [String]) -> Bool {
        let words = query.lowercased().split(whereSeparator: { $0.isWhitespace })
        guard !words.isEmpty else { return true }
        let haystack = texts.joined(separator: " ").lowercased()
        return words.allSatisfy { haystack.contains($0) }
    }
}

/// Which settings ask for Touch ID, as loom says it on each (`needs_proof`); the app never judges it.
enum SettingProof {
    static func needed(_ setting: JSON) -> Bool { setting["needs_proof"].bool }

    /// A pane's lead: what a change asks for, only as far as loom says it does.
    static func lead(_ settings: [JSON]) -> String {
        let lead = "Limits and rules for the agents on this Mac."
        return settings.contains(where: needed) ? lead + " A change marked with Touch ID asks for it first; the rest save at once." : lead
    }
}
