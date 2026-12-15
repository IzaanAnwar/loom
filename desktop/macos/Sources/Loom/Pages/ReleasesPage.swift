// Adapted from loom's web board pages (routes/releases, routes/train); layout after OpenBoard (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// What is in prod and what waits to go: each service's prod tag and what merged since, the recorded releases and
/// their prod checks, who holds a release lease, and the release train with its QA and prod checks per item.
struct ReleasesPage: View {
    let model: TodayModel
    @State private var tab = Tab.releases

    enum Tab: String, CaseIterable {
        case releases = "Releases"
        case train = "Train"
    }

    var body: some View {
        ItemHost(model: model) {
            VStack(alignment: .leading, spacing: 0) {
                HStack { PageTabs(tab: $tab); Spacer() }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 10)
                Divider()
                switch tab {
                case .releases: ReleasesStatus(model: model)
                case .train: ReleasesTrain(model: model)
                }
            }
            .navigationTitle("Releases")
        }
    }
}

private struct ReleasesStatus: View {
    let model: TodayModel
    @State private var data = PageData("releases.get")

    var body: some View {
        PageBody(data: data, title: "Releases") { view in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let synced = view["synced_at"].date {
                        Text("GitHub data synced \(synced.formatted(.relative(presentation: .named))).").foregroundStyle(.secondary)
                    } else {
                        Label("GitHub has never been synced: release status may be missing.", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    }
                    let leases = view["leases"].array
                    if !leases.isEmpty {
                        PageHeading(title: "Releasing now", count: leases.count)
                        ForEach(Array(leases.enumerated()), id: \.offset) { _, lease in
                            FactRow(title: lease["service"].text, subtitle: lease["session_name"].string.map { "by \($0)" }) {
                                Text("until").foregroundStyle(.secondary)
                                Ago(value: lease["lease_until"])
                            }
                        }
                    }
                    PageHeading(title: "Services", count: view["services"].count)
                    if view["services"].array.isEmpty { EmptyLine("No services are configured for releases.") }
                    ForEach(Array(view["services"].array.enumerated()), id: \.offset) { _, service in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(service["key"].text).font(.headline)
                                if let repo = service["repo"].string { Text(repo).foregroundStyle(.secondary) }
                                Spacer()
                                Text(service["tag"].string ?? "never released").monospaced()
                                if !service["verified_at"].isNull { StateChip("prod checked", tint: .green) }
                                else if !service["tag"].isNull { StateChip("prod check missing", tint: .orange) }
                            }
                            if let installed = service["installed"]["sha"].string {
                                Text("Installed \(String(installed.prefix(8)))").font(.caption).foregroundStyle(.secondary)
                            }
                            let branches = service["merged_since"].entries
                            if branches.allSatisfy({ $0.value.array.isEmpty }) {
                                Text("Nothing merged since the prod tag.").font(.caption).foregroundStyle(.secondary)
                            }
                            ForEach(branches, id: \.key) { branch in
                                if !branch.value.array.isEmpty {
                                    Text("Merged into \(branch.key) since the tag: \(branch.value.count)").font(.caption.weight(.semibold))
                                    ForEach(Array(branch.value.array.enumerated()), id: \.offset) { _, pr in
                                        HStack {
                                            if let url = URL(string: pr["url"].string ?? "") { Link("#\(pr["number"].text)", destination: url) }
                                            Text(pr["title"].text).lineLimit(1)
                                            Spacer()
                                            if let work = pr["work_id"].string { ItemLink(id: work) }
                                        }
                                        .font(.callout)
                                    }
                                }
                            }
                        }
                        .pagePanel()
                    }
                    PageHeading(title: "Recorded releases", count: view["releases"].count)
                    ForEach(Array(view["releases"].array.prefix(40).enumerated()), id: \.offset) { _, release in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text(release["id"].text).font(.headline.monospaced())
                                if release["detected"].bool { StateChip("found from its deploy") }
                                Spacer()
                                if release["checked"].bool { StateChip("checked in prod", tint: .green) }
                                else if release["checks_missing"].bool { StateChip("prod checks missing", tint: .red) }
                                else { StateChip("checks due", tint: .orange) }
                                Ago(value: release["recorded_at"])
                            }
                            Text(release["tags"].entries.map { "\($0.key) \($0.value.text)" }.joined(separator: " · ")).font(.caption.monospaced()).foregroundStyle(.secondary)
                            ForEach(Array(release["work"].array.enumerated()), id: \.offset) { _, work in
                                ItemLink(id: work["id"].text, title: work["title"].string)
                            }
                        }
                        .pagePanel()
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 30)
    }
}

private struct ReleasesTrain: View {
    let model: TodayModel
    @State private var data = PageData("train.get")

    var body: some View {
        PageBody(data: data, title: "Train") { train in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if !train["order"].array.isEmpty {
                        Text("Tag order: \(train["order"].array.compactMap(\.string).joined(separator: " → "))").foregroundStyle(.secondary)
                    }
                    if !train["cycle"].array.isEmpty {
                        Label("The services depend on each other in a cycle: \(train["cycle"].array.compactMap(\.string).joined(separator: ", "))",
                              systemImage: "arrow.triangle.2.circlepath").foregroundStyle(.red)
                    }
                    if train["services"].array.isEmpty { EmptyLine("Nothing merged waits for a release.") }
                    ForEach(Array(train["services"].array.enumerated()), id: \.offset) { _, service in
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text(service["key"].text).font(.headline)
                                Text("from \(service["tag"].string ?? "no tag yet")").foregroundStyle(.secondary).monospaced()
                                Spacer()
                                StateChip(trainState(service["state"].string), tint: service["state"].string == "ready" ? .green : service["state"].string == "blocked" ? .red : .orange)
                            }
                            ForEach(service["reasons"].array.compactMap(\.string), id: \.self) { reason in
                                Label(reason, systemImage: "exclamationmark.circle").foregroundStyle(.orange).font(.callout)
                            }
                            if !service["after"].array.isEmpty {
                                Text("Ships after \(service["after"].array.compactMap(\.string).joined(separator: ", "))").font(.caption).foregroundStyle(.secondary)
                            }
                            ForEach(Array(service["items"].array.enumerated()), id: \.offset) { _, item in
                                VStack(alignment: .leading, spacing: 3) {
                                    HStack {
                                        ItemLink(id: item["id"].text, title: item["title"].string)
                                        Spacer()
                                        StateChip.stage(item["stage"].string)
                                    }
                                    HStack(spacing: 10) {
                                        ForEach(Array(item["matrix"]["cells"].array.enumerated()), id: \.offset) { _, cell in
                                            Label(cell["label"].text, systemImage: cell["mark"].string == "yes" ? "checkmark.circle.fill" : cell["mark"].string == "no" ? "xmark.circle" : "minus.circle")
                                                .foregroundStyle(cell["mark"].string == "yes" ? .green : cell["mark"].string == "no" ? .red : .secondary)
                                                .font(.caption)
                                                .help(cell["text"].text)
                                        }
                                    }
                                    if let next = item["next"]["what"].string { Text("Next: \(next)").font(.caption).foregroundStyle(.secondary) }
                                }
                                .padding(.leading, 10)
                            }
                            let untracked = service["untracked"].array
                            if !untracked.isEmpty {
                                Text("PRs with no item: \(untracked.count)").font(.caption.weight(.semibold))
                                ForEach(Array(untracked.enumerated()), id: \.offset) { _, pr in
                                    if let url = URL(string: pr["url"].string ?? "") { Link("\(pr["label"].text) \(pr["title"].string ?? "")", destination: url).font(.callout) }
                                }
                            }
                            let steps = service["rollback"]["steps"].array
                            if !steps.isEmpty {
                                DisclosureGroup("Rollback to \(service["rollback"]["to"].string ?? "the last tag")") {
                                    Text(steps.compactMap(\.string).joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled)
                                }
                                .font(.callout)
                            }
                        }
                        .pagePanel()
                    }
                }
                .padding(20)
            }
        }
        .keepsFresh(data, model, every: 30)
    }

    private func trainState(_ state: String?) -> String {
        switch state {
        case "ready": "ready"
        case "ready_after": "ready after another service"
        case "blocked": "blocked"
        default: "nothing to ship"
        }
    }
}
