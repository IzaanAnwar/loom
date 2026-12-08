// Archive list adapted from OpenBoard's ArchivedTasksView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Shared items someone archived, newest first, each with Restore; then this Mac's finished agent items. Archiving
/// and restoring change neither the stage nor the plan.
struct ArchiveView: View {
    let model: TodayModel
    @State private var finished: [AgentCard] = []

    private var archived: [SharedCard] {
        model.shared
            .filter { $0.archivedAt != nil && model.shell.inSpace(BoardItem($0)) }
            .sorted { ($0.archivedAt ?? "") > ($1.archivedAt ?? "") }
    }

    var body: some View {
        List(selection: Binding(get: { model.selection }, set: { model.select($0) })) {
            Section("Archived shared items") {
                if archived.isEmpty {
                    Text("Nothing archived. Archive an item from its menu or panel; it waits here until you restore it.")
                        .foregroundStyle(.secondary)
                }
                ForEach(archived) { card in
                    HStack(spacing: 10) {
                        StageBadge(stage: card.stage, ended: card.ended).frame(width: 96, alignment: .leading)
                        Text(card.title).lineLimit(1)
                        Spacer(minLength: 8)
                        if let at = card.archivedAt?.loomDate {
                            Text(at, format: .relative(presentation: .named)).font(.caption).foregroundStyle(.secondary)
                        }
                        Button("Restore") { Task { await model.setArchived(card.id, false) } }
                            .glassButton()
                            .controlSize(.small)
                    }
                    .padding(.vertical, 2)
                    .tag(TodayModel.Selection.shared(card.id))
                    .contextMenu {
                        Button("Restore") { Task { await model.setArchived(card.id, false) } }
                    }
                }
            }
            Section("Finished agent items") {
                if finished.isEmpty { Text("No finished agent items.").foregroundStyle(.secondary) }
                ForEach(finished.map(BoardItem.init).filter(model.shell.inSpace)) { item in
                    ItemRow(model: model, item: item).tag(item.selection)
                }
            }
        }
        .listStyle(.inset)
        .task(id: model.agents.count) {
            guard let client = model.client else { return }
            finished = (try? await client.call("agent.list", arguments: AgentQuery(done: true))) ?? []
        }
    }
}
