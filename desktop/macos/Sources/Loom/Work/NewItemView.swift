import SwiftUI

/// A new item for the shared board.
struct NewItemView: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var title = ""
    @State private var notes = ""
    @State private var assignee = ""
    @State private var parent = ""
    @State private var horizon = Lane.now
    @State private var labels = ""
    @State private var failure: String?
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section {
                    TextField("Title", text: $title, prompt: Text("What should be different when it’s done")).focused($focused)
                    TextField("Description", text: $notes, prompt: Text("Why it matters"), axis: .vertical).lineLimit(3...8)
                }
                Section {
                    Picker("Plan", selection: $horizon) {
                        ForEach(Lane.allCases) { lane in Text(lane.title).tag(lane) }
                    }
                    .pickerStyle(.segmented)
                    Picker("Assignee", selection: $assignee) {
                        Text("No one").tag("")
                        ForEach(model.teammates) { person in Text(person.label).tag(person.id) }
                    }
                    Picker("Module", selection: $parent) {
                        Text("None").tag("")
                        ForEach(model.shared.filter { $0.isOpen && $0.archivedAt == nil }) { item in Text(item.title).tag(item.id) }
                    }
                    TextField("Labels", text: $labels, prompt: Text("docs, release"))
                    if let space = model.shell.space { LabeledContent("Repo", value: space.name) }
                }
                if let failure {
                    Label(failure, systemImage: "exclamationmark.circle.fill").foregroundStyle(Ink.bad)
                }
            }
            .formStyle(.grouped)
            .fixedSize(horizontal: false, vertical: true)
        }
        .frame(width: Metrics.sheet)
        .navigationTitle("New Shared Item")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
            }
            ToolbarItem(placement: .confirmationAction) {
                ActionButton("Create") { await create() }
                    .keyboardShortcut(.defaultAction)
                    .off(title.trimmed.isEmpty ? "Give it a title first" : nil)
            }
        }
        .closesSheetOnEscape { dismiss() }
        .onAppear { focused = true }
        .task { await model.loadTeammates() }
    }

    private func create() async {
        failure = await model.newItem(
            title: title, body: notes,
            assignee: assignee.nilIfEmpty, parent: parent.nilIfEmpty, horizon: horizon.rawValue,
            labels: labels.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        )
        if failure == nil { dismiss() }
    }
}
