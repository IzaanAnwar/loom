import AppKit
import SwiftUI

/// A thin ring turning once a second. Core Animation turns it in the window server, so a working agent costs the app no
/// processor time per frame. Under Reduce Motion it turns at half the speed.
struct Spinner: NSViewRepresentable {
    var size: CGFloat = 12
    var color: Color = Ink.tertiary

    func makeNSView(context: Context) -> SpinnerView { SpinnerView() }

    func updateNSView(_ view: SpinnerView, context: Context) {
        view.update(size: size, color: NSColor(color), slow: context.environment.accessibilityReduceMotion)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: SpinnerView, context: Context) -> CGSize? {
        CGSize(width: size, height: size)
    }
}

final class SpinnerView: NSView {
    private let ring = CAShapeLayer()
    private var color = NSColor.secondaryLabelColor
    private var slow = false

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        ring.fillColor = nil
        ring.lineWidth = 1.6
        ring.lineCap = .round
        ring.strokeEnd = 0.75
        layer?.addSublayer(ring)
    }

    required init?(coder: NSCoder) { nil }

    override var isFlipped: Bool { true }

    func update(size: CGFloat, color: NSColor, slow: Bool) {
        self.color = color
        if self.slow != slow {
            self.slow = slow
            ring.removeAnimation(forKey: "turn")
        }
        needsLayout = true
        updateColor()
    }

    override func layout() {
        super.layout()
        let inset: CGFloat = 1
        ring.frame = bounds
        ring.path = CGPath(ellipseIn: bounds.insetBy(dx: inset, dy: inset), transform: nil)
        if ring.animation(forKey: "turn") == nil {
            let turn = CABasicAnimation(keyPath: "transform.rotation.z")
            turn.fromValue = 0
            turn.toValue = -2 * Double.pi
            turn.duration = slow ? 2 : 1
            turn.repeatCount = .infinity
            turn.isRemovedOnCompletion = false
            ring.add(turn, forKey: "turn")
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateColor()
    }

    private func updateColor() {
        effectiveAppearance.performAsCurrentDrawingAppearance { ring.strokeColor = color.cgColor }
    }
}
