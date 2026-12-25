import Foundation

/// One open ask as `today.get`'s `cards` carry it (the core's ask card).
struct Ask: Identifiable {
    let card: JSON

    var id: String { card["id"].text }
    var gate: String? { card["gate_for"].string }
    var headline: String { card["headline"].string ?? card["what"].text }
    /// A long ask's opening: up to its first heading, or its first 600 characters at a paragraph's end.
    var lead: String {
        let text = ask
        guard text.count > 600 else { return text }
        if let heading = text.range(of: "\n#") { return String(text[..<heading.lowerBound]).trimmed }
        let cut = text.prefix(600)
        return String(cut.range(of: "\n\n", options: .backwards).map { cut[..<$0.lowerBound] } ?? cut).trimmed + "…"
    }

    /// The ask as a list names it.
    var short: String { card["short"].string?.nilIfEmpty ?? headline }
    var ask: String { card["ask_plain"].string ?? card["ask"].text }
    var situation: String? { card["situation"].string?.nilIfEmpty }
    var why: String? { card["why_given"].bool ? card["why"].string?.nilIfEmpty : nil }
    var workID: String? { card["work"]["id"].string ?? card["work_id"].string }
    var asker: String? { card["session_name"].string ?? card["asker"].string?.nilIfEmpty }
    var openedAt: Date? { card["opened_at"].date }
    var options: [String] { card["options"].array.compactMap(\.string) }
    var descriptions: [String] { card["descriptions"].array.compactMap(\.string) }
    var plan: AskPlan? { card["plan"].isNull ? nil : AskPlan(card: card["plan"]) }
    var prURL: URL? { merge?["pr_url"].string.flatMap(URL.init(string:)) }
    /// A merge line's PR: "Ready to merge", or the owner's look before its agent merges it.
    var merge: JSON? { card["merge"].isNull ? nil : card["merge"] }
    /// A "Ready to merge" line, which the owner merges himself (loom's `line`, not `look`: he may look at its
    /// screenshots first on either line); loom closes it when it sees the merge.
    var isReadyToMerge: Bool { merge?["line"].string == "ready" }

    /// A command ask in its parts: the words that lead in to it and the command itself, its backticked span when it
    /// has one, else the whole ask without its "! ". The words around the span lose the colon that pointed at it and
    /// read as one line, one space between words.
    private var commandParts: (leadIn: String?, command: String) {
        let text = ask.hasPrefix("! ") ? String(ask.dropFirst(2)) : ask
        let spans = text.split(separator: "`", omittingEmptySubsequences: false).map(String.init)
        guard spans.count == 3, !spans[1].trimmed.isEmpty else { return (nil, text) }
        let colon = CharacterSet(charactersIn: ":").union(.whitespacesAndNewlines)
        let around = [spans[0].trimmingCharacters(in: colon), spans[2].trimmingCharacters(in: colon)]
        let words = around.joined(separator: " ").split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return (words.nilIfEmpty, spans[1].trimmed)
    }
    var command: String { commandParts.command }
    /// The words around a command, unless a merge line's facts say them already (its PR link).
    var commandLeadIn: String? { merge == nil ? commandParts.leadIn : nil }

    /// What kind of ask it is, as its label says it.
    var kind: String {
        if let gate { return "\(gate.sentence) gate" }
        switch card["kind"].string {
        case "approval": return "Approval"
        case "review": return "Review"
        case "command": return "Command to run"
        case "task": return "Task for you"
        default: return "Decision"
        }
    }

    var symbol: String {
        if gate != nil { return "lock.shield" }
        switch card["kind"].string {
        case "review": return "eye"
        case "command": return "terminal"
        default: return "questionmark.bubble"
        }
    }

    /// A command or a task with nothing to choose ends by being done; there is nothing to approve or reject.
    var isChore: Bool { gate == nil && options.count <= 1 && ["command", "task"].contains(card["kind"].string) }

    /// Approving it asks for the owner's Touch ID, as loom decides it and sends it on the card (`needs_proof`).
    var needsProof: Bool { card["needs_proof"]["approve"].bool }
    /// Dropping it asks for Touch ID: a release or prod gate, which a drop lets through.
    var dropNeedsProof: Bool { card["needs_proof"]["drop"].bool }
    var dropSymbol: String? { dropNeedsProof ? "touchid" : nil }

    /// Dropping a gate lets what it holds through unapproved, so its menu item says that, never "drop".
    var dropTitle: String {
        switch gate {
        case nil: "Drop This Ask"
        case "merge": "Let the Merge Through Without Approval"
        case "release": "Let the Release Through Without Approval"
        case "prod": "Let the Prod Deploy Through Without Approval"
        default: "Let It Through Without Approval"
        }
    }

    var dropDone: String { gate == nil ? "Ask dropped" : "Let through without approval" }
    /// The approve button's mark, only where loom asks for Touch ID.
    var approveSymbol: String? { needsProof ? "touchid" : nil }

    /// What approving does, as the approve button's tooltip says it.
    var approveHelp: String {
        switch (plan != nil, needsProof) {
        case (true, true): "Asks for Touch ID, then creates the items"
        case (true, false): "Creates the items"
        case (false, true): "Asks for Touch ID, then approves"
        case (false, false): "Sends your approval"
        }
    }

    /// A gate's approve button names what it lets through.
    var approveTitle: String {
        switch gate {
        case "merge": "Approve Merge"
        case "release": "Approve Release"
        case "prod": "Approve Prod Deploy"
        default: "Approve"
        }
    }

}

/// A proposed plan: the items that approving it creates.
struct AskPlan {
    let card: JSON

    struct Item {
        let key: String, title: String, facts: String
    }

    var parent: String { card["parent"].text }
    var forecast: String { card["forecast"].text }
    var notes: [String] { card["notes"].array.compactMap(\.string) }
    var relayedBy: String? { card["relayed_by"].string }

    var items: [Item] {
        card["items"].array.map { item in
            let after = item["after"].array.compactMap(\.string)
            let facts = [item["type"].string, item["repo"].string, item["owner"].string,
                         after.isEmpty ? nil : "after " + after.joined(separator: ", ")]
            return Item(key: item["key"].text, title: item["title"].text, facts: facts.compactMap { $0 }.joined(separator: " · "))
        }
    }
}
