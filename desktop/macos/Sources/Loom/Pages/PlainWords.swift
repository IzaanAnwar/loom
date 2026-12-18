import Foundation

/// loom's machine words (limit keys, account folders, proof notes, actor ids) as a person says them. The pages show
/// these, never the keys.
enum PlainWords {
    /// A capacity limit's name: "review.owner" is "Reviews waiting on you".
    static func limit(_ key: String) -> String {
        if key.hasPrefix("pool:") { return "\(String(key.dropFirst(5)).capitalized)’s builders" }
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
    static func account(_ folder: String) -> String {
        switch folder {
        case "": return "Default account"
        case ".claude": return "Main account"
        case ".claude-alt": return "Second account"
        default:
            let name = folder.replacingOccurrences(of: ".claude-", with: "").replacingOccurrences(of: "-", with: " ")
            return "\(name.capitalized) account"
        }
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

    /// A session's name, or "Unnamed session" for the id loom gives one nobody named.
    static func session(_ handle: String) -> String {
        handle.range(of: #"^[0-9a-f]{8}$"#, options: .regularExpression) != nil ? "Unnamed session" : handle
    }

    /// Text loom cut short, marked as cut.
    static func clipped(_ text: String, at length: Int = 110) -> String {
        guard text.count >= length, let last = text.last, last.isLetter || last.isNumber else { return text }
        return text + "…"
    }
}
