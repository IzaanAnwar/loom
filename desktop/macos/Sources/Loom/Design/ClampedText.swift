import SwiftUI

/// Long text folded to its first `lines` lines, the last one fading out, then "Show More". The text is one view, laid
/// out once at its full height (a long one lazily, a screenful at a time); folding only clips it. Opening animates the
/// clip alone, so the reveal never lays the text out again, and a long text's parse has finished long before the click.
struct ClampedText: View {
    let text: String
    var lines: Int = 4
    @State private var isOpen = false
    @State private var fullHeight: CGFloat = 0
    @State private var lineHeight: CGFloat = 0

    init(_ text: String, lines: Int = 4) {
        self.text = text
        self.lines = lines
    }

    private var foldedHeight: CGFloat { lineHeight * CGFloat(lines) }
    /// Folded only when it hides more than two lines: a click to see one more line saves no room.
    private var isLong: Bool { lineHeight > 0 && fullHeight > foldedHeight + 2 * lineHeight }
    private var isFolded: Bool { isLong && !isOpen }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            MarkdownText(text)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { fullHeight = $0 }
                .frame(height: isFolded ? foldedHeight : nil, alignment: .top)
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        if isFolded { LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: lineHeight) }
                    }
                }
                .background {
                    // One line in the font the text is shown in: the fold is a whole number of them.
                    Text(verbatim: "X").lineLimit(1).hidden()
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { lineHeight = $0 }
                }
            if isLong {
                Button(isOpen ? "Show Less" : "Show More") { withMotion(Motion.fold) { isOpen.toggle() } }
                    .buttonStyle(.quietLink)
                    .font(.system(size: 12, weight: .medium))
                    .contentTransition(.identity)
                    .accessibilityHint(isOpen ? "Shows the first lines only" : "Shows the whole text")
            }
        }
    }
}
