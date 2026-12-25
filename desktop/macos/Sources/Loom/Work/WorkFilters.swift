import SwiftUI

/// Group: Status, Now/Next/Later, Shared with the Team or Finished; the repo; and, for shared items, who, which label
/// and which module.
struct GroupMenu: View {
    let model: TodayModel

    var body: some View {
        @Bindable var shell = model.shell
        BarMenu(title: shell.filterSummary,
                symbol: shell.hasFilters ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease",
                help: "Group by status, plan, shared items or finished; pick a repo; show only what asks you") {
            Picker("Group", selection: $shell.grouping) {
                ForEach(Shell.Grouping.allCases) { grouping in
                    Text(grouping.title).tag(grouping)
                }
            }
            .pickerStyle(.inline)
            if !shell.spaces.isEmpty {
                Picker("Repo", selection: $shell.spaceKey) {
                    Text("All Repos").tag(String?.none)
                    ForEach(shell.spaces) { space in Text(space.name).tag(Optional(space.key)) }
                }
                .pickerStyle(.inline)
            }
            Divider()
            Toggle("Asks You", isOn: $shell.asksOnly)
            if shell.grouping != .shared {
                Toggle("Stale (\(model.agentItems.filter(\.isStale).count))", isOn: $shell.staleOnly)
                    .help("Started, no agent on it, and nothing moved for a week: triage them (⌃⌘T)")
            }
            if shell.grouping == .shared { SharedFilters(model: model) }
            if shell.hasFilters {
                Divider()
                Button("Clear Filters") { shell.clearFilters() }
            }
        }
    }
}

/// Who, which label, which module, and archived: the shared items' filters.
private struct SharedFilters: View {
    let model: TodayModel

    var body: some View {
        @Bindable var shell = model.shell
        Divider()
        Menu("Assignee") {
            Toggle("No one", isOn: member(\.assigneeFilter, ""))
            ForEach(model.allAssignees, id: \.self) { Toggle(model.person($0), isOn: member(\.assigneeFilter, $0)) }
        }
        if !model.allLabels.isEmpty {
            Menu("Label") {
                ForEach(model.allLabels, id: \.self) { Toggle($0, isOn: member(\.labelFilter, $0)) }
            }
        }
        if !model.modules.isEmpty {
            Picker("Module", selection: $shell.moduleFilter) {
                Text("Any").tag(String?.none)
                ForEach(model.modules) { Text($0.short).tag(Optional($0.id)) }
            }
        }
        Toggle("Archived Only", isOn: $shell.showsArchived)
    }

    private func member(_ keyPath: ReferenceWritableKeyPath<Shell, Set<String>>, _ value: String) -> Binding<Bool> {
        let shell = model.shell
        return Binding(
            get: { shell[keyPath: keyPath].contains(value) },
            set: { isOn in
                if isOn { shell[keyPath: keyPath].insert(value) } else { shell[keyPath: keyPath].remove(value) }
            }
        )
    }
}
