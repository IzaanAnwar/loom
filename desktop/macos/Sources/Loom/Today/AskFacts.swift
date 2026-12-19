import AppKit
import SwiftUI

/// The facts behind an ask, in one quiet box: a merge line's CI, review and reason, the asker's fields with copy buttons,
/// a before and after, and how it will be checked.
struct AskFacts: View {
    let card: JSON

    /// The PR on a merge line ("Ready to merge", or the owner's look before it merges).
    private var merge: JSON { card["merge"] }
    private var fields: [JSON] { card["fields"].array }

    var body: some View {
        let hasMerge = !merge.isNull
        let hasDiff = !card["diff"].isNull
        if hasMerge || !fields.isEmpty || hasDiff || card["verify"].string != nil {
            VStack(alignment: .leading, spacing: 6) {
                if hasMerge { mergeFacts }
                ForEach(Array(fields.enumerated()), id: \.offset) { _, field in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(field["name"].text).foregroundStyle(Ink.tertiary).frame(minWidth: 72, alignment: .leading)
                        Text(field["value"].text).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        CopyButton(help: "Copy \(field["name"].text)") { field["value"].text }
                    }
                }
                if hasDiff {
                    fact("minus.circle", "Before: \(card["diff"]["before"].text)")
                    fact("plus.circle", "After: \(card["diff"]["after"].text)")
                }
                if let verify = card["verify"].string { fact("checklist", "Checked by: \(verify)") }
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
        for line in merge["summary"].array.compactMap(\.string).map(\.trimmed) where !line.isEmpty {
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
    private var mergeFacts: some View {
        let ci = merge["ci"].string ?? "unknown"
        let ciOK = ci == "green" || ci == "success" || ci == "passed"
        let ciBad = ci == "red" || ci == "failure" || ci == "failed"
        HStack(spacing: 6) {
            fact(ciOK ? "checkmark" : ciBad ? "xmark" : "clock", isFailure: ciBad, isPass: ciOK,
                 ciOK ? "CI passed" : ciBad ? "CI failed" : "CI \(ci == "unknown" ? "not reported" : ci.words)")
            if let url = merge["pr_url"].string.flatMap(URL.init(string:)) {
                Link(merge["pr_label"].string ?? "the PR", destination: url).font(TextStyle.callout)
            }
        }
        fact(merge["review_ok"].bool ? "checkmark" : "circle.dashed", isPass: merge["review_ok"].bool,
             "Review: \(merge["review"].text)" + ((merge["rounds"].int ?? 0) > 0 ? " · \(plural(merge["rounds"].int ?? 0, "round"))" : ""))
        // A ready line's reason only repeats its checks; a look line's says what "looks good" lets happen.
        if merge["line"].string == "look", let reason = merge["reason"].string?.nilIfEmpty { fact("info.circle", reason) }
        if let warning = merge["base_warning"].string?.nilIfEmpty { fact("exclamationmark.triangle", isFailure: true, warning) }
        if let files = merge["files_changed"].int {
            fact("doc.text", plural(files, "file") + " changed")
        }
        if merge["look"].bool { Screenshots(paths: merge["screenshots"].array.compactMap(\.string)) }
        ForEach(Array(summary.enumerated()), id: \.offset) { _, part in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if part.bullet { Text("•").foregroundStyle(Ink.tertiary).frame(width: 14) }
                Text(part.text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.top, 2)
        }
    }

    private func fact(_ symbol: String, isFailure: Bool = false, isPass: Bool = false, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            FactMark(symbol: symbol, isFailure: isFailure, isPass: isPass)
            Text(text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// What a look line asks the owner to look at: each screenshot as a thumbnail that opens in full, or, with none, the
/// line that says to ask for them before it merges.
struct Screenshots: View {
    let paths: [String]

    /// The line shown when a look line has nothing to look at.
    static let missing = "No screenshots on the item yet. Ask for them with Explain more before it merges."

    var body: some View {
        if paths.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                FactMark(symbol: "exclamationmark.triangle", isFailure: false)
                Text(Self.missing).foregroundStyle(Ink.ask).fixedSize(horizontal: false, vertical: true)
            }
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(paths, id: \.self) { path in
                        if let url = Self.url(path) { Link(destination: url) { thumbnail(path) }.help(path) }
                    }
                }
            }
        }
    }

    static func url(_ path: String) -> URL? {
        path.hasPrefix("/") ? URL(fileURLWithPath: path) : URL(string: path)
    }

    @ViewBuilder
    private func thumbnail(_ path: String) -> some View {
        let shape = RoundedRectangle(cornerRadius: Radius.row, style: .continuous)
        Group {
            if path.hasPrefix("/"), let image = NSImage(contentsOfFile: path) {
                Image(nsImage: image).resizable().scaledToFill()
            } else {
                Image(systemName: "photo").foregroundStyle(Ink.tertiary)
            }
        }
        .frame(width: 144, height: 90)
        .background(shape.fill(Ink.fill))
        .clipShape(shape)
        .overlay(shape.strokeBorder(Ink.line))
    }
}
