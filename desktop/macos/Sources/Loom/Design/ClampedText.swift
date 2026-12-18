import SwiftUI

/// Long text folded to its first paragraph, at most `lines` lines tall with the last line fading out, then "Show
/// More". Opening it runs in two steps: the next stretch unfolds with motion, then the rest of a very long text is laid
/// out without any, so a 15,000-character ask costs no more than a short one and the motion never waits for it.
struct ClampedText: View {
    let text: String
    var lines: Int = 4
    private enum Depth { case folded, opening, all }
    @State private var depth = Depth.folded
    @State private var truncated = false
    @State private var unfolding: Task<Void, Never>?

    init(_ text: String, lines: Int = 4) {
        self.text = text
        self.lines = lines
    }

    private var paragraphs: [String] { text.components(separatedBy: "\n\n").map(\.trimmed).filter { !$0.isEmpty } }
    private var first: String { paragraphs.first ?? text }
    /// Enough of the text to fill a screen, cut at a line's end.
    private var opening: String {
        guard text.count > 900 else { return text }
        let cut = text.prefix(900)
        return String(cut.range(of: "\n", options: .backwards).map { cut[..<$0.lowerBound] } ?? cut)
    }
    private var isLong: Bool { paragraphs.count > 1 || truncated }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            // The text has its own clip: what opens is revealed by the growing frame, and the link stays under it.
            VStack(alignment: .leading, spacing: 0) { shownText }
                .clipped()
            if isLong {
                Button(depth == .folded ? "Show More" : "Show Less", action: toggle)
                    .buttonStyle(.quietLink)
                    .font(.system(size: 12, weight: .medium))
                    .contentTransition(.identity)
                    .accessibilityHint(depth == .folded ? "Shows the whole text" : "Shows the first lines only")
            }
        }
    }

    @ViewBuilder
    private var shownText: some View {
        switch depth {
        case .folded:
            Text(Self.inline(first))
                .lineLimit(lines)
                .fixedSize(horizontal: false, vertical: true)
                .background {
                    // The paragraph unclamped, measured against the clamped one: is anything hidden?
                    Text(Self.inline(first)).fixedSize(horizontal: false, vertical: true).hidden()
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { full in truncated = full > lineHeight * CGFloat(lines) + 2 }
                }
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        if isLong { LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: 18) }
                    }
                }
                .textSelection(.enabled)
        case .opening: MarkdownText(opening).transition(.reducible(.opacity))
        case .all: MarkdownText(text)
        }
    }

    private var lineHeight: CGFloat { 16 }

    private func toggle() {
        unfolding?.cancel()
        guard depth == .folded else {
            withMotion(Motion.fold) { depth = .folded }
            return
        }
        withMotion(Motion.fold) { depth = .opening }
        guard opening.count < text.count else { return }
        unfolding = Task {
            try? await Task.sleep(for: .milliseconds(320))
            guard !Task.isCancelled else { return }
            depth = .all
        }
    }

    /// A paragraph's inline markdown (bold, code, links) as styled text.
    static func inline(_ text: String) -> AttributedString {
        (try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text)
    }
}
