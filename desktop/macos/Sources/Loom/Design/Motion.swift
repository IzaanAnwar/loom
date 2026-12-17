import SwiftUI

/// The app's timings. Every move is a spring without bounce, so a second change retargets it from where it is; with
/// Reduce Motion each one becomes a short fade (see `View.motion`).
enum Motion {
    /// A press lands within a frame or two of the mouse going down.
    static let press = Animation.easeOut(duration: 0.06)
    /// Letting go springs back.
    static let release = Animation.spring(duration: 0.2, bounce: 0)
    static let hover = Animation.easeOut(duration: 0.12)
    /// An ask opening, a group folding.
    static let fold = Animation.spring(duration: 0.26, bounce: 0)
    /// The item panel and the sidebar sliding in and out.
    static let panel = Animation.spring(duration: 0.3, bounce: 0)
    static let sidebar = Animation.spring(duration: 0.28, bounce: 0)
    /// A new page, tab or filter result rising into place.
    static let page = Animation.spring(duration: 0.2, bounce: 0)
    /// The List and Board thumb.
    static let thumb = Animation.spring(duration: 0.22, bounce: 0)
    /// Content swapping in place (the panel's next item).
    static let swap = Animation.easeOut(duration: 0.18)
    /// What leaves: quicker than what arrives.
    static let leave = Animation.easeOut(duration: 0.12)
    /// The fade every move becomes under Reduce Motion.
    static let fade = Animation.easeOut(duration: 0.15)

    /// The animation to run for `animation`, or its fade under Reduce Motion.
    static func of(_ animation: Animation) -> Animation {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? fade : animation
    }
}

/// Runs a state change with `animation`, or with a short fade under Reduce Motion.
@MainActor func withMotion<Result>(_ animation: Animation, _ body: () throws -> Result) rethrows -> Result {
    try withAnimation(Motion.of(animation), body)
}

extension AnyTransition {
    /// A new page or result list: it rises 5 pt as it fades in while the old one fades out quicker, so the window is
    /// never blank between them. Reduce Motion: a cross-fade.
    static var pageEnter: AnyTransition {
        .asymmetric(insertion: NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
                        ? .opacity : .opacity.combined(with: .offset(y: 5)),
                    removal: .opacity.animation(Motion.leave))
    }
}

extension View {
    /// An implicit animation on `value`, or a fade under Reduce Motion.
    func motion<V: Equatable>(_ animation: Animation, value: V) -> some View {
        modifier(ReducibleAnimation(animation: animation, value: value))
    }
}

private struct ReducibleAnimation<V: Equatable>: ViewModifier {
    let animation: Animation
    let value: V
    @Environment(\.accessibilityReduceMotion) private var reduce

    func body(content: Content) -> some View {
        content.animation(reduce ? Motion.fade : animation, value: value)
    }
}
