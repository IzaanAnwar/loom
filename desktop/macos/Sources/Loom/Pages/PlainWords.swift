import Foundation

/// loom's machine words (limit keys, account folders, proof notes, actor ids) as a person says them. The pages show
/// these, never the keys.
enum PlainWords {
    /// A state loom records ("running", "caught_before_merge") as a word; a stage by its stage name.
    static func state(_ state: String) -> String { states[state] ?? StageTrack.name(state) }

    /// Whether a state means something failed: the only states drawn in red.
    static func failed(_ state: String) -> Bool { ["failed", "failure", "lost", "error", "killed", "escaped"].contains(state) }

    private static let states = [
        "running": "Running", "starting": "Starting", "completed": "Done", "done": "Done", "interrupted": "Interrupted",
        "validating": "Checking", "awaiting_owner": "Waits on you", "stalled": "Stalled", "lost": "Lost", "killed": "Stopped",
        "failed": "Failed", "open": "Open", "closed": "Closed", "draft": "Draft", "answered": "Answered", "dropped": "Dropped",
        "caught_before_merge": "Caught before merge", "escaped": "Escaped", "prevented": "Stopped by a guard", "fixed": "Fixed",
        "enforced": "Enforced", "quarantined": "Kept out of CI",
    ]

    /// A capacity limit's name: "review.owner" is "Reviews waiting on you".
    static func limit(_ key: String, people: [String: String] = [:]) -> String {
        if key.hasPrefix("pool:") { return "\(owner(String(key.dropFirst(5)), people: people))’s builders" }
        return [
            "builders": "Builders", "laptop": "This laptop, every pool together", "devserver": "Dev server runs", "heavy": "Heavy runs",
            "qa": "QA slot", "review.owner": "Reviews waiting on you", "review.team": "Reviews waiting on the team",
            "review.stale": "Reviews nobody touched in 14 days", "ci": "CI runs", "model.weekly": "Model use this week",
        ][key] ?? key.replacingOccurrences(of: ".", with: " ").replacingOccurrences(of: "_", with: " ").sentence
    }

    /// A limit's note, when it says something a person needs: no process ids, folders or raw times.
    static func limitNote(_ key: String, _ detail: String?, load: Double?, limit: Double?) -> String? {
        switch key {
        case "model.weekly": return limit.map { _ in "\(Int(load ?? 0))% of the weekly allowance used" }
        case "heavy": return (load ?? 0) > 0 ? "\(plural(Int(load ?? 0), "run")) holding the machine now" : nil
        case "review.owner": return detail.flatMap { $0.hasPrefix("0 PRs") ? nil : $0.replacingOccurrences(of: "PRs", with: "pull requests") }
        case "laptop", "review.stale", "builders", "devserver", "qa", "ci", "review.team": return nil
        default: return nil
        }
    }

    /// A model account by its folder: "" and ".claude" are the main one.
    static func account(_ folder: String, people: [String: String] = [:]) -> String {
        switch folder {
        case "": return "Default account"
        case ".claude": return "Main account"
        case ".claude-alt": return "Second account"
        default: return "\(owner(folder.replacingOccurrences(of: ".claude-", with: ""), people: people))’s account"
        }
    }

    /// Whose a pool or account is, by loom's people list (id to display name): "owais-a" is "Owais" when loom knows
    /// an "owais", so a person has one name on every page; else its words, "Owais A".
    static func owner(_ handle: String, people: [String: String]) -> String {
        let parts = handle.split(separator: "-").map(String.init)
        if let first = parts.first, let name = people[first.lowercased()] { return name }
        return parts.map(\.capitalized).joined(separator: " ")
    }

    /// A lock's domain and how it is shared.
    static func lock(_ name: String) -> String {
        ["auth": "Sign-in code", "billing": "Billing code", "devserver": "Dev server", "heavy": "Heavy runs", "qa": "QA slot",
         "schema": "Database schema"][name] ?? name.sentence
    }

    static func lockMode(_ mode: String?) -> String {
        switch mode {
        case "exclusive": "One at a time"
        case "advisory": "Shared, with a warning"
        default: mode?.sentence ?? ""
        }
    }

    /// Who did something: a person by name, a session's main agent or a helper as such.
    static func actor(_ id: String) -> String {
        if id.hasPrefix("agent:") { return id == "agent:main" ? "a session" : "a helper agent" }
        if id.hasPrefix("service:") { return "loom" }
        return id.capitalized
    }

    /// A proof note from the release train in plain words: "no QA verification (templates/verification.md)" is
    /// "Waits for QA proof".
    static func proof(_ note: String) -> String {
        let text = note.lowercased()
        if text.contains("no qa verification") { return "Waits for QA proof" }
        if text.contains("no deploy audit") { return "Waits for a deploy audit" }
        if text.contains("no review recorded") { return "Not reviewed at its latest commit" }
        if text.contains("head is now") { return "Reviewed before its latest commit" }
        if text.contains("no qa deploy yet") { return "Not on QA yet" }
        if text.contains("no qa environment") { return "No QA environment for it" }
        if text.contains("nothing to verify") { return "Nothing to verify on QA" }
        if text.contains("not required") { return "Not needed" }
        return note.replacingOccurrences(of: #"\s*\([^)]*(/|\.md|`|loom )[^)]*\)"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: "`", with: "")
            .sentence
    }

    /// A blocked service's reasons, counted: "6 items wait for QA proof, 3 for a deploy audit".
    static func reasons(_ reasons: [String]) -> String? {
        var counts: [(String, Int)] = []
        for reason in reasons {
            let note = reason.components(separatedBy: ": ").dropFirst().joined(separator: ": ")
            let words = proof(note.isEmpty ? reason : note)
            if let at = counts.firstIndex(where: { $0.0 == words }) { counts[at].1 += 1 } else { counts.append((words, 1)) }
        }
        guard !counts.isEmpty else { return nil }
        return counts.sorted { $0.1 > $1.1 }.map { "\($0.0) (\($0.1))" }.joined(separator: ", ")
    }

    /// A session by its name, or one never named by the day it started: "Session from Mon 15 Dec".
    static func session(_ handle: String, started: Date? = nil) -> String {
        guard handle.range(of: #"^[0-9a-f]{8}$"#, options: .regularExpression) != nil else { return handle }
        return started.map { "Session from \($0.formatted(.dateTime.weekday(.abbreviated).day().month(.abbreviated)))" } ?? "Unnamed session"
    }

    /// Text loom cut short, marked as cut.
    static func clipped(_ text: String, at length: Int = 110) -> String {
        guard text.count >= length, let last = text.last, last.isLetter || last.isNumber else { return text }
        return text + "…"
    }

    enum Setting {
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
}

extension PlainWords {
    /// What a room message says, for people: no "loom:" or "service:gh:" lead, no run or message ids, "1 claim" for
    /// "1 claim(s)", and each file path in its prose as its file name, with the paths kept for Reveal in Finder. A
    /// link's target and a picture's source stay as written, so both still work.
    struct Message: Hashable {
        let text: String
        let paths: [URL]

        init(_ raw: String) {
            var text = raw.replacingOccurrences(of: #"^\s*(service:[\w-]+:\s*)?(loom:\s*)?"#, with: "", options: .regularExpression)
            var paths: [URL] = []
            text = text.components(separatedBy: "`").enumerated().map { index, part in
                if index.isMultiple(of: 2) {
                    let named = Self.replacingPaths(in: part, collect: &paths) { "`\($0)`" }
                    return Self.withoutIds(named)
                }
                return Self.replacingPaths(in: part, collect: &paths) { $0 }
            }
            .joined(separator: "`")
            text = Self.plural.matches(in: text, range: NSRange(text.startIndex..., in: text)).reversed().reduce(text) { out, match in
                guard let whole = Range(match.range, in: out), let count = Range(match.range(at: 1), in: out),
                      let noun = Range(match.range(at: 2), in: out), let ending = Range(match.range(at: 3), in: out) else { return out }
                var out = out
                let one = out[count] == "1"
                out.replaceSubrange(whole, with: "\(out[count]) \(out[noun])\(one ? "" : out[ending])")
                return out
            }
            self.text = text.prefix(1).uppercased() + text.dropFirst()
            self.paths = paths
        }

        /// The message as one plain line, for a list or a note: its first sentence.
        var line: String {
            let plain = text.plainLine
            guard let stop = plain.range(of: ". ", range: plain.index(plain.startIndex, offsetBy: min(20, plain.count))..<plain.endIndex) else { return plain }
            return String(plain[..<stop.lowerBound])
        }

        private static let path = try! NSRegularExpression(pattern: #"(?<![\w/:.])~?/(?:[\w.@-]+/)+[\w.@-]*[\w@-]"#)
        private static let ids = try! NSRegularExpression(pattern: #"\s*\((?:[0-9A-HJKMNP-TV-Z]{26}|[0-9a-f]{12,})\)|\b(?:[0-9A-HJKMNP-TV-Z]{26}|[0-9a-f]{12,})\b"#)
        private static let plural = try! NSRegularExpression(pattern: #"\b(\d+) ([A-Za-z]+?)\((e?s)\)"#)

        private static let link = try! NSRegularExpression(pattern: #"!?\[[^\]]*\]\([^)]*\)"#)

        private static func replacingPaths(in part: String, collect: inout [URL], as shown: (String) -> String) -> String {
            var out = part
            let whole = NSRange(part.startIndex..., in: part)
            let links = link.matches(in: part, range: whole).map(\.range)
            for match in path.matches(in: part, range: whole).reversed() where !links.contains(where: { NSIntersectionRange($0, match.range).length > 0 }) {
                guard let range = Range(match.range, in: out) else { continue }
                let written = String(out[range])
                let url = URL(fileURLWithPath: (written as NSString).expandingTildeInPath)
                guard !url.lastPathComponent.isEmpty else { continue }
                collect.insert(url, at: 0)
                out.replaceSubrange(range, with: shown(url.lastPathComponent))
            }
            return out
        }

        private static func withoutIds(_ part: String) -> String {
            ids.stringByReplacingMatches(in: part, range: NSRange(part.startIndex..., in: part), withTemplate: "")
                .replacingOccurrences(of: "  ", with: " ")
                .replacingOccurrences(of: " ,", with: ",")
        }
    }

    /// Who wrote in the room: loom itself for every service.
    static func speaker(_ actor: String) -> String { actor.hasPrefix("service:") ? "loom" : actor }

    /// A note loom wrote itself, not a person or a session.
    static func isNote(_ post: JSON) -> Bool { post["from_actor"].text.hasPrefix("service:") && post["kind"].string != "request" }

    /// Where a rule came from, in a line: "You asked for this 4 times, last on 5 Nov", with what was said kept apart;
    /// a rule written from a note says which note.
    struct Evidence {
        let summary: String
        let quotes: [String]

        init(_ source: String) {
            let text = source.trimmingCharacters(in: CharacterSet(charactersIn: "-•* ")).replacingOccurrences(of: "\"\"", with: "\"")
            if let note = text.firstMatch(of: #/^\[([^\]]+)\]\([^)]*\)\s*[—-]\s*(.*)$/#) {
                summary = "From the note “\(note.1)”"
                quotes = [String(note.2)]
                return
            }
            guard let head = text.firstMatch(of: #/^(\w[\w ]*?),\s*([\d\-; ]+):\s*(.*)$/#) else {
                summary = text.plainLine
                quotes = []
                return
            }
            let who = head.1 == "owner" ? "You" : String(head.1).capitalized
            let days = head.2.split(separator: ";").compactMap { try? Date(String($0).trimmingCharacters(in: .whitespaces), strategy: .iso8601.year().month().day()) }
            let times = days.count == 1 ? "once" : "\(days.count) times"
            let last = days.max().map { ", last on \(Clock.day($0))" } ?? ""
            summary = "\(who) asked for this \(times)\(last)"
            quotes = String(head.3).matches(of: #/"([^"]+)"(?:\s*\(([\d-]+)\))?/#).map { match in
                "“\(match.1)”" + (match.2.map { " (\($0))" } ?? "")
            }
        }
    }
}

