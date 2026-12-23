import SwiftUI

/// Full throttle's "Decided for you": the agents' routine asks loom answered with their recommended option in the
/// last day, each with what it chose, so the owner reads loom's choices without a terminal.
struct DecidedSection: View {
    let lines: [JSON]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionLabel("Decided for you", count: lines.count)
            ForEach(lines, id: \.["id"].text) { line in
                DecidedLine(line: line)
            }
        }
        .motion(Motion.fold, value: lines.map(\.["id"].text))
    }
}

/// One answered ask: what was asked, then what loom chose and who asked, with its age.
private struct DecidedLine: View {
    let line: JSON

    var body: some View {
        ListRow(inset: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(line["title"].text).foregroundStyle(Ink.label).lineLimit(1)
                Text(line["note"].text).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
            }
            .padding(.vertical, 6)
            Spacer(minLength: 8)
            if let at = line["at"].date {
                Text(age(at)).font(TextStyle.caption).foregroundStyle(Ink.tertiary).monospacedDigit()
            }
        }
        .help("\(line["id"].text): \(line["title"].text)\n\(line["note"].text)")
        .contextMenu { Button("Copy ID") { Pasteboard.copy(line["id"].text) } }
        .accessibilityElement(children: .combine)
    }
}
