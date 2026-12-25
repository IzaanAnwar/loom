import SwiftUI

/// Long text folded to its first `lines` lines (four unless told), the last one fading out, then "Show More". Folded,
/// only its lead is laid out: the first paragraphs, enough to fill the fold and two lines more, so a long ask costs a
/// click what its first lines cost. Folding clips between two lines, never through one. A text that would hide fewer
/// than two lines shows whole: a click to see a line or two saves no room.
struct ClampedText: View {
    let text: String
    var lines = 4
    @State private var isOpen = false
    /// Whether the whole text is laid out: from Show More until Show Less has finished closing, so the fold never
    /// shrinks over empty room.
    @State private var showsWhole = false
    /// Counts each Show Less, so only the newest close, once its animation ends, swaps the whole text for the lead.
    @State private var closes = 0
    @State private var fullHeight: CGFloat = 0
    @State private var lineHeight: CGFloat = 0
    @State private var blocks: [MarkdownBlockFrame] = []
    /// How much of the text the lead holds, in bytes; it grows while the lead is too short to fill the fold.
    @State private var budget = Self.firstBudget
    @State private var lead = Lead()

    private static let fade: CGFloat = 18
    /// More than the fold's six lines of prose at the widest column: most leads are laid out once.
    private static let firstBudget = 1000

    init(_ text: String, lines: Int = 4) {
        self.text = text
        self.lines = lines
    }

    /// Where the lead ends while folded; nil once open, or when the lead is the whole text.
    private var leadEnd: String.Index? { showsWhole ? nil : lead.end(of: text, past: budget) }
    /// The room the fold needs: its lines and the two a fold must hide to be worth a click.
    private var foldRoom: CGFloat { CGFloat(lines + 2) * lineHeight + 1 }

    /// The next budget for a lead that ends at `end` and falls short of the fold: past that end, so the next lead holds
    /// at least one more block, and at least double, so a long text takes few steps.
    nonisolated static func nextBudget(after end: String.Index, in text: String, budget: Int) -> Int {
        max(budget * 2, text.utf8.distance(from: text.utf8.startIndex, to: end) + 1)
    }

    /// Where the fold cuts: the blocks that fit in `lines` lines whole, then as many whole lines of the next one as are
    /// left when it is prose. A heading, a code block or a table is never cut through.
    private var foldedHeight: CGFloat {
        guard lineHeight > 0 else { return 0 }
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

    /// A lead of short lines can fall short of the fold: it takes more of the text, always past its own end, until it
    /// fills the fold or is the whole text. Run from both measurements, since either can come last.
    private func growLeadIfShort() {
        guard lineHeight > 0, fullHeight < foldRoom, let end = leadEnd else { return }
        budget = Self.nextBudget(after: end, in: text, budget: budget)
    }

    private func open() {
        showsWhole = true
        withMotion(Motion.fold) { isOpen = true }
    }

    private func close() {
        closes += 1
        let close = closes
        withAnimation(Motion.of(Motion.shut)) { isOpen = false } completion: { if !isOpen, closes == close { showsWhole = false } }
    }

    var body: some View {
        let end = leadEnd
        let shown = end.map { String(text[..<$0]) } ?? text
        let isLong = lineHeight > 0 && (end != nil || fullHeight > foldRoom)
        let isFolded = isLong && !isOpen
        VStack(alignment: .leading, spacing: 6) {
            MarkdownText(shown)
                .environment(\.reportsBlockFrames, true)
                .fixedSize(horizontal: false, vertical: true)
                .coordinateSpace(.named(MarkdownBlockFrames.space))
                .onPreferenceChange(MarkdownBlockFrames.self) { blocks = $0 }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                    fullHeight = height
                    growLeadIfShort()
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
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                            lineHeight = height
                            growLeadIfShort()
                        }
                }
                // A long text is parsed whole while it is folded, so Show More lays it out in its own frame.
                .task(id: text) {
                    guard text.utf8.count > MarkdownText.parsedAtOnce, !Markdown.isParsed(text) else { return }
                    _ = await MarkdownText.parsedApart(text)
                }
            if isLong {
                Button { isOpen ? close() : open() } label: {
                    HStack(spacing: 4) {
                        Text(isOpen ? "Show Less" : "Show More")
                        Image(systemName: isOpen ? "chevron.up" : "chevron.down").font(Glyph.popUp)
                    }
                }
                    .buttonStyle(.quietLink)
                    .contentTransition(.identity)
                    .accessibilityHint(isOpen ? "Shows the first lines only" : "Shows the whole text")
            }
        }
    }
}

/// Where a text's lead ends, found once per text and budget: a text with no cut is read to its end to learn that, and a
/// view's body runs on every redraw.
private final class Lead {
    private var found: (text: String, budget: Int, end: String.Index?)?

    func end(of text: String, past budget: Int) -> String.Index? {
        if let found, found.budget == budget, found.text == text { return found.end }
        let end = Markdown.leadEnd(of: text, past: budget)
        found = (text, budget, end)
        return end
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
