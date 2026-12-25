import SwiftUI

/// An item's approved plan, read live: each phase with its checkpoints proven, how far the forecast moved, and the
/// management report to read or copy. An item with parts but no approved plan shows nothing.
struct ItemPlan: View {
    let model: TodayModel
    let item: String
    @State private var data: PageData
    @State private var report: String?
    @State private var reading = false

    init(model: TodayModel, item: String) {
        self.model = model
        self.item = item
        _data = State(initialValue: PageData(PageRead.livePlan(item), answered: model))
    }

    var body: some View {
        Group {
            if let plan = data.value, !plan.isNull {
                VStack(alignment: .leading, spacing: 0) {
                    HStack(alignment: .firstTextBaseline) {
                        SectionLabel("Plan", top: 14)
                        ActionButton("Management Report", help: "The plan’s status for people outside loom, in Markdown") {
                            await readReport()
                        }
                        .buttonStyle(.aside)
                        .padding(.trailing, 10)
                    }
                    let summary = PlanSummary(plan)
                    Text(summary.headline).font(TextStyle.callout).foregroundStyle(Ink.secondary)
                        .padding(.horizontal, 10).padding(.bottom, 6)
                    ForEach(summary.phases, id: \.title) { phase in
                        ReportRow(title: phase.title, detail: phase.exit) {
                            Text(phase.progress).monospacedDigit()
                            if phase.isDone { FactMark(symbol: "checkmark", isFailure: false, isPass: true) }
                        }
                    }
                }
                .padding(.horizontal, -10)
                .padding(.bottom, 4)
                .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1).padding(.horizontal, 10) }
            }
        }
        .keepsFresh(data, model, every: 30, key: item)
        .sheet(isPresented: Binding(get: { report != nil }, set: { if !$0 { report = nil } })) {
            PlanReportSheet(markdown: report ?? "") { report = nil }
        }
    }

    private func readReport() async {
        let read = PageRead.planReport(item)
        guard let answer = await data.fetch(model, read.operation, read.args) else { return }
        report = answer["markdown"].string ?? ""
    }
}

/// A live plan in the words the panel shows: one headline, then each phase with its checkpoints proven of all.
nonisolated struct PlanSummary {
    nonisolated struct Phase {
        let title: String
        let exit: String
        let progress: String
        let isDone: Bool
    }

    let headline: String
    let phases: [Phase]

    init(_ plan: JSON) {
        let items = plan["items"].array
        let shipped = items.filter { ["in_prod", "qa_verified"].contains($0["stage"].string ?? "") }.count
        var words = "\(shipped) of \(plural(items.count, "item")) shipped or verified"
        if let slip = plan["slip"].double, abs(slip) >= 0.5 {
            let days = Int(abs(slip).rounded())
            words += slip > 0 ? ", \(plural(days, "working day")) later than approved" : ", \(plural(days, "working day")) ahead"
        }
        headline = words
        phases = plan["phases"].array.map { phase in
            let checks = phase["checkpoints"].array
            let proven = checks.filter { $0[1].bool }.count
            return Phase(title: phase["title"].text, exit: phase["exit"].text,
                         progress: "\(proven) of \(checks.count)", isDone: !checks.isEmpty && proven == checks.count)
        }
    }
}

/// The management report, as loom wrote it, with a copy button for an email or a ticket.
private struct PlanReportSheet: View {
    let markdown: String
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Management report").font(TextStyle.title).foregroundStyle(Ink.label)
                Spacer()
                CopyButton(help: "Copy the report as Markdown") { markdown }
            }
            ScrollView { MarkdownText(markdown).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                .frame(minHeight: 240, maxHeight: 460)
            HStack {
                Spacer()
                Button("Done", action: close).buttonStyle(.primary).keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: Metrics.sheet + 120)
        .onExitCommand(perform: close)
    }
}
