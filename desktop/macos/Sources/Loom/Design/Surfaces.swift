import SwiftUI

extension View {
    func displayStyle() -> some View { font(TextStyle.display).tracking(-0.33) }

    /// A card or group on solid colour, with a hairline and a soft shadow; Increase Contrast draws a stronger edge.
    func surface(_ radius: CGFloat = Radius.card, fill: Color = Ink.card) -> some View {
        modifier(Surface(radius: radius, fill: fill))
    }
}

private struct Surface: ViewModifier {
    let radius: CGFloat
    let fill: Color
    @Environment(\.colorSchemeContrast) private var contrast

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        content
            .background(shape.fill(fill).shadow(color: .black.opacity(0.05), radius: 1, y: 1))
            .overlay(shape.strokeBorder(contrast == .increased ? Ink.strongLine : Ink.line, lineWidth: 1))
    }
}
