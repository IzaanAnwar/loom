// Adapted from loom's web board pages (routes/releases, routes/train); layout after OpenBoard (MIT). See
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// What is in prod and what waits to go: each service's prod tag and what merged since, the releases loom recorded
/// and their prod checks, and who holds a release lease.
struct ReleasesStatus: View {
    let model: TodayModel
    let days: Int
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static func reading(days: Int) -> PageRead { PageRead("releases.get") }

    init(model: TodayModel, days: Int) {
        self.model = model
        self.days = days
        _data = State(initialValue: PageData(Self.reading(days: days), answered: model))
    }
    @State private var open: String?

    var body: some View {
        PageBody(data: data, title: "Releases") { view in
            let services = view["services"].array
            let waiting = services.filter { !waitingPRs($0).isEmpty }
            let leases = view["leases"].array
            InsightsColumn {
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
                if services.isEmpty { EmptyState.line("No services are set up for releases.").padding(.horizontal, 10) }
                ForEach(services, id: \.["key"]) { service in self.service(service) }
                let releases = view["releases"].array.filter { within($0["recorded_at"], days: days) }
                if !releases.isEmpty {
                    SectionLabel("Released in the last \(days) days")
                    ForEach(Array(releases.prefix(30).enumerated()), id: \.offset) { _, release in
                        ReportRow(title: release["tags"].entries.map { "\($0.key) \($0.value.text)" }.joined(separator: ", "),
                                  detail: plural(release["work"].count + release["work_ids"].count, "item")) {
                            if !release["verified_at"].isNull || release["checked"].bool { StateWord("Checked in prod") }
                            else if release["checks_missing"].bool { StateWord("Prod checks missing", isBad: true) }
                            else { StateWord("Checks due") }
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
        FoldRow(isOpen: isOpen) {
            Button { withMotion(isOpen ? Motion.shut : Motion.fold) { open = isOpen ? nil : key } } label: {
                HStack(spacing: 12) {
                    Image(systemName: "chevron.right").font(Glyph.fold).foregroundStyle(Ink.tertiary)
                        .rotationEffect(.degrees(isOpen ? 90 : 0)).opacity(prs.isEmpty ? 0 : 1)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(key).font(TextStyle.rowTitle).foregroundStyle(Ink.label)
                        Text([service["repo"].string, service["installed"]["sha"].string.map { "installed \($0.prefix(8))" }].compactMap { $0 }.joined(separator: ", "))
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                    }
                    Spacer(minLength: 8)
                    Text(prs.isEmpty ? "Nothing waiting" : "\(plural(prs.count, "change")) waiting").font(TextStyle.callout).foregroundStyle(prs.isEmpty ? Ink.tertiary : Ink.label)
                    Text(service["tag"].string ?? "Never released").font(TextStyle.mono).foregroundStyle(Ink.secondary)
                    if !service["verified_at"].isNull { StateWord("Prod checked") } else if !service["tag"].isNull { StateWord("Prod check missing") }
                }
                .padding(.horizontal, 10)
                .frame(minHeight: 46)
                .contentShape(Rectangle())
            }
            .buttonStyle(.row())
            .disabled(prs.isEmpty)
            .accessibilityValue(prs.isEmpty ? "" : isOpen ? "open" : "folded")
        } content: {
            ForEach(Array(prs.enumerated()), id: \.offset) { _, pr in
                ReportRow(title: pr["title"].text, detail: "#\(pr["number"].text)" + (pr["work_id"].string.map { ", \($0)" } ?? ""),
                          action: URL(string: pr["url"].string ?? "").map { url in { Task { await LinkPolicy.open(url, in: model) } } })
                    .padding(.leading, 26)
            }
        }
    }
}

/// The release train: each service in tag order, ready, waiting on another or blocked, with its items' proof and how
/// to go back.
struct ReleasesTrain: View {
    let model: TodayModel
    @State private var data: PageData

    /// What it reads first; picking it in Insights reads the same ahead, so it opens drawn.
    static let reading = PageRead("train.get")

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(Self.reading, answered: model))
    }
    @State private var open: String?

    private static let states = [("ready", "Ready"), ("ready_after", "Ready after another service"), ("blocked", "Blocked"), ("", "Nothing to ship")]

    var body: some View {
        PageBody(data: data, title: "the release train") { train in
            let services = train["services"].array
            let ready = services.filter { $0["state"].string == "ready" }
            let blocked = services.filter { $0["state"].string == "blocked" }
            InsightsColumn {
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
        FoldRow(isOpen: isOpen) {
            Button { withMotion(isOpen ? Motion.shut : Motion.fold) { open = isOpen ? nil : key } } label: {
                HStack(spacing: 12) {
                    Image(systemName: "chevron.right").font(Glyph.fold).foregroundStyle(Ink.tertiary)
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(key).font(TextStyle.rowTitle).foregroundStyle(Ink.label)
                        Text(PlainWords.reasons(service["reasons"].array.compactMap(\.string)) ?? (after.isEmpty ? plural(items.count, "item") : "After \(after.joined(separator: ", "))"))
                            .font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    Text(service["tag"].string.map { "since \($0)" } ?? "Never released").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                }
                .padding(.horizontal, 10)
                .frame(minHeight: 46)
                .contentShape(Rectangle())
            }
            .buttonStyle(.row())
            .accessibilityValue(isOpen ? "open" : "folded")
        } content: {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in TrainItem(model: model, item: item) }
                let untracked = service["untracked"].array
                if !untracked.isEmpty {
                    Text("\(plural(untracked.count, "pull request")) with no item").font(TextStyle.label).foregroundStyle(Ink.tertiary)
                        .padding(.horizontal, 10).padding(.top, 8)
                    ForEach(Array(untracked.enumerated()), id: \.offset) { _, pr in
                        ReportRow(title: pr["title"].string ?? pr["label"].text, detail: pr["label"].string,
                                  action: URL(string: pr["url"].string ?? "").map { url in { Task { await LinkPolicy.open(url, in: model) } } })
                    }
                }
                let steps = service["rollback"]["steps"].array.compactMap(\.string)
                if !steps.isEmpty {
                    Text("To go back to \(service["rollback"]["to"].string ?? "the last tag")").font(TextStyle.label).foregroundStyle(Ink.tertiary)
                        .padding(.horizontal, 10).padding(.top, 10)
                    Text(steps.joined(separator: "\n"))
                        .font(TextStyle.code).foregroundStyle(Ink.secondary).textSelection(.enabled)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
                        .padding(.horizontal, 10)
                }
            }
            .padding(.leading, 26)
            .padding(.bottom, 10)
        }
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
                    Text(model.agents.first { $0.id == id }?.short ?? item["title"].text).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                    Text(id).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                    Spacer(minLength: 8)
                    StageTrack(stage: item["stage"].string ?? "")
                }
                HStack(spacing: 12) {
                    ForEach(Array(item["matrix"]["cells"].array.enumerated()), id: \.offset) { _, cell in
                        let mark = cell["mark"].string
                        Label(cell["label"].text, systemImage: mark == "yes" ? "checkmark.circle.fill" : mark == "no" ? "xmark.circle.fill" : "circle.dashed")
                            .font(TextStyle.detail)
                            .foregroundStyle(mark == "yes" ? Ink.secondary : mark == "no" ? Ink.bad : Ink.tertiary)
                            .lineLimit(1)
                            .help(PlainWords.proof(cell["text"].text))
                    }
                }
                if let next = item["next"]["what"].string {
                    Text("Next: \(next)").font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(2)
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
