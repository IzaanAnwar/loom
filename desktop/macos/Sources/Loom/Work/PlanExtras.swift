import SwiftUI

/// Over the Plan: what others changed in it since the owner last looked, folded to one line, with Mark Seen. On the
/// board, also how many GitHub issues wait to be planned, which the list shows below its lanes.
struct PlanChanges: View {
    let model: TodayModel
    let onBoard: Bool
    @State private var roadmap: PageData
    @State private var planned: PageData
    @State private var isOpen = false

    init(model: TodayModel, onBoard: Bool) {
        self.model = model
        self.onBoard = onBoard
        _roadmap = State(initialValue: PageData(PageRead.roadmap, answered: model))
        _planned = State(initialValue: PageData(PageRead.planned, answered: model))
    }

    var body: some View {
        let changes = roadmap.value?["changes"].array ?? []
        let issues = onBoard ? planned.value?["issues"].count ?? 0 : 0
        VStack(alignment: .leading, spacing: 0) {
            if !changes.isEmpty {
                FoldRow(isOpen: isOpen) {
                    HStack(spacing: 8) {
                        FoldHead(title: "Plan changes since you looked", count: changes.count, isOpen: isOpen) {
                            withMotion(isOpen ? Motion.shut : Motion.fold) { isOpen.toggle() }
                        }
                        ActionButton("Mark Seen", help: "Every change so far counts as seen") {
                            if let seq = roadmap.value?["seq"].int { await model.perform(.planSeen(upTo: seq)) }
                        }
                        .buttonStyle(.aside)
                        .padding(.trailing, 8)
                    }
                } content: {
                    ForEach(Array(changes.prefix(12).enumerated()), id: \.offset) { _, change in
                        ReportRow(title: PlanChange.words(change, named: model.named), detail: PlainWords.actor(change["actor_id"].text)) {
                            Ago(value: change["ts"])
                        }
                        .padding(.leading, 22)
                    }
                }
            }
            if issues > 0 {
                HStack(spacing: 8) {
                    Image(systemName: "circle.dashed").foregroundStyle(Ink.tertiary)
                    Text("\(plural(issues, "GitHub issue")) \(issues == 1 ? "waits" : "wait") to be planned")
                        .foregroundStyle(Ink.secondary)
                    Button("Show in List") { model.shell.layout = .list }.buttonStyle(.quietLink)
                    Spacer(minLength: 0)
                }
                .font(TextStyle.callout)
                .padding(.horizontal, 12)
                .frame(height: 34)
            }
        }
        .padding(.horizontal, 22)
        .padding(.top, changes.isEmpty && issues == 0 ? 0 : 8)
        .keepsFresh(roadmap, model, every: 30)
        .keepsFresh(planned, model, every: 60, key: onBoard ? "board" : "")
    }
}

/// One plan change in words: "ITEM-3 planned for later", "A plan proposed for ITEM-9".
enum PlanChange {
    static func words(_ event: JSON, named: (String) -> String = { $0 }) -> String {
        let item = event["work_id"].string.map(named) ?? "An item"
        switch event["type"].string ?? event["kind"].string {
        case "work.planned": return "\(item) planned for \(event["data"]["to"].string.map { Lane(rawValue: $0)?.title ?? $0 } ?? "another lane")"
        case "work.created": return "\(item) created on the plan"
        case "work.decomposed": return "\(item) split into parts"
        case "work.cancelled": return "\(item) cancelled"
        case "work.edited": return "\(item) edited"
        case "decision.asked": return "A plan proposed for \(item)"
        case "decision.answered": return "A plan for \(item) answered"
        default: return item
        }
    }
}

/// Under the Plan's lanes: open GitHub issues no item carries yet, each planned for a lane or parked, and the stale
/// ones parked at once.
struct PlanIssues: View {
    let model: TodayModel
    @State private var data: PageData

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(PageRead.planned, answered: model))
    }

    private var isOpen: Bool { !model.shell.folded.contains(Self.group) }
    private static let group = "plan.issues"

    var body: some View {
        let issues = data.value?["issues"].array ?? []
        let stale = data.value?["stale_issues"].array.compactMap(\.string) ?? []
        VStack(alignment: .leading, spacing: 0) {
            if !issues.isEmpty {
                HStack(spacing: 8) {
                    FoldHead(title: "GitHub issues not planned", count: issues.count, isOpen: isOpen) {
                        withMotion(isOpen ? Motion.shut : Motion.fold) {
                            if isOpen { model.shell.folded.insert(Self.group) } else { model.shell.folded.remove(Self.group) }
                        }
                    }
                    if !stale.isEmpty {
                        ActionButton("Park \(plural(stale.count, "Stale Issue"))", help: "Parks the issues untouched on GitHub for a while; one that changes comes back") {
                            await model.perform(.park([]))
                        }
                        .buttonStyle(.aside)
                        .padding(.trailing, 8)
                    }
                }
                if isOpen {
                    ForEach(issues, id: \.["ref"].text) { issue in IssueLine(model: model, issue: issue) }
                }
            }
        }
        .keepsFresh(data, model, every: 60)
    }
}

/// One untriaged issue: its reference and title, then Plan For and Park.
private struct IssueLine: View {
    let model: TodayModel
    let issue: JSON
    @Environment(\.openURL) private var openURL

    var body: some View {
        let ref = issue["ref"].text
        HStack(spacing: 10) {
            Text(ref).font(TextStyle.itemID).foregroundStyle(Ink.tertiary).lineLimit(1)
            Text(issue["title"].text).foregroundStyle(Ink.label).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
            if let url = issue["url"].string.flatMap(URL.init(string:)) {
                IconButton("arrow.up.right.square", help: "Open \(ref) on GitHub") { openURL(url) }
            }
            ActionButton("Park", help: "Out of the way until it changes on GitHub") { await model.perform(.park([ref])) }
                .buttonStyle(.aside)
            Menu {
                ForEach(Lane.allCases) { lane in
                    Button(lane.title) { Task { await model.perform(.plan(issue: ref, for: lane)) } }
                }
            } label: {
                Text("Plan For")
            }
            .menuStyle(.button)
            .buttonStyle(.secondary)
            .fixedSize()
            .help("A new item for it in that lane; loom writes back to the issue as it moves")
        }
        .font(TextStyle.body)
        .padding(.horizontal, 12)
        .frame(minHeight: 38)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(ref): \(issue["title"].text)")
    }
}
