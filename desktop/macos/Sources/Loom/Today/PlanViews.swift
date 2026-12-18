import SwiftUI

/// A plan on its card, in one line: how many items and how long, and how many notes; the plan itself opens in the
/// item panel.
struct PlanLine: View {
    let model: TodayModel
    let ask: Ask
    let plan: AskPlan

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let by = plan.relayedBy {
                Text("\(by) told loom you said yes. The items are created once you approve here.")
                    .foregroundStyle(Ink.ask).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 10) {
                Text([plural(plan.items.count, "item"), plan.forecast.nilIfEmpty].compactMap { $0 }.joined(separator: ", "))
                    .foregroundStyle(Ink.label)
                if !plan.notes.isEmpty {
                    Text(plural(plan.notes.count, "note") + " on this plan").foregroundStyle(Ink.tertiary)
                }
                Spacer(minLength: 8)
                Button("Open the Plan") { model.showPlan(ask.id) }
                    .buttonStyle(.quietLink)
                    .help("Shows every item, what it comes after, and the notes, beside the page")
            }
        }
    }
}

/// The whole plan, in the item panel: each item with what it comes after, the forecast, and the notes to read before
/// saying yes.
struct PlanPanel: View {
    let model: TodayModel
    let ask: Ask

    var body: some View {
        if let plan = ask.plan {
            VStack(alignment: .leading, spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        Text(ask.short).font(.system(size: 17, weight: .semibold)).tracking(-0.17).foregroundStyle(Ink.label)
                            .fixedSize(horizontal: false, vertical: true)
                        Text([plural(plan.items.count, "item"), plan.forecast.nilIfEmpty].compactMap { $0 }.joined(separator: ", "))
                            .foregroundStyle(Ink.secondary)
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(plan.items.enumerated()), id: \.offset) { index, item in
                                if index > 0 { Rectangle().fill(Ink.line).frame(height: 1) }
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(item.title).foregroundStyle(Ink.label)
                                    Text(item.facts).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                                }
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.vertical, 8)
                            }
                        }
                        if !plan.notes.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                SectionLabel(plural(plan.notes.count, "note"), top: 4).padding(.horizontal, -10).padding(.bottom, -6)
                                ForEach(plan.notes, id: \.self) { note in
                                    Text(note).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                    }
                    .font(TextStyle.body)
                    .textSelection(.enabled)
                    .padding(.bottom, 30)
                }
                .pinnedHeader {
                    HStack {
                        Text("Plan").foregroundStyle(Ink.tertiary)
                        Spacer()
                        IconButton("xmark", help: "Close (Esc)") { model.select(nil) }.padding(.trailing, -8)
                    }
                    .background(Ink.window)
                }
            }
            .padding(.horizontal, 20)
            .onExitCommand { model.select(nil) }
        } else {
            EmptyState(symbol: "checkmark.circle", title: "This plan is answered", detail: "It is no longer waiting on you.")
        }
    }
}
