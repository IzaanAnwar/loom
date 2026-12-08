// Panel layout adapted from OpenBoard's task panel (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

struct ItemPanel: View {
    let model: TodayModel
    @State private var tab = Tab.details
    private enum Tab: String, CaseIterable { case details = "Details"; case history = "History" }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Picker("Item view", selection: $tab) {
                    ForEach(Tab.allCases, id: \.self) { Text($0.rawValue) }
                }
                .labelsHidden()
                .pickerStyle(.segmented)
                Button { model.select(nil) } label: { Image(systemName: "xmark") }
                    .help("Close item")
            }
            if let shared = model.selectedShared {
                Text(shared.title).font(.title3.bold())
                if tab == .details { sharedDetails(shared) }
                else { changes(shared.history) }
            } else if let agent = model.agentDetail {
                Text(agent.detail.work.title).font(.title3.bold())
                if tab == .details { agentDetails(agent) }
                else { changes(agent.history) }
            } else {
                ProgressView()
            }
            Spacer(minLength: 0)
        }
        .padding(16)
        .frame(width: 320, alignment: .topLeading)
        .onExitCommand { model.select(nil) }
    }

    private func sharedDetails(_ item: SharedCard) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text(item.body).textSelection(.enabled)
                if let assignee = item.assignee { LabeledContent("Assignee", value: assignee) }
                if let ended = item.ended {
                    Text("\(ended.capitalized) · was \(item.stage.words)").foregroundStyle(.secondary)
                } else {
                    Text(item.stage.words).foregroundStyle(.secondary)
                }
                ForEach(item.labels, id: \.self) { Label($0, systemImage: "tag") }
                if let parent = item.parent, let card = model.shared.first(where: { $0.id == parent }) {
                    Button(card.title) { model.select(.shared(card.id)) }
                }
                ForEach(Array(item.parts.enumerated()), id: \.offset) { entry in
                    let link = entry.element.link
                    Label("\(link.localID) · \(link.laptop)", systemImage: "cpu")
                }
                ShareLink(item: item.link)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func agentDetails(_ item: AgentDetail) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let body = item.detail.work.body { Text(body).textSelection(.enabled) }
                if let id = item.sharedID, let shared = model.shared.first(where: { $0.id == id }) {
                    Button(shared.title) { model.select(.shared(id)) }
                }
                ForEach(item.detail.prs) { pr in Link(pr.title ?? pr.url.absoluteString, destination: pr.url) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func changes(_ history: [FieldChange]) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if history.isEmpty { Text("No changes recorded.").foregroundStyle(.secondary) }
                ForEach(Array(history.enumerated()), id: \.offset) { entry in
                    let change = entry.element
                    VStack(alignment: .leading, spacing: 4) {
                        Text(change.field.replacingOccurrences(of: "_", with: " ").capitalized).font(.headline)
                        Text("\(change.old.label) → \(change.new.label)").textSelection(.enabled)
                        Text(change.at).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
