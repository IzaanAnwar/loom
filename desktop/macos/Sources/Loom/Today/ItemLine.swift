import AppKit
import SwiftUI

/// A section of item lines under a small grey label.
struct ItemSection: View {
    let model: TodayModel
    let title: String
    let items: [BoardItem]
    let none: String
    var finished = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionLabel(title)
            if items.isEmpty {
                Text(none).foregroundStyle(Ink.tertiary).padding(.horizontal, 12).padding(.vertical, 10)
            }
            ForEach(items) { item in ItemLine(model: model, item: item, finished: finished) }
        }
        .motion(Motion.fold, value: items.map(\.id))
    }
}

/// One item as a line that opens it in the panel beside the page; the second click of a double-click opens it in its
/// own window instead, so only one of the two happens.
struct ItemLine: View {
    let model: TodayModel
    let item: BoardItem
    var finished = false

    var body: some View {
        Button(action: open) {
            WorkRow(model: model, item: item, finished: finished)
                .padding(.horizontal, 12)
                .frame(height: 38)
                .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: model.selection == item.selection))
        .contextMenu { ItemMenu(model: model, item: item) }
        .transition(.opacity)
    }

    private func open() {
        if NSApp.currentEvent?.clickCount == 2 {
            model.select(nil)
            model.openWindow(item.selection)
        } else {
            model.select(model.selection == item.selection ? nil : item.selection)
        }
    }
}
