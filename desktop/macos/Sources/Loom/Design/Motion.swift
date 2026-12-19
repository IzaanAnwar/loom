import AppKit
import SwiftUI

/// The app's timings. Every move is a spring without bounce, so a second change retargets it from where it is. Under
/// Reduce Motion nothing moves: positions and sizes change at once, and what appears or leaves fades over 150 ms.
enum Motion {
    /// A press lands within a frame or two of the mouse going down.
    static let press = Animation.easeOut(duration: 0.06)
    /// Letting go springs back.
    static let release = Animation.spring(duration: 0.2, bounce: 0)
    static let hover = Animation.easeOut(duration: 0.12)
    /// An ask or a group opening.
    static let fold = Animation.spring(duration: 0.26, bounce: 0)
    /// An ask or a group closing: quicker than it opened, its content fading with the same spring as its height, so
    /// no empty room shows while it closes.
    static let shut = Animation.spring(duration: shutSeconds, bounce: 0)
    static let shutSeconds = 0.2
    /// The gap an answered ask leaves closing, after its content has faded.
    static let close = Animation.spring(duration: closeSeconds, bounce: 0)
    static let closeSeconds = 0.24
    /// The item panel and the sidebar sliding in and out.
    static let panel = Animation.spring(duration: 0.3, bounce: 0)
    static let sidebar = Animation.spring(duration: 0.28, bounce: 0)
    /// A side column leaving, the sidebar or the item panel: quicker than it came.
    static let exit = Animation.spring(duration: 0.22, bounce: 0)
    /// A card floating over the page, the search palette: already moving in the click's first frame.
    static let appear = Animation.easeOut(duration: 0.15)
    /// A new page, tab or filter result rising into place.
    static let page = Animation.spring(duration: 0.2, bounce: 0)
    /// Content coming in after the old content left (the panel's next item).
    static let swap = Animation.easeOut(duration: swapSeconds)
    static let swapSeconds = 0.12
    /// What leaves: quicker than what arrives.
    static let leave = Animation.easeOut(duration: 0.1)
    /// The only motion under Reduce Motion: a fade.
    static let fade = Animation.easeOut(duration: 0.15)

    /// How long after it starts a move of `seconds` has come to rest: a spring's tail runs a little past its duration.
    static func settled(_ seconds: Double) -> Duration { .seconds(seconds * 1.2) }

    static var reduced: Bool { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }

    /// The animation a move or size change runs with: none under Reduce Motion.
    static func of(_ animation: Animation) -> Animation? {
        reduced ? nil : animation
    }
}

/// Runs `body` once the change in hand has been drawn: the click's own feedback shows in its frame, and a heavy view
/// it asks for is built on the pass after. A block queued for now would run before the run loop draws; one a
/// millisecond out runs after the frame is committed.
@MainActor func afterThisFrame(_ body: @escaping @MainActor () -> Void) {
    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(1)) { MainActor.assumeIsolated(body) }
}

/// Runs a state change with `animation`; under Reduce Motion the change is immediate, and only transitions marked
/// `.reducible` fade.
@MainActor func withMotion<Result>(_ animation: Animation, _ body: () throws -> Result) rethrows -> Result {
    try withAnimation(Motion.of(animation), body)
}

extension AnyTransition {
    /// `transition`, or under Reduce Motion a 150 ms fade in its place: nothing slides, rises or grows.
    static func reducible(_ transition: AnyTransition) -> AnyTransition {
        Motion.reduced ? .opacity.animation(Motion.fade) : transition
    }

    /// A new page, tab or result list in the same place: the old one is hidden at once under the new one's opaque
    /// ground, so two are never readable together, and the new content rises 5 pt into place at full strength, so the
    /// place is never blank and never half-faded.
    static var pageEnter: AnyTransition {
        .asymmetric(insertion: .modifier(active: Arriving(progress: 0), identity: Arriving(progress: 1)),
                    removal: .modifier(active: Leaving(gone: true), identity: Leaving(gone: false)).animation(.linear(duration: 0.05)))
    }
}

/// The view coming in: above the one leaving, on the window's ground, its content rising.
private struct Arriving: ViewModifier {
    let progress: Double

    func body(content: Content) -> some View {
        content
            .modifier(Rising(progress: progress))
            .background(Ink.window)
            .zIndex(1)
    }
}

/// The view leaving: below the one coming in, and gone within 50 ms.
private struct Leaving: ViewModifier {
    let gone: Bool

    func body(content: Content) -> some View {
        content.opacity(gone ? 0 : 1).zIndex(0)
    }
}

extension View {
    /// An implicit animation on `value`; under Reduce Motion the change is immediate.
    func motion<V: Equatable>(_ animation: Animation, value: V) -> some View {
        modifier(ReducibleAnimation(animation: animation, value: value))
    }
}

private struct ReducibleAnimation<V: Equatable>: ViewModifier {
    let animation: Animation
    let value: V
    @Environment(\.accessibilityReduceMotion) private var reduce

    func body(content: Content) -> some View {
        content.animation(reduce ? nil : animation, value: value)
    }
}
