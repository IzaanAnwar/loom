import SwiftUI

/// The facts behind an ask, in one quiet box: a gate's CI, review and reason, the asker's fields with copy buttons,
/// a before and after, and how it will be checked.
struct AskFacts: View {
    let card: JSON

    private var gate: JSON { card["gate"] }
    private var fields: [JSON] { card["fields"].array }

    var body: some View {
        let hasGate = !gate.isNull
        let hasDiff = !card["diff"].isNull
        if hasGate || !fields.isEmpty || hasDiff || card["verify"].string != nil {
            VStack(alignment: .leading, spacing: 6) {
                if hasGate { gateFacts }
                ForEach(Array(fields.enumerated()), id: \.offset) { _, field in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(field["name"].text).foregroundStyle(Ink.tertiary).frame(minWidth: 72, alignment: .leading)
                        Text(field["value"].text).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        CopyButton(help: "Copy \(field["name"].text)") { field["value"].text }
                    }
                }
                if hasDiff {
                    fact("minus.circle", tone: Ink.tertiary, "Before: \(card["diff"]["before"].text)")
                    fact("plus.circle", tone: Ink.tertiary, "After: \(card["diff"]["after"].text)")
                }
                if let verify = card["verify"].string { fact("checklist", tone: Ink.tertiary, "Checked by: \(verify)") }
            }
            .font(TextStyle.callout)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1) }
            .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
        }
    }

    /// The summary as written: soft-wrapped lines joined into sentences; a bullet only where the text has one.
    private var summary: [(bullet: Bool, text: String)] {
        var out: [(bullet: Bool, text: String)] = []
        for line in gate["summary"].array.compactMap(\.string).map(\.trimmed) where !line.isEmpty {
            if line.hasPrefix("- ") || line.hasPrefix("• ") {
                out.append((true, String(line.dropFirst(2))))
            } else if let last = out.last, !last.bullet || !last.text.hasSuffix(".") {
                out[out.count - 1].text += " " + line
            } else {
                out.append((false, line))
            }
        }
        return out
    }

    @ViewBuilder
    private var gateFacts: some View {
        let ci = gate["ci"].string ?? "unknown"
        let ciOK = ci == "green" || ci == "success" || ci == "passed"
        let ciBad = ci == "red" || ci == "failure" || ci == "failed"
        HStack(spacing: 6) {
            fact(ciOK ? "checkmark.circle.fill" : ciBad ? "xmark.circle.fill" : "clock",
                 tone: ciOK ? Ink.ok : ciBad ? Ink.bad : Ink.tertiary,
                 ciOK ? "CI passed" : ciBad ? "CI failed" : "CI \(ci == "unknown" ? "not reported" : ci.words)")
            if let url = gate["pr_url"].string.flatMap(URL.init(string:)) {
                Link(gate["pr_label"].string ?? "the PR", destination: url).font(TextStyle.callout)
            }
        }
        fact(gate["review_ok"].bool ? "checkmark.circle.fill" : "circle.dashed",
             tone: gate["review_ok"].bool ? Ink.ok : Ink.tertiary,
             "Review: \(gate["review"].text)" + ((gate["rounds"].int ?? 0) > 0 ? " · \(plural(gate["rounds"].int ?? 0, "round"))" : ""))
        if let reason = gate["reason"].string?.nilIfEmpty { fact("info.circle", tone: Ink.tertiary, reason) }
        if let files = gate["files_changed"].int {
            fact("doc.text", tone: Ink.tertiary, plural(files, "file") + " changed" + (gate["domain"].string.map { " · \($0)" } ?? ""))
        }
        ForEach(Array(summary.enumerated()), id: \.offset) { _, part in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if part.bullet { Text("•").foregroundStyle(Ink.tertiary).frame(width: 14) }
                Text(part.text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.top, 2)
        }
    }

    private func fact(_ symbol: String, tone: Color, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol).font(.system(size: 11, weight: .semibold)).foregroundStyle(tone).frame(width: 14)
            Text(text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }
}
