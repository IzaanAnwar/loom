// Adapted from loom's web board pages (routes/releases, routes/train); layout after OpenBoard (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// What is in prod and what waits to go: each service's prod tag and what merged since, the releases loom recorded
/// and their prod checks, and who holds a release lease.
struct ReleasesStatus: View {
    let model: TodayModel
    let tabs: ReportTabs
    @State private var data = PageData("releases.get")
    @State private var open: String?

    var body: some View {
        PageBody(data: data, title: "Releases") { view in
            let services = view["services"].array
            let waiting = services.filter { !waitingPRs($0).isEmpty }
            let leases = view["leases"].array
            InsightsColumn {
                tabs
                PageHeadline(title: waiting.isEmpty ? "Prod has everything that merged"
                                 : "\(plural(waiting.count, "service")) \(waiting.count == 1 ? "has" : "have") changes waiting for prod",
                             lead: view["synced_at"].date.map { "From GitHub, synced \($0.formatted(.relative(presentation: .named)))." }
                                 ?? "GitHub has never been synced, so this may miss changes.")
                if !leases.isEmpty {
                    SectionLabel("Releasing now", top: 0)
                    ForEach(Array(leases.enumerated()), id: \.offset) { _, lease in
                        ReportRow(title: lease["service"].text, detail: lease["session_name"].string.map { "By \($0)" }) {
                            Text("until")
                            Ago(value: lease["lease_until"])
                        }
                    }
                }
                SectionLabel("Services", top: leases.isEmpty ? 0 : 24)
                if services.isEmpty { EmptyLine("No services are set up for releases.").padding(.horizontal, 10) }
                ForEach(services, id: \.["key"]) { service in self.service(service) }
                let releases = view["releases"].array
                if !releases.isEmpty {
                    SectionLabel("Recorded releases")
                    ForEach(Array(releases.prefix(30).enumerated()), id: \.offset) { _, release in
                        ReportRow(title: release["tags"].entries.map { "\($0.key) \($0.value.text)" }.joined(separator: ", "),
                                  detail: plural(release["work"].count + release["work_ids"].count, "item")) {
                            if !release["verified_at"].isNull || release["checked"].bool { ToneChip("Checked in prod", tone: .ok) }
                            else if release["checks_missing"].bool { ToneChip("Prod checks missing", tone: .bad) }
                            else { ToneChip("Checks due") }
                            Ago(value: release["recorded_at"])
                        }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 30)
    }

    private func waitingPRs(_ service: JSON) -> [JSON] { service["merged_since"].entries.flatMap(\.value.array) }

    @ViewBuilder
    private func service(_ service: JSON) -> some View {
        let key = service["key"].text
        let prs = waitingPRs(service)
        let isOpen = open == key
        Button { withMotion(Motion.fold) { open = isOpen ? nil : key } } label: {
            HStack(spacing: 12) {
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.tertiary)
                    .rotationEffect(.degrees(isOpen ? 90 : 0)).opacity(prs.isEmpty ? 0 : 1)
                VStack(alignment: .leading, spacing: 2) {
                    Text(key).font(.system(size: 13, weight: .medium)).foregroundStyle(Ink.label)
                    Text([service["repo"].string, service["installed"]["sha"].string.map { "installed \($0.prefix(8))" }].compactMap { $0 }.joined(separator: ", "))
                        .font(.system(size: 12)).foregroundStyle(Ink.tertiary)
                }
                Spacer(minLength: 8)
                Text(prs.isEmpty ? "Nothing waiting" : "\(plural(prs.count, "change")) waiting").font(.system(size: 12)).foregroundStyle(prs.isEmpty ? Ink.tertiary : Ink.label)
                Text(service["tag"].string ?? "Never released").font(TextStyle.mono).foregroundStyle(Ink.secondary)
                if !service["verified_at"].isNull { ToneChip("Prod checked", tone: .ok) } else if !service["tag"].isNull { ToneChip("Prod check missing") }
            }
            .padding(.horizontal, 10)
            .frame(minHeight: 46)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .disabled(prs.isEmpty)
        .accessibilityValue(prs.isEmpty ? "" : isOpen ? "open" : "folded")
        VStack(alignment: .leading, spacing: 0) {
            if isOpen {
                ForEach(Array(prs.enumerated()), id: \.offset) { _, pr in
                    ReportRow(title: pr["title"].text, detail: "#\(pr["number"].text)" + (pr["work_id"].string.map { ", \($0)" } ?? ""),
                              action: URL(string: pr["url"].string ?? "").map { url in { NSWorkspace.shared.open(url) } })
                        .padding(.leading, 26)
                }
                .transition(.opacity)
            }
        }
        .clipped()
    }
}

/// The release train: each service in tag order, ready, waiting on another or blocked, with its items' proof and how
/// to go back.
struct ReleasesTrain: View {
    let model: TodayModel
    let tabs: ReportTabs
    @State private var data = PageData("train.get")
    @State private var open: String?

    private static let states = [("ready", "Ready"), ("ready_after", "Ready after another service"), ("blocked", "Blocked"), ("", "Nothing to ship")]

    var body: some View {
        PageBody(data: data, title: "the release train") { train in
            let services = train["services"].array
            let ready = services.filter { $0["state"].string == "ready" }
            let blocked = services.filter { $0["state"].string == "blocked" }
            InsightsColumn {
                tabs
                PageHeadline(title: services.isEmpty ? "Nothing waits for a release" : "\(ready.count) of \(plural(services.count, "service")) ready to ship",
                             lead: blocked.isEmpty ? orderLine(train) : "\(plural(blocked.count, "service")) blocked. \(orderLine(train))")
                if !train["cycle"].array.isEmpty {
                    Banner(title: "The services depend on each other in a circle",
                           detail: train["cycle"].array.compactMap(\.string).joined(separator: " → "), symbol: "arrow.triangle.2.circlepath")
                        .padding(.bottom, 12)
                }
                let known = Set(Self.states.map(\.0).filter { !$0.isEmpty })
                let firstState = Self.states.first { state in services.contains { ($0["state"].string ?? "") == state.0 } }?.0
                ForEach(Self.states, id: \.0) { state, title in
                    let group = services.filter { state.isEmpty ? !known.contains($0["state"].string ?? "") : $0["state"].string == state }
                    if !group.isEmpty {
                        SectionLabel(title, top: state == firstState ? 0 : 24)
                        ForEach(group, id: \.["key"]) { service in self.service(service) }
                    }
                }
            }
        }
        .keepsFresh(data, model, every: 30)
    }

    private func orderLine(_ train: JSON) -> String {
        let order = train["order"].array.compactMap(\.string)
        return order.isEmpty ? "" : "Tags go out in this order: \(order.joined(separator: ", "))."
    }

    @ViewBuilder
    private func service(_ service: JSON) -> some View {
        let key = service["key"].text
        let isOpen = open == key
        let items = service["items"].array
        let after = service["after"].array.compactMap(\.string)
        Button { withMotion(Motion.fold) { open = isOpen ? nil : key } } label: {
            HStack(spacing: 12) {
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.tertiary)
                    .rotationEffect(.degrees(isOpen ? 90 : 0))
                VStack(alignment: .leading, spacing: 2) {
                    Text(key).font(.system(size: 13, weight: .medium)).foregroundStyle(Ink.label)
                    Text(service["reasons"].array.first?.string ?? (after.isEmpty ? plural(items.count, "item") : "After \(after.joined(separator: ", "))"))
                        .font(.system(size: 12)).foregroundStyle(Ink.tertiary).lineLimit(1)
                }
                Spacer(minLength: 8)
                Text(service["tag"].string.map { "since \($0)" } ?? "Never released").font(.system(size: 12)).foregroundStyle(Ink.tertiary)
            }
            .padding(.horizontal, 10)
            .frame(minHeight: 46)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .accessibilityValue(isOpen ? "open" : "folded")
        VStack(alignment: .leading, spacing: 2) {
            if isOpen {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(service["reasons"].array.dropFirst().compactMap(\.string), id: \.self) { reason in
                        Label(reason, systemImage: "exclamationmark.circle").font(TextStyle.callout).foregroundStyle(Ink.secondary).padding(.horizontal, 10)
                    }
                    ForEach(Array(items.enumerated()), id: \.offset) { _, item in TrainItem(model: model, item: item) }
                    let untracked = service["untracked"].array
                    if !untracked.isEmpty {
                        Text("\(plural(untracked.count, "pull request")) with no item").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.tertiary)
                            .padding(.horizontal, 10).padding(.top, 8)
                        ForEach(Array(untracked.enumerated()), id: \.offset) { _, pr in
                            ReportRow(title: pr["title"].string ?? pr["label"].text, detail: pr["label"].string,
                                      action: URL(string: pr["url"].string ?? "").map { url in { NSWorkspace.shared.open(url) } })
                        }
                    }
                    let steps = service["rollback"]["steps"].array.compactMap(\.string)
                    if !steps.isEmpty {
                        Text("To go back to \(service["rollback"]["to"].string ?? "the last tag")").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.tertiary)
                            .padding(.horizontal, 10).padding(.top, 10)
                        Text(steps.joined(separator: "\n"))
                            .font(.system(size: 11.5, design: .monospaced)).foregroundStyle(Ink.secondary).textSelection(.enabled)
                            .padding(10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.fill))
                            .padding(.horizontal, 10)
                    }
                }
                .padding(.leading, 26)
                .padding(.bottom, 10)
                .transition(.opacity)
            }
        }
        .clipped()
    }
}

/// One item on the train: its name, stage, and each proof it has or lacks.
private struct TrainItem: View {
    let model: TodayModel
    let item: JSON
    @Environment(\.openItem) private var openItem

    var body: some View {
        let id = item["id"].text
        Button { openItem(id) } label: {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 8) {
                    Text(model.agents.first { $0.id == id }?.short ?? item["title"].text).font(.system(size: 13)).foregroundStyle(Ink.label).lineLimit(1)
                    Text(id).font(.system(size: 12)).foregroundStyle(Ink.tertiary)
                    Spacer(minLength: 8)
                    StageTrack(stage: item["stage"].string ?? "")
                }
                HStack(spacing: 12) {
                    ForEach(Array(item["matrix"]["cells"].array.enumerated()), id: \.offset) { _, cell in
                        let mark = cell["mark"].string
                        Label(cell["label"].text, systemImage: mark == "yes" ? "checkmark.circle.fill" : mark == "no" ? "xmark.circle.fill" : "circle.dashed")
                            .font(.system(size: 11.5))
                            .foregroundStyle(mark == "yes" ? Ink.secondary : mark == "no" ? Ink.bad : Ink.tertiary)
                            .lineLimit(1)
                            .help(cell["text"].text)
                    }
                }
                if let next = item["next"]["what"].string {
                    Text("Next: \(next)").font(.system(size: 12)).foregroundStyle(Ink.tertiary).lineLimit(2)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .help("Open \(id)")
    }
}
