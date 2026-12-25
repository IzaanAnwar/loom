import AppKit
import SwiftUI

/// A section of item lines under a small grey label.
struct ItemSection: View {
    let model: TodayModel
    let title: String
    let items: [BoardItem]
    let none: String
    var finished = false
    /// False on an agent's own page, where every line is its own.
    var showsAgent = true
    /// True in a narrow column, so its lines lay out narrow from their first frame.
    var narrow = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionLabel(title)
            if items.isEmpty {
                Text(none).foregroundStyle(Ink.tertiary).padding(.horizontal, 12).padding(.vertical, 10)
            }
            ForEach(items) { item in
                ItemLine(model: model, item: item, selected: model.selection == item.selection,
                         renaming: model.shell.renaming == item.selection, finished: finished, showsAgent: showsAgent, narrow: narrow)
                    .transition(.opacity)
            }
        }
        .motion(Motion.fold, value: items.map(\.id))
    }
}

/// One item as a line that opens it in the panel beside the page (`TodayModel.click`). It takes its selection and
/// whether it is being renamed as values, so a click or a rename redraws only the lines whose look changes.
struct ItemLine: View {
    let model: TodayModel
    let item: BoardItem
    let selected: Bool
    var renaming = false
    var finished = false
    var showsAgent = true
    var narrow = false
    var note: WorkSince.Note?
    var notesColumn = false
    /// On Work: the items in the order shown, so ⌘-click and ⇧-click pick lines; nil where lines aren't picked.
    var order: [String]?

    private var picked: Bool { order != nil && model.shell.picks.contains(item.id) }

    var body: some View {
        Button {
            if let order { model.click(item, order: order) } else { model.click(item.selection) }
        } label: {
            WorkRow(model: model, item: item, renaming: renaming, finished: finished, showsAgent: showsAgent,
                    narrow: narrow, note: note, notesColumn: notesColumn, selected: selected || picked)
                .padding(.horizontal, 12)
                .frame(height: 38)
                .contentShape(Rectangle())
                .overlay(alignment: .leading) { if picked { PickMark() } }
        }
        .buttonStyle(.row(selected: selected || picked))
        .accessibilityLabel([picked ? "Picked" : nil, item.spoken(finished: finished, showsAgent: showsAgent, now: .now), note?.line]
            .compactMap { $0 }.joined(separator: ", "))
        .accessibilityAddTraits(selected || picked ? .isSelected : [])
        .accessibilityAction(named: picked ? "Unpick" : "Pick") { model.shell.picks.toggle(item.id) }
        .accessibilityAction(named: "Open in New Window") { model.openWindow(item.selection) }
        .contextMenu { ItemMenu(model: model, item: item) }
    }
}
