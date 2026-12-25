import AppKit
import SwiftUI

/// How a pressable surface looks at rest, under the pointer, pressed and picked. One body draws every kind, so a row,
/// a card and a button answer the mouse the same way: on mouse down, within a frame, and springing back on release.
enum PressKind {
    /// A line in a list or the sidebar: a fill under the pointer, deeper while pressed or picked.
    case row(selected: Bool)
    /// A card on the board: raised, a soft shadow under the pointer, ringed in the accent while open.
    case card(selected: Bool)
    /// A text button: the accent for the one primary action of a view, else a quiet fill.
    case push(Emphasis)
    /// An icon button: grey glyph, darker with a fill under the pointer.
    case icon
    /// A text link: the accent, a little deeper under the pointer.
    case link
    /// Draws nothing of its own and only sinks to `scale`: a round send button, an avatar.
    case plain(scale: CGFloat)

    enum Emphasis {
        case primary, secondary
        /// A way round the view's answer, as Reply beside Send Answer: regular weight in secondary ink, so it never
        /// outranks the answer even while that is off.
        case aside
    }

    var isSelected: Bool {
        switch self {
        case .row(let selected), .card(let selected): selected
        default: false
        }
    }
}

struct PressStyle: ButtonStyle {
    let kind: PressKind

    func makeBody(configuration: Configuration) -> some View {
        PressBody(kind: kind, label: configuration.label, isPressed: configuration.isPressed)
    }
}

extension ButtonStyle where Self == PressStyle {
    /// A list line: it answers a press with its fill, as a source list does, and never sinks.
    static func row(selected: Bool = false) -> PressStyle { PressStyle(kind: .row(selected: selected)) }
    static func card(selected: Bool = false) -> PressStyle { PressStyle(kind: .card(selected: selected)) }
    /// The one action a view is for, in the accent.
    static var primary: PressStyle { PressStyle(kind: .push(.primary)) }
    static var secondary: PressStyle { PressStyle(kind: .push(.secondary)) }
    static var aside: PressStyle { PressStyle(kind: .push(.aside)) }
    static var icon: PressStyle { PressStyle(kind: .icon) }
    static var quietLink: PressStyle { PressStyle(kind: .link) }
    static func plain(scale: CGFloat = 0.96) -> PressStyle { PressStyle(kind: .plain(scale: scale)) }
}

private struct PressBody<Label: View>: View {
    let kind: PressKind
    let label: Label
    let isPressed: Bool
    @State private var isHovered = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isFocused) private var isFocused
    @Environment(\.selectionIsFocus) private var selectionIsFocus
    @Environment(\.holdsListFocus) private var holdsListFocus
    @Environment(\.showsEveryFocusRing) private var showsEveryFocusRing

    var body: some View {
        styled
            .overlay { if showsRing { focusRing } }
            // A pick moves at once, as in Mail and Finder, whatever animation the change came in.
            .transaction(value: kind.isSelected) { $0.animation = nil }
            .scaleEffect(isPressed && isEnabled && !reduceMotion ? pressedScale : 1)
            .animation(isPressed ? Motion.press : release, value: isPressed)
            .animation(isHovered ? Motion.hover : .easeOut(duration: 0.16), value: isHovered)
            .onHover { isHovered = $0 && isEnabled }
    }

    private func pushInk(_ emphasis: PressKind.Emphasis) -> AnyShapeStyle {
        switch emphasis {
        case .primary: AnyShapeStyle(Ink.onPrimary)
        case _ where !isEnabled: AnyShapeStyle(Ink.quiet)
        case .secondary: AnyShapeStyle(Ink.label)
        case .aside: AnyShapeStyle(isHovered ? Ink.label : Ink.secondary)
        }
    }

    /// Whether this control has the keyboard. An item row in a list the arrows move through shows that by its fill
    /// instead. Without Keyboard Navigation the list's other buttons can't take focus and only echo the list's, so
    /// they draw no ring either.
    private var showsRing: Bool {
        if showsEveryFocusRing { return true }
        guard isFocused, !selectionIsFocus else { return false }
        return !holdsListFocus || NSApplication.shared.isFullKeyboardAccessEnabled
    }

    /// The keyboard's place, in the accent, on the control's own outline.
    @ViewBuilder
    private var focusRing: some View {
        if case .plain = kind {
            Circle().strokeBorder(Ink.accent, lineWidth: 2).allowsHitTesting(false).accessibilityHidden(true)
        } else {
            RoundedRectangle(cornerRadius: focusRadius, style: .continuous)
                .strokeBorder(Ink.accent, lineWidth: 2)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
    }

    private var focusRadius: CGFloat {
        switch kind {
        case .card: Radius.card
        case .icon: Radius.control
        default: Radius.row
        }
    }

    /// A row lets go at once, as a source list in Mail and Finder does: its fill is already the pick's.
    private var release: Animation? {
        if case .row = kind { nil } else { Motion.release }
    }

    private var pressedScale: CGFloat {
        switch kind {
        case .row: 1
        case .card: 0.985
        case .push: 0.975
        case .icon: 0.94
        case .link: 1
        case .plain(let scale): scale
        }
    }

    @ViewBuilder
    private var styled: some View {
        switch kind {
        case .row(let selected):
            let shape = RoundedRectangle(cornerRadius: Radius.row, style: .continuous)
            label
                .environment(\.rowLifted, selected || isPressed || isHovered)
                .background(shape.fill(selected || isPressed ? Ink.selected : isHovered ? Ink.hover : .clear))
                .contentShape(shape)
        case .card(let selected):
            let shape = RoundedRectangle(cornerRadius: Radius.card, style: .continuous)
            label
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(shape.fill(Ink.card)
                    .elevation(isHovered ? .raised : .none))
                .overlay(shape.strokeBorder(selected ? Ink.accent : Ink.line, lineWidth: selected ? 1.5 : 1))
                .contentShape(shape)
        case .push(let emphasis):
            let shape = RoundedRectangle(cornerRadius: Radius.row, style: .continuous)
            let primary = emphasis == .primary
            label
                .font(emphasis == .aside ? TextStyle.body : TextStyle.rowTitle)
                .foregroundStyle(pushInk(emphasis))
                .padding(.horizontal, 14)
                .frame(height: 30)
                .background(shape.fill(primary ? AnyShapeStyle(Ink.primaryFill(hovered: isHovered, pressed: isPressed)) : AnyShapeStyle(isHovered || isPressed ? Ink.selected : Ink.fill)))
                // A quiet button that is off reads in tertiary ink, still legible; only the accent one fades.
                .opacity(isEnabled || !primary ? 1 : 0.4)
                .contentShape(shape)
        case .icon:
            let shape = RoundedRectangle(cornerRadius: Radius.control, style: .continuous)
            label
                .labelStyle(.iconOnly)
                .font(Glyph.place)
                .foregroundStyle(isHovered ? Ink.label : Ink.secondary)
                .frame(width: 28, height: 28)
                .background(shape.fill(isPressed ? Ink.selected : isHovered ? Ink.hover : .clear))
                .opacity(isEnabled ? 1 : 0.4)
                .contentShape(shape)
        case .plain:
            label.opacity(isEnabled ? 1 : 0.5)
        case .link:
            // Grey, turning to the label's ink under the pointer: the accent stays for the one action that sends.
            label
                .font(TextStyle.label)
                .foregroundStyle(isHovered ? Ink.label : Ink.secondary)
                .opacity(isEnabled ? (isPressed ? 0.6 : 1) : 0.4)
                .contentShape(Rectangle())
        }
    }
}

/// An icon-only button: always a tooltip, whose words are also its accessible name.
struct IconButton: View {
    let symbol: String
    let help: String
    let action: () -> Void

    init(_ symbol: String, help: String, action: @escaping () -> Void) {
        self.symbol = symbol
        self.help = help
        self.action = action
    }

    var body: some View {
        Button(help.components(separatedBy: " (").first ?? help, systemImage: symbol, action: action)
            .buttonStyle(.icon)
            .help(help)
    }
}
