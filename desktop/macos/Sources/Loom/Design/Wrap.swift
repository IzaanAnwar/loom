import SwiftUI

/// Children left to right, a new line whenever the next would pass the width. A child wider than the width gets a line
/// of its own, at that width.
struct Wrap: Layout {
    var spacing: CGFloat = 4

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(subviews, within: proposal.width ?? .infinity).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (subview, frame) in zip(subviews, arrange(subviews, within: bounds.width).frames) {
            subview.place(at: frame.origin.applying(.init(translationX: bounds.minX, y: bounds.minY)), proposal: .init(frame.size))
        }
    }

    /// Each child's frame from the top left corner, and the size they cover together.
    private func arrange(_ subviews: Subviews, within width: CGFloat) -> (frames: [CGRect], size: CGSize) {
        var frames: [CGRect] = []
        var pen = CGPoint.zero
        var lineHeight: CGFloat = 0
        var widest: CGFloat = 0
        for subview in subviews {
            var size = subview.sizeThatFits(.unspecified)
            if size.width > width { size = subview.sizeThatFits(.init(width: width, height: nil)) }
            if pen.x > 0, pen.x + size.width > width {
                pen = CGPoint(x: 0, y: pen.y + lineHeight + spacing)
                lineHeight = 0
            }
            frames.append(CGRect(origin: pen, size: size))
            widest = max(widest, pen.x + size.width)
            lineHeight = max(lineHeight, size.height)
            pen.x += size.width + spacing
        }
        return (frames, CGSize(width: widest, height: frames.isEmpty ? 0 : pen.y + lineHeight))
    }
}
