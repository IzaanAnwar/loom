import AppKit

/// loom's mark as a menu bar glyph: three warp threads woven through three weft threads, drawn as a template so
/// macOS tints it for the menu bar, light or dark.
enum LoomGlyph {
    static let image: NSImage = {
        let side: CGFloat = 16
        let image = NSImage(size: NSSize(width: side, height: side), flipped: true) { _ in
            draw(scale: side / 100)
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = "loom"
        return image
    }()

    /// The mark's own drawing (the app icon's, on a 100-unit square): each thread is cut out a little wider than it
    /// is drawn, so where one crosses over another the one under it shows a gap.
    private static func draw(scale: CGFloat) {
        guard let context = NSGraphicsContext.current else { return }
        let threads: [CGFloat] = [31, 50, 69]
        let warp = threads.map { x in segment(x, 17, x, 83) }
        let weft = threads.map { y in segment(17, y, 83, y) }
        // Where the warp crosses over the weft, as in the icon.
        let over = [segment(31, 21, 31, 41), segment(69, 21, 69, 41), segment(50, 40, 50, 60),
                    segment(31, 59, 31, 79), segment(69, 59, 69, 79)]
        func paint(_ lines: [(CGPoint, CGPoint)], width: CGFloat, round: Bool, clear: Bool) {
            context.compositingOperation = clear ? .clear : .sourceOver
            NSColor.black.setStroke()
            for (from, to) in lines {
                let path = NSBezierPath()
                path.move(to: CGPoint(x: from.x * scale, y: from.y * scale))
                path.line(to: CGPoint(x: to.x * scale, y: to.y * scale))
                path.lineWidth = width * scale
                path.lineCapStyle = round ? .round : .butt
                path.stroke()
            }
        }
        for (lines, round) in [(warp, true), (weft, true), (over, false)] {
            paint(lines, width: 16, round: round, clear: true)
            paint(lines, width: 10, round: round, clear: false)
        }
        context.compositingOperation = .sourceOver
    }

    private static func segment(_ x1: CGFloat, _ y1: CGFloat, _ x2: CGFloat, _ y2: CGFloat) -> (CGPoint, CGPoint) {
        (CGPoint(x: x1, y: y1), CGPoint(x: x2, y: y2))
    }
}
