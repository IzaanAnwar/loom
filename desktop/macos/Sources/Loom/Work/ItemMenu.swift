import AppKit
import SwiftUI

/// A card's menu: open, rename, plan, labels, module, copy, archive.
struct ItemMenu: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        Button("Open") { model.select(item.selection) }
        Button("Open in Window") { model.openWindow(item.selection) }
        Button("Rename") {
            model.select(item.selection)
            model.shell.renaming = item.selection
        }
        Divider()
        Menu("Plan for") {
            ForEach(Lane.allCases) { lane in
                Button(lane.title) { Task { await model.move(item, to: lane, before: nil) } }
                    .disabled(lane == item.lane)
                    .help(lane == item.lane ? "It is planned for \(lane.title) already" : "")
            }
        }
        if item.kind == .shared {
            let labels = model.allLabels
            if !labels.isEmpty {
                Menu("Labels") {
                    ForEach(labels, id: \.self) { label in
                        Toggle(label, isOn: Binding(
                            get: { item.labels.contains(label) },
                            set: { _ in Task { await model.toggleLabel(label, on: item) } }
                        ))
                    }
                }
            }
            Menu("Module") {
                Button("None") { Task { await model.editShared(item.id, ["parent": .null]) } }
                ForEach(model.sharedItems.filter { $0.id != item.id && $0.ended == nil && !$0.isArchived }) { other in
                    Button(other.short) { Task { await model.editShared(item.id, ["parent": .string(other.id)]) } }
                }
            }
            Button("Show Its Parts") {
                model.shell.clearFilters()
                model.shell.moduleFilter = item.id
            }
        }
        if item.kind == .agent, item.sharedID == nil, !model.shared.isEmpty {
            Menu("Link to a Shared Item") {
                ForEach(model.sharedItems.filter { $0.ended == nil && !$0.isArchived }) { shared in
                    Button(shared.short) {
                        Task { await model.act("agent.link", ["id": .string(item.id), "shared": .string(shared.id)], done: "Linked to “\(shared.short)”") }
                    }
                }
            }
        }
        Divider()
        Button("Copy ID") { copy(item.id) }
        Button("Copy Link") { copy(item.link) }
        Button("Copy for an Agent") { copy(model.agentBrief(for: item)) }
        if item.kind == .shared {
            Divider()
            Button(item.isArchived ? "Restore" : "Archive") { Task { await model.setArchived(item.id, !item.isArchived) } }
        }
    }

    private func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

/// A title edited in place. Return saves, Escape cancels, clicking elsewhere saves.
struct TitleField: View {
    let title: String
    let font: Font
    let commit: (String?) -> Void
    @State private var text = ""
    @State private var isDone = false
    @FocusState private var isFocused: Bool

    var body: some View {
        TextField("Title", text: $text, axis: .vertical)
            .textFieldStyle(.plain)
            .font(font)
            .lineLimit(1...4)
            .focused($isFocused)
            .onSubmit { finish(text) }
            .onExitCommand { finish(nil) }
            .onChange(of: isFocused) { _, focused in if !focused { finish(text) } }
            .task {
                text = title
                try? await Task.sleep(for: .milliseconds(40))
                isFocused = true
            }
    }

    private func finish(_ value: String?) {
        guard !isDone else { return }
        isDone = true
        commit(value)
    }
}

/// A message to one session; a refused one keeps what was typed.
struct SessionMessage: View {
    let model: TodayModel
    let session: AgentBoard.LiveSession
    let close: () -> Void
    @State private var text = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Message \(session.name)").font(TextStyle.headline)
            TextField("It reads this after its next step", text: $text, axis: .vertical).lineLimit(2...5).frame(width: Metrics.popover)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: close).keyboardShortcut(.cancelAction)
                ActionButton("Send") {
                    if await model.act("session.message", ["id": .string(session.id), "text": .string(text.trimmed)], done: "Sent to \(session.name)") { close() }
                }
                .keyboardShortcut(.defaultAction)
                .off(text.trimmed.isEmpty ? "Write a message first" : nil)
            }
        }
        .padding(14)
    }
}

