import SwiftUI

/// Full throttle's "Decided for you": the agents' routine asks loom answered with their recommended option in the
/// last day, each with what it chose, so the owner reads loom's choices without a terminal.
struct DecidedSection: View {
    let lines: [JSON]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionLabel("Decided for you", count: lines.count)
            ForEach(lines, id: \.["id"].text) { line in
                DigestLine(line: line)
            }
        }
        .motion(Motion.fold, value: lines.map(\.["id"].text))
    }
}
