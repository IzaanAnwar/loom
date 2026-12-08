import SwiftUI

struct TodayView: View {
    @State private var model = TodayModel()

    var body: some View {
        Group {
            if let board = model.snapshot {
                List {
                    Section(board.date) {
                        ForEach(board.warnings, id: \.self) { warning in
                            Label(warning, systemImage: "exclamationmark.circle").foregroundStyle(.orange)
                        }
                    }
                    cards("Needs you", board.blocked)
                    cards("Today’s items", board.today)
                    cards("In progress", board.inProgress)
                    cards("Done today", board.doneToday)
                }
            } else if let error = model.error {
                ContentUnavailableView("Can’t open Loom", systemImage: "exclamationmark.triangle", description: Text(error))
            } else {
                ProgressView("Opening Loom")
            }
        }
        .navigationTitle("Today")
        .task { await model.watch() }
    }

    @ViewBuilder
    private func cards(_ heading: String, _ cards: [AgentCard]) -> some View {
        Section(heading) {
            if cards.isEmpty { Text("No items").foregroundStyle(.secondary) }
            ForEach(cards) { card in
                HStack {
                    Text(card.title)
                    Spacer()
                    Text(card.id).foregroundStyle(.secondary).monospaced()
                }
            }
        }
    }
}
