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
        case ".claude-second": return "Second account"
        default: return "\(owner(folder.replacingOccurrences(of: ".claude-", with: ""), people: people))’s account"
        }
    }

    /// Whose a pool or account is, by loom's people list (id to display name): "omar-a" is "Omar" when loom knows
    /// an "omar", so a person has one name on every page; else its words, "Omar A".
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

