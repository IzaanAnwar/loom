// Adapted from loom's web board search page (routes/search); layout after OpenBoard (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// loom's search across items, handoffs, comments, decisions, PRs, messages, sessions and docs, grouped as the
/// board grouped it. Filters go in the words (`repo:app since:7d`). An item opens its full page.
struct SearchPage: View {
    let model: TodayModel
    @State private var query = ""
    @State private var data = PageData("search.query", args: ["q": "", "limit": 40])
    @State private var asked = ""
    @FocusState private var focused: Bool

    var body: some View {
        ItemHost(model: model) {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                    TextField("Search loom: words, an id, repo:app, since:7d", text: $query)
                        .textFieldStyle(.plain)
                        .font(.title3)
                        .focused($focused)
                        .onSubmit(search)
                    if !query.isEmpty { Button("Clear") { query = ""; asked = "" }.buttonStyle(.borderless) }
                }
                .padding(14)
                Divider()
                if asked.isEmpty {
                    ContentUnavailableView("Search everything loom knows", systemImage: "magnifyingglass",
                                           description: Text("Items, handoffs, comments, decisions, PRs, room messages, sessions and docs."))
                } else {
                    PageBody(data: data, title: "Search") { results in
                        ScrollView {
                            VStack(alignment: .leading, spacing: 12) {
                                HStack {
                                    Text("\(plural(results["total"].int ?? 0, "result")) for “\(results["query"].text)”").foregroundStyle(.secondary)
                                    ForEach(Array(results["parsed"]["chips"].array.enumerated()), id: \.offset) { _, chip in
                                        StateChip("\(chip["kind"].text): \(chip["label"].text)")
                                    }
                                    Spacer()
                                    if results["index"]["waiting"].int ?? 0 > 0 {
                                        Text("\(results["index"]["waiting"].text) still being indexed").font(.caption).foregroundStyle(.secondary)
                                    }
                                }
                                if let suggestion = results["suggestion"].string {
                                    Button("Did you mean \(suggestion)?") { query = suggestion; search() }.buttonStyle(.link)
                                }
                                if results["results"].array.isEmpty { EmptyLine("Nothing matches.") }
                                let groups = results["groups"].array.filter { !$0["rows"].array.isEmpty }
                                if groups.isEmpty {
                                    ForEach(Array(results["results"].array.enumerated()), id: \.offset) { _, row in SearchRow(row: row) }
                                } else {
                                    ForEach(Array(groups.enumerated()), id: \.offset) { _, group in
                                        PageHeading(title: group["label"].text, count: group["total"].int)
                                        ForEach(Array(group["rows"].array.enumerated()), id: \.offset) { _, row in SearchRow(row: row) }
                                    }
                                }
                            }
                            .padding(20)
                        }
                    }
                }
            }
            .navigationTitle("Search")
            .onAppear { focused = true }
        }
    }

    private func search() {
        let words = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { return }
        asked = words
        data.args = ["q": .string(words), "limit": 40]
        Task { await data.load(model) }
    }
}

private struct SearchRow: View {
    let row: JSON

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: icon(row["kind"].string)).foregroundStyle(.secondary).frame(width: 16)
                if let work = row["work_id"].string, row["kind"].string == "item" {
                    ItemLink(id: work, title: row["title"].string)
                } else if let url = URL(string: row["target"].string ?? ""), url.scheme?.hasPrefix("http") == true {
                    Link(row["title"].text, destination: url)
                } else {
                    Text(row["title"].text).lineLimit(1)
                }
                if let state = row["state"].string { StateChip.stage(state) }
                Spacer()
                Text(row["where"].text).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                if let work = row["work_id"].string, row["kind"].string != "item" { ItemLink(id: work) }
            }
            if !row["snippet"].text.isEmpty, row["snippet"].string != nil {
                Text(highlighted).font(.callout).foregroundStyle(.secondary).lineLimit(3).padding(.leading, 22)
            }
        }
        .padding(.vertical, 3)
        .textSelection(.enabled)
    }

    /// The snippet with its matched words in bold.
    private var highlighted: AttributedString {
        let snippet = row["snippet"].text
        var text = AttributedString(snippet)
        let characters = Array(snippet)
        for mark in row["marks"].array {
            guard let from = mark[0].int, let length = mark[1].int, from >= 0, length > 0, from + length <= characters.count else { continue }
            let prefix = String(characters[0..<from])
            let word = String(characters[from..<(from + length)])
            guard let start = text.index(text.startIndex, offsetByCharacters: prefix.count) as AttributedString.Index?,
                  let range = Range(uncheckedBounds: (start, text.index(start, offsetByCharacters: word.count))) as Range<AttributedString.Index>?
            else { continue }
            text[range].inlinePresentationIntent = .stronglyEmphasized
        }
        return text
    }

    private func icon(_ kind: String?) -> String {
        switch kind {
        case "item": "square.stack"
        case "handoff": "arrow.right.doc.on.clipboard"
        case "comment", "message": "text.bubble"
        case "decision", "answer": "checkmark.bubble"
        case "pr", "commit": "arrow.triangle.pull"
        case "session", "prompt": "cpu"
        case "mistake": "exclamationmark.triangle"
        default: "doc.text"
        }
    }
}
