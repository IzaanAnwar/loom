import SwiftUI

struct TodayView: View {
    let model: TodayModel

    var body: some View {
        Group {
            if let board = model.snapshot {
                List {
                    Section("Needs you") {
                        if board.decisions.isEmpty && board.asks.isEmpty && board.reviews.isEmpty && board.blocked.isEmpty {
                            Text("You’re caught up.").foregroundStyle(.secondary)
                        }
                        ForEach(board.decisions) { decision in
                            DecisionCard(decision: decision, disabled: model.isActing) { answer in
                                Task { await model.answer(decision.id, answer) }
                            }
                        }
                        ForEach(board.asks) { message in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(message.fromName ?? message.id).font(.headline)
                                Text(message.text).textSelection(.enabled)
                            }
                        }
                        ForEach(board.reviews) { review in
                            Link(destination: review.url) { Label(review.title, systemImage: "arrow.up.right.square") }
                        }
                        ForEach(board.blocked) { item in
                            AgentRow(card: item, select: model.select)
                        }
                    }
                    rows("Today’s items", board.today)
                    rows("In progress", board.inProgress)
                    rows("Done today", board.doneToday)
                    ForEach(board.warnings, id: \.self) { warning in
                        Label(warning, systemImage: "exclamationmark.circle").foregroundStyle(.orange)
                    }
                }
            } else if let error = model.error {
                ContentUnavailableView("Can’t open Loom", systemImage: "exclamationmark.triangle", description: Text(error))
            } else {
                ProgressView("Opening Loom")
            }
        }
        .navigationTitle("Today")
    }

    private func rows(_ heading: String, _ cards: [AgentCard]) -> some View {
        Section(heading) {
            if cards.isEmpty { Text("No items").foregroundStyle(.secondary) }
            ForEach(cards) { card in AgentRow(card: card, select: model.select) }
        }
    }
}

struct AgentRow: View {
    let card: AgentCard
    let select: (TodayModel.Selection) -> Void

    var body: some View {
        Button { select(.agent(card.id)) } label: {
            HStack {
                Text(card.title)
                Spacer()
                Text(card.id).foregroundStyle(.secondary).monospaced()
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

private struct DecisionCard: View {
    let decision: OwnerAsk
    let disabled: Bool
    let answer: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(decision.what).font(.headline)
            Text(decision.ask)
            if let situation = decision.context.situation { Text(situation).foregroundStyle(.secondary) }
            Text(decision.unblocks).foregroundStyle(.secondary)
            ForEach(Array((decision.context.fields ?? []).enumerated()), id: \.offset) { entry in
                LabeledContent(entry.element.name, value: entry.element.value)
            }
            if let diff = decision.context.diff {
                LabeledContent("Before", value: diff.before)
                LabeledContent("After", value: diff.after)
            }
            if let verify = decision.context.verify { Text(verify).foregroundStyle(.secondary) }
            if decision.options.isEmpty {
                HStack {
                    Button("Approve") { answer("Approve") }.buttonStyle(.borderedProminent)
                    Button("Reject", role: .destructive) { answer("Reject") }
                }
                .disabled(disabled)
            } else {
                ForEach(decision.options.indices, id: \.self) { index in
                    HStack(alignment: .firstTextBaseline) {
                        Button(decision.options[index]) { answer(decision.options[index]) }
                            .disabled(disabled)
                        if decision.context.descriptions.indices.contains(index) {
                            Text(decision.context.descriptions[index]).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .textSelection(.enabled)
        .padding(.vertical, 8)
    }
}
