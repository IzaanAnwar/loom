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
    /// A new page or result list: the old one leaves at once, so two pages are never readable together, and the new
    /// one rises 5 pt as it comes up from 40% to full, so the window is never blank between them. Reduce Motion: the
    /// same without the rise.
    static var pageEnter: AnyTransition {
        .asymmetric(insertion: .modifier(active: PageEnter(progress: 0), identity: PageEnter(progress: 1)), removal: .identity)
    }
}

private struct PageEnter: ViewModifier {
    let progress: Double
    @Environment(\.accessibilityReduceMotion) private var reduce

    func body(content: Content) -> some View {
        content
            .opacity(0.4 + 0.6 * progress)
            .offset(y: reduce ? 0 : 5 * (1 - progress))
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
