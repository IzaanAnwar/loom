import SwiftUI

/// An item in its own window (⌘O, double-click, Open in Window): its full page.
struct ItemWindow: View {
    let model: TodayModel
    let id: String

    private var selection: TodayModel.Selection { id.hasPrefix("shared:") ? .shared(id) : .agent(id) }

    var body: some View {
        ItemDetail(model: model, selection: selection)
            .overlay(alignment: .bottom) { if model.failure?.on != id { ActionResult(model: model) } }
            .environment(\.avatarHues, model.avatarHues)
            .navigationTitle(model.title(ofShared: id) ?? model.agents.first { $0.id == id }?.title ?? "Item")
    }
}
