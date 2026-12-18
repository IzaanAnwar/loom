import SwiftUI

/// How a pressable surface looks at rest, under the pointer, pressed and picked. One body draws every kind, so a row,
/// a card and a button answer the mouse the same way: on mouse down, within a frame, and springing back on release.
enum PressKind {
    /// A line in a list or the sidebar: a fill under the pointer, deeper while pressed or picked.
    case row(selected: Bool, scale: CGFloat)
    /// A card on the board: raised, a soft shadow under the pointer, ringed in the accent while open.
    case card(selected: Bool)
    /// A text button: quiet fill, or the accent for the one primary action of a view.
    case push(primary: Bool)
    /// An icon button: grey glyph, darker with a fill under the pointer.
    case icon
    /// A text link: the accent, a little deeper under the pointer.
    case link
    /// Draws nothing of its own and only sinks to `scale`: a round send button, an avatar.
    case plain(scale: CGFloat)

    var isSelected: Bool {
        switch self {
        case .row(let selected, _), .card(let selected): selected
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
    /// A list line. Wide lines answer a press with their fill; narrow ones also sink to `scale`.
    static func row(selected: Bool = false, scale: CGFloat = 1) -> PressStyle { PressStyle(kind: .row(selected: selected, scale: scale)) }
    static func card(selected: Bool = false) -> PressStyle { PressStyle(kind: .card(selected: selected)) }
    /// The one action a view is for, in the accent.
    static var primary: PressStyle { PressStyle(kind: .push(primary: true)) }
    static var secondary: PressStyle { PressStyle(kind: .push(primary: false)) }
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

    var body: some View {
        styled
            // A pick moves at once, as in Mail and Finder, whatever animation the change came in.
            .transaction(value: kind.isSelected) { $0.animation = nil }
            .scaleEffect(isPressed && isEnabled && !reduceMotion ? pressedScale : 1)
            .animation(isPressed ? Motion.press : release, value: isPressed)
            .animation(isHovered ? Motion.hover : .easeOut(duration: 0.16), value: isHovered)
            .onHover { isHovered = $0 && isEnabled }
    }

    /// A row lets go at once, as a source list in Mail and Finder does: its fill is already the pick's.
    private var release: Animation? {
        if case .row = kind { nil } else { Motion.release }
    }

    private var pressedScale: CGFloat {
        switch kind {
        case .row(_, let scale): scale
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
        case .row(let selected, _):
            let shape = RoundedRectangle(cornerRadius: Radius.row, style: .continuous)
            label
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
        case .push(let primary):
            let shape = RoundedRectangle(cornerRadius: Radius.row, style: .continuous)
            label
                .font(TextStyle.rowTitle)
                .foregroundStyle(primary ? AnyShapeStyle(.white) : AnyShapeStyle(Ink.label))
                .padding(.horizontal, 13)
                .frame(height: 30)
                .background(shape.fill(primary ? AnyShapeStyle(Ink.accent) : AnyShapeStyle(isHovered || isPressed ? Ink.selected : Ink.fill)))
                .overlay { if primary && (isHovered || isPressed) { shape.fill(.white.opacity(isPressed ? 0.12 : 0.07)) } }
                .opacity(isEnabled ? 1 : 0.4)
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
            label
                .font(TextStyle.rowTitle)
                .foregroundStyle(Ink.accent)
                .opacity(isEnabled ? (isPressed ? 0.6 : isHovered ? 0.8 : 1) : 0.4)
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
