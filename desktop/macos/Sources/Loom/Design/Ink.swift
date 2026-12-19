// Colour roles from the preview the owner approved. Text measures 4.5:1 or better on the surface it sits on; marks 3:1.
import AppKit
import SwiftUI

nonisolated extension Color {
    /// A colour with one value for light mode and one for dark, resolved by AppKit as the appearance changes.
    init(light: UInt32, dark: UInt32, lightAlpha: Double = 1, darkAlpha: Double = 1) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            let hex = isDark ? dark : light
            return NSColor(
                srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
                green: CGFloat((hex >> 8) & 0xFF) / 255,
                blue: CGFloat(hex & 0xFF) / 255,
                alpha: isDark ? darkAlpha : lightAlpha
            )
        })
    }
}

/// Colour roles, from the preview the owner approved. Components use these, never a raw value. Text measures 4.5:1 or
/// better on the surface it sits on; marks 3:1.
nonisolated enum Ink {
    /// The page.
    static let window = Color(light: 0xFFFFFF, dark: 0x171718)
    /// The sidebar: opaque, one step off the page.
    static let side = Color(light: 0xF3F3F4, dark: 0x202022)
    /// Raised surfaces: an open ask, a card, the palette.
    static let card = Color(light: 0xFFFFFF, dark: 0x29292C)
    /// A board column's lane under its cards.
    static let lane = Color(light: 0xF5F5F7, dark: 0x1D1D1F)
    /// Quiet fills: a secondary button, a code block, a segmented track.
    static let fill = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.05, darkAlpha: 0.065)
    /// Under the pointer: half the picked fill, so a hovered row shows on the sidebar yet never reads as a second pick.
    static let hover = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.045, darkAlpha: 0.045)
    /// Picked, open or pressed.
    static let selected = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.09, darkAlpha: 0.11)
    static let label = Color(light: 0x1B1B1D, dark: 0xEDEDF0)
    static let secondary = Color(light: 0x5C5C63, dark: 0xADADB5)
    static let tertiary = Color(light: 0x6B6B72, dark: 0x8C8C95)
    static let line = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.09, darkAlpha: 0.085)
    /// Under a card that floats over the whole window, the sidebar too: it steps the window back so the card leads.
    static let scrim = Color(light: 0x000000, dark: 0x000000, lightAlpha: 0.12, darkAlpha: 0.22)
    static let strongLine = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.16, darkAlpha: 0.16)
    /// A segmented control's picked thumb.
    static let thumb = Color(light: 0xFFFFFF, dark: 0x3A3A3E)

    /// The system accent: one primary button per view, a picked option, the current step, focus.
    static let accent = Color.accentColor
    static let accentFill = Color.accentColor.opacity(0.12)

    /// Needs you, and only that: asks, gates and agents waiting.
    static let ask = Color(light: 0xB4540A, dark: 0xF0A35E)
    static let askFill = Color(light: 0xD66E14, dark: 0xF0A35E, lightAlpha: 0.1, darkAlpha: 0.12)
    static let askLine = Color(light: 0xD66E14, dark: 0xF0A35E, lightAlpha: 0.28, darkAlpha: 0.3)

    static let ok = Color(light: 0x23845A, dark: 0x5CC491)
    static let okFill = Color(light: 0x23845A, dark: 0x5CC491, lightAlpha: 0.1, darkAlpha: 0.12)
    /// Failed, and nothing else.
    static let bad = Color(light: 0xC2332B, dark: 0xF07B73)
    static let badFill = Color(light: 0xC2332B, dark: 0xF07B73, lightAlpha: 0.08, darkAlpha: 0.12)
    /// In review.
    static let merged = Color(light: 0x7A50C7, dark: 0xB397EE)
    static let mergedFill = Color(light: 0x7A50C7, dark: 0xB397EE, lightAlpha: 0.1, darkAlpha: 0.14)

    /// Being worked on: a blue-green at least 40° of hue from the ask's orange, the ready green and the review purple,
    /// and over 20° from the accent blue that rings a selected card, so no two read as one colour in either look.
    static let working = Color(light: 0x1E7F8F, dark: 0x5AC8D8)
}
