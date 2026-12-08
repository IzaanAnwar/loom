import SwiftUI

struct TodayView: View {
    let model: TodayModel

    var body: some View {
        Group {
            if let board = model.snapshot {
                ScrollView {
                    VStack(alignment: .leading, spacing: 22) {
                        NeedsYou(board: board, model: model)
                        rows("Today’s items", board.today)
                        rows("In progress", board.inProgress)
                        rows("Done today", board.doneToday)
                        ForEach(board.warnings, id: \.self) { warning in
                            Label(warning, systemImage: "exclamationmark.circle").foregroundStyle(.orange)
                        }
                    }
                    .padding(20)
                    .frame(maxWidth: .infinity, alignment: .leading)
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
        VStack(alignment: .leading, spacing: 2) {
            SectionHeading(title: heading, count: cards.count)
            if cards.isEmpty { Text("No items").foregroundStyle(.secondary).padding(.horizontal, 8) }
            ForEach(cards) { card in AgentRow(card: card, model: model) }
        }
    }
}

/// What waits on the owner, first and in full: decisions (gates before the rest), asks, reviews and blocked items.
private struct NeedsYou: View {
    let board: TodaySnapshot
    let model: TodayModel

    private var decisions: [OwnerAsk] {
        board.decisions.filter { $0.gateFor != nil } + board.decisions.filter { $0.gateFor == nil }
    }

    private var count: Int {
        board.decisions.count + board.asks.count + board.reviews.count + board.blocked.count
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            SectionHeading(title: "Needs you", count: count)
            if !board.owner {
                Label("Your decisions are hidden: Loom was opened from an agent session.", systemImage: "lock")
                    .foregroundStyle(.secondary)
            } else if count == 0 {
                Text("Nothing needs you.").foregroundStyle(.secondary)
            }
            ForEach(decisions) { decision in
                DecisionCard(decision: decision, disabled: model.isActing) { answer in
                    Task { await model.answer(decision.id, answer) }
                }
            }
            ForEach(board.asks) { message in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(message.fromName ?? message.id).font(.headline)
                        Spacer()
                        Since(text: message.at)
                    }
                    Text(message.text).fixedSize(horizontal: false, vertical: true)
                }
                .textSelection(.enabled)
                .card()
            }
            ForEach(board.reviews) { review in
                Link(destination: review.url) {
                    Label(review.title ?? review.url.absoluteString, systemImage: "arrow.up.right.square")
                }
                .card()
            }
            ForEach(board.blocked) { item in AgentRow(card: item, model: model) }
        }
    }
}

struct SectionHeading: View {
    let title: String
    let count: Int

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(title).font(.title3.weight(.semibold))
            if count > 0 { Text("\(count)").foregroundStyle(.secondary).monospacedDigit() }
        }
        .padding(.bottom, 4)
    }
}

/// One item, compactly: title, stage (from facts), PR with its CI, who is on it, and its id.
struct AgentRow: View {
    let card: AgentCard
    let model: TodayModel

    private var selected: Bool { model.selection == .agent(card.id) }

    var body: some View {
        Button { model.select(.agent(card.id)) } label: {
            HStack(spacing: 10) {
                Text(card.title).lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 8)
                Text(card.stage.words).foregroundStyle(.secondary)
                if let pr = card.pr {
                    Label("#\(pr.number)", systemImage: pr.symbol)
                        .foregroundStyle(pr.tint)
                        .help("PR #\(pr.number): \(pr.state), CI \(pr.ci)")
                }
                if let on = card.on {
                    Label(on, systemImage: "person").lineLimit(1).foregroundStyle(.secondary)
                }
                Text(card.id).foregroundStyle(.secondary).monospaced()
            }
            .font(.callout)
            .padding(.vertical, 5)
            .padding(.horizontal, 8)
            .background(selected ? Color.accentColor.opacity(0.18) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

extension AgentCard.PullRequest {
    var symbol: String {
        if state == "merged" { return "arrow.triangle.merge" }
        switch ci {
        case "success": return "checkmark.circle"
        case "failure": return "xmark.circle"
        case "pending": return "clock"
        default: return "circle.dashed"
        }
    }

    var tint: Color {
        if state == "merged" { return .purple }
        switch ci {
        case "success": return .green
        case "failure": return .red
        case "pending": return .orange
        default: return .secondary
        }
    }
}

private struct Since: View {
    let text: String

    var body: some View {
        if let date = text.loomDate {
            Text(date, format: .relative(presentation: .named)).font(.caption).foregroundStyle(.secondary)
        }
    }
}

private struct DecisionCard: View {
    let decision: OwnerAsk
    let disabled: Bool
    let answer: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline) {
                if let gate = decision.gateFor {
                    Text("\(gate.capitalized) gate")
                        .font(.caption.weight(.semibold))
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color.orange.opacity(0.18), in: Capsule())
                }
                Text(decision.what).font(.headline)
                Spacer()
                Since(text: decision.openedAt)
            }
            Text(decision.ask)
            if let situation = decision.context.situation { Text(situation).foregroundStyle(.secondary) }
            Text(decision.unblocks).foregroundStyle(.secondary)
            if let work = decision.work {
                Label("\(work.title) · \(work.id)", systemImage: "cpu").foregroundStyle(.secondary)
            }
            if let session = decision.sessionName {
                Label("Asked by \(session)", systemImage: "person").foregroundStyle(.secondary)
            }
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
                        if index == 0 {
                            Button(decision.options[index]) { answer(decision.options[index]) }
                                .buttonStyle(.borderedProminent)
                        } else {
                            Button(decision.options[index]) { answer(decision.options[index]) }
                        }
                        if decision.context.descriptions.indices.contains(index) {
                            Text(decision.context.descriptions[index]).foregroundStyle(.secondary)
                        }
                    }
                    .disabled(disabled)
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .textSelection(.enabled)
        .card()
    }
}

extension View {
    /// A quiet panel for one thing that needs the owner, in light and dark mode.
    func card() -> some View {
        padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
    }
}
