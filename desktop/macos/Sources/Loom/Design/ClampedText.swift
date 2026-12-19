import SwiftUI

/// Long text folded to its first `lines` lines (four unless told), the last one fading out, then "Show More". Folded,
/// only its lead is laid out: the first paragraphs, enough to fill the fold and two lines more, so a long ask costs a
/// click what its first lines cost. Folding clips between two lines, never through one. A text that would hide fewer
/// than two lines shows whole: a click to see a line or two saves no room.
struct ClampedText: View {
    let text: String
    var lines = 4
    @State private var isOpen = false
    @State private var fullHeight: CGFloat = 0
    @State private var lineHeight: CGFloat = 0
    @State private var blocks: [MarkdownBlockFrame] = []
    /// How much of the text the lead holds, in bytes; it doubles while the lead is too short to fill the fold.
    @State private var budget = Self.firstBudget

    private static let fade: CGFloat = 18
    /// More than the fold's six lines of prose at the widest column: most leads are laid out once.
    private static let firstBudget = 1000

    init(_ text: String, lines: Int = 4) {
        self.text = text
        self.lines = lines
    }

    /// What is laid out now: the lead while folded, everything once open.
    private var shown: String { isOpen ? text : Self.lead(of: text, budget: budget) }
    /// The room the fold needs: its lines and the two a fold must hide to be worth a click.
    private var foldRoom: CGFloat { CGFloat(lines + 2) * lineHeight + 1 }
    private var isLong: Bool { lineHeight > 0 && (shown.utf8.count < text.utf8.count || fullHeight > foldRoom) }
    private var isFolded: Bool { isLong && !isOpen }

    /// Where the fold cuts: the blocks that fit in `lines` lines whole, then as many whole lines of the next one as are
    /// left when it is prose. A heading, a code block or a table is never cut through.
    private var foldedHeight: CGFloat {
        var shown = 0
        var cut: CGFloat = 0
        for block in blocks.sorted(by: { $0.frame.minY < $1.frame.minY }) {
            let count = max(1, Int((block.frame.height / lineHeight).rounded()))
            if shown + count <= lines {
                shown += count
                cut = block.frame.maxY
                continue
            }
            if block.isProse, shown < lines {
                cut = block.frame.minY + CGFloat(lines - shown) * block.frame.height / CGFloat(count)
            }
            break
        }
        return cut > 0 ? cut : CGFloat(lines) * lineHeight
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            MarkdownText(shown)
                .environment(\.reportsBlockFrames, true)
                .fixedSize(horizontal: false, vertical: true)
                .coordinateSpace(.named(MarkdownBlockFrames.space))
                .onPreferenceChange(MarkdownBlockFrames.self) { blocks = $0 }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                    fullHeight = height
                    // A lead of short lines can fall short of the fold; it takes more of the text until it fills it.
                    if !isOpen, lineHeight > 0, height < foldRoom, shown.utf8.count < text.utf8.count { budget *= 2 }
                }
                .frame(height: isFolded ? foldedHeight : nil, alignment: .top)
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        if isFolded { LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: Self.fade) }
                    }
                }
                .background {
                    // One line in the font the text is shown in: the fold counts in them.
                    Text(verbatim: "X").lineLimit(1).hidden()
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { lineHeight = $0 }
                }
            if isLong {
                Button(isOpen ? "Show Less" : "Show More") { withMotion(isOpen ? Motion.shut : Motion.fold) { isOpen.toggle() } }
                    .buttonStyle(.quietLink)
                    .font(TextStyle.callout.weight(.medium))
                    .contentTransition(.identity)
                    .accessibilityHint(isOpen ? "Shows the first lines only" : "Shows the whole text")
            }
        }
    }
}

/// Where one block of a `MarkdownText` sits, and whether it is prose a fold may cut between its lines.
nonisolated struct MarkdownBlockFrame: Equatable, Sendable {
    let frame: CGRect
    let isProse: Bool
}

/// The blocks of a `MarkdownText` that reports them, in the coordinate space named `space`.
nonisolated enum MarkdownBlockFrames: PreferenceKey {
    static let space = "MarkdownBlockFrames"
    static let defaultValue: [MarkdownBlockFrame] = []
    static func reduce(value: inout [MarkdownBlockFrame], nextValue: () -> [MarkdownBlockFrame]) { value += nextValue() }
}

extension EnvironmentValues {
    /// Set by a view that folds markdown: only then does each block measure where it sits.
    @Entry var reportsBlockFrames = false
}

extension View {
    /// Reports where this block sits to a folding view above it.
    func reportsBlockFrame(isProse: Bool) -> some View {
        background {
            GeometryReader { proxy in
                Color.clear.preference(key: MarkdownBlockFrames.self,
                                       value: [MarkdownBlockFrame(frame: proxy.frame(in: .named(MarkdownBlockFrames.space)), isProse: isProse)])
            }
        }
    }
}

extension ClampedText {
    /// The start of `text` past `budget` bytes, cut where a paragraph ends and never inside a fenced
    /// code block, so the lead parses to the same first blocks as the whole. Short text is all lead.
    nonisolated static func lead(of text: String, budget: Int) -> String {
        guard text.utf8.count > budget else { return text }
        var inFence = false
        var consumed = 0
        var start = text.startIndex
        while start < text.endIndex {
            let end = text[start...].firstIndex(of: "\n") ?? text.endIndex
            let line = text[start..<end]
            if line.trimmingCharacters(in: .whitespaces).hasPrefix("```") { inFence.toggle() }
            if !inFence, consumed >= budget, line.allSatisfy(\.isWhitespace) { return String(text[..<start]) }
            consumed += line.utf8.count + 1
            start = end < text.endIndex ? text.index(after: end) : text.endIndex
        }
        return text
    }
}
