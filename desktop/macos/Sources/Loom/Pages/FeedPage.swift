// Adapted from loom's web board pages (routes/feed, routes/digest); layout after OpenBoard (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// What happened, newest first (pushes, PRs, CI, deploys, releases, stage changes, evidence, decisions, room),
/// filtered by repo, person and kind; and the owner's daily digest from facts.
struct FeedPage: View {
    let model: TodayModel
    @State private var tab = Tab.feed

    enum Tab: String, CaseIterable {
        case feed = "Feed"
        case digest = "Digest"
    }

    var body: some View {
        ItemHost(model: model) {
            VStack(alignment: .leading, spacing: 0) {
                HStack { PageTabs(tab: $tab); Spacer() }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 10)
                Divider()
                switch tab {
                case .feed: FeedList(model: model)
                case .digest: FeedDigest(model: model)
                }
            }
            .navigationTitle("Feed")
        }
    }
}

private struct FeedList: View {
    let model: TodayModel
    @State private var data = PageData("feed.get", args: ["limit": 100])
    @State private var repo = ""
    @State private var person = ""
    @State private var kind = ""
    @State private var older: [JSON] = []
    @State private var next: String?

    private static let kinds = ["push", "pr", "ci", "deploy", "release", "stage", "evidence", "decision", "room"]

    var body: some View {
        PageBody(data: data, title: "Feed") { feed in
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Picker("Repo", selection: $repo) {
                        Text("Every repo").tag("")
                        ForEach(feed["filters"]["repos"].array.compactMap(\.string), id: \.self) { Text($0).tag($0) }
                    }
                    .fixedSize()
                    Picker("Person", selection: $person) {
                        Text("Everyone").tag("")
                        ForEach(Array(feed["filters"]["people"].array.enumerated()), id: \.offset) { _, named in
                            Text(named["name"].text).tag(named["id"].text)
                        }
                    }
                    .fixedSize()
                    Picker("Kind", selection: $kind) {
                        Text("Everything").tag("")
                        ForEach(Self.kinds, id: \.self) { Text($0).tag($0) }
                    }
                    .fixedSize()
                    Spacer()
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 8)
                Divider()
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        let rows = feed["rows"].array + older
                        if rows.isEmpty { EmptyLine("Nothing happened that matches these filters.") }
                        ForEach(Array(rows.enumerated()), id: \.offset) { _, line in FeedLine(line: line) }
                        if let cursor = next ?? feed["next"].string {
                            Button("Older") {
                                Task {
                                    var args = filters
                                    if case .object(var fields) = args { fields["before"] = .string(cursor); args = .object(fields) }
                                    if let page = await data.fetch(model, "feed.get", args) {
                                        older += page["rows"].array
                                        next = page["next"].string
                                    }
                                }
                            }
                            .padding(.vertical, 8)
                        }
                    }
                    .padding(20)
                }
            }
        }
        .onChange(of: repo) { _, _ in reload() }
        .onChange(of: person) { _, _ in reload() }
        .onChange(of: kind) { _, _ in reload() }
        .keepsFresh(data, model, every: 15, key: "\(repo)|\(person)|\(kind)")
    }

    private var filters: JSON {
        JSON.args(["limit": 100, "repo": Optional(repo).json, "person": Optional(person).json, "kind": Optional(kind).json])
    }

    private func reload() {
        data.args = filters
        older = []
        next = nil
        Task { await data.load(model) }
    }
}

private struct FeedLine: View {
    let line: JSON

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: icon).foregroundStyle(tint).frame(width: 16)
            Text(line["who"].text).font(.callout.weight(.medium)).frame(width: 120, alignment: .leading).lineLimit(1)
            Text(line["text"].text).lineLimit(2).textSelection(.enabled)
            ForEach(Array(line["works"].array.prefix(2).enumerated()), id: \.offset) { _, work in ItemLink(id: work["id"].text) }
            Spacer()
            if let repo = line["repo"].string { Text(repo).font(.caption).foregroundStyle(.secondary) }
            if let url = URL(string: line["url"].string ?? "") { Link(destination: url) { Image(systemName: "arrow.up.right.square") } }
            Ago(value: line["at"])
        }
        .padding(.vertical, 2)
    }

    private var icon: String {
        switch line["kind"].string {
        case "push": "arrow.up.circle"
        case "pr": "arrow.triangle.pull"
        case "ci": "checkmark.seal"
        case "deploy": "shippingbox"
        case "release": "tag"
        case "stage": "arrow.right.circle"
        case "evidence": "doc.badge.plus"
        case "decision": "checkmark.bubble"
        default: "bubble.left"
        }
    }

    private var tint: Color {
        switch line["outcome"].string {
        case "success", "ok", "passed": .green
        case "failure", "failed": .red
        default: .secondary
        }
    }
}

private struct FeedDigest: View {
    let model: TodayModel
    @State private var data = PageData("digest.get")

    var body: some View {
        PageBody(data: data, title: "Digest") { digest in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text("The last day, from facts.").foregroundStyle(.secondary)
                    section("Reached prod", digest["reached_prod"], empty: "Nothing reached prod.")
                    section("Verified, waiting to go live", digest["verified_waiting"], empty: "Nothing verified waits.")
                    section("Blocked", digest["blocked"], empty: "Nothing is blocked.")
                    section("Decisions getting old", digest["aging_decisions"], empty: "No decision is waiting long.")
                    section("Owned but quiet", digest["stale_owned"], empty: "Nothing owned has gone quiet.")
                    section("Decided for you", digest["decided_for_you"], empty: "Agents asked you nothing they could decide.")
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 60)
    }

    @ViewBuilder
    private func section(_ title: String, _ lines: JSON, empty: String) -> some View {
        PageHeading(title: title, count: lines.count)
        if lines.array.isEmpty { EmptyLine(empty) }
        ForEach(Array(lines.array.enumerated()), id: \.offset) { _, line in
            HStack {
                if line["id"].text.hasPrefix("D-") {
                    Text("\(line["id"].text) \(line["title"].text)")
                } else {
                    ItemLink(id: line["id"].text, title: line["title"].string)
                }
                Text(line["note"].text).foregroundStyle(.secondary).lineLimit(1)
                Spacer()
                Ago(value: line["at"])
            }
        }
    }
}
