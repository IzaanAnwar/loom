// Colour roles from the preview the owner approved. Text measures 4.5:1 or better on the surface it sits on; marks 3:1.
import AppKit
import SwiftUI

nonisolated extension Color {
    /// A palette colour in each look, solid or as a tint.
    init(_ pair: Swatch.Pair, lightAlpha: Double = 1, darkAlpha: Double = 1) {
        self.init(light: pair.light, dark: pair.dark, lightAlpha: lightAlpha, darkAlpha: darkAlpha)
    }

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
    static let window = Color(Swatch.window)
    /// The sidebar: opaque, one step off the page.
    static let side = Color(Swatch.sidebar)
    /// Raised surfaces: an open ask, a card, the palette.
    static let card = Color(Swatch.card)
    /// A board column's lane under its cards.
    static let lane = Color(light: 0xF5F5F7, dark: 0x1D1D1F)
    /// Quiet fills: a secondary button, a code block, a segmented track.
    static let fill = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.05, darkAlpha: 0.065)
    /// Under the pointer: half the picked fill, so a hovered row shows on the sidebar yet never reads as a second pick.
    static let hover = Color(Swatch.selectedTint, lightAlpha: Swatch.hoverAlpha, darkAlpha: Swatch.hoverAlpha)
    /// Picked, open or pressed.
    static let selected = Color(Swatch.selectedTint, lightAlpha: Swatch.selectedAlpha.light, darkAlpha: Swatch.selectedAlpha.dark)
    static let label = Color(light: 0x1B1B1D, dark: 0xEDEDF0)
    static let secondary = Color(Swatch.secondary)
    static let tertiary = Color(Swatch.tertiary)

    /// Quiet words on a row: tertiary at rest, secondary once picked, since tertiary on the picked fill falls under 4.5:1.
    static func quiet(selected: Bool) -> Color { selected ? secondary : tertiary }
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
    static let ask = Color(Swatch.ask)
    static let askFill = Color(Swatch.askTint, lightAlpha: Swatch.askFillAlpha.light, darkAlpha: Swatch.askFillAlpha.dark)
    static let askLine = Color(Swatch.askTint, lightAlpha: 0.28, darkAlpha: 0.3)

    static let ok = Color(Swatch.ok)
    static let okFill = Color(Swatch.ok, lightAlpha: 0.1, darkAlpha: 0.12)
    /// Failed, and nothing else.
    static let bad = Color(Swatch.bad)
    static let badFill = Color(Swatch.bad, lightAlpha: Swatch.badFillAlpha.light, darkAlpha: Swatch.badFillAlpha.dark)
    /// In review.
    static let merged = Color(Swatch.merged)
    static let mergedFill = Color(Swatch.merged, lightAlpha: 0.1, darkAlpha: 0.14)

    /// Being worked on: a blue-green at least 40° of hue from the ask's orange, the ready green and the review purple,
    /// and over 20° from the accent blue that rings a selected card, so no two read as one colour in either look.
    static let working = Color(Swatch.working)
}

/// The values in each look that other colours are measured against, named once: Ink draws them, and the avatars keep
/// their distance from each state and their contrast on the window, the sidebar and a card.
nonisolated enum Swatch {
    typealias Pair = (light: UInt32, dark: UInt32)

    static let secondary: Pair = (0x5C5C63, 0xADADB5)
    static let tertiary: Pair = (0x6B6B72, 0x9A9AA3)
    static let ask: Pair = (0x9A4808, 0xF0A35E)
    /// The ask's fill and line: a brighter orange in light, since a thin wash of the text orange reads brown.
    static let askTint: Pair = (0xD66E14, 0xF0A35E)
    static let askFillAlpha: (light: Double, dark: Double) = (0.1, 0.12)
    /// The picked and hovered washes: black in light, white in dark.
    static let selectedTint: Pair = (0x000000, 0xFFFFFF)
    static let selectedAlpha: (light: Double, dark: Double) = (0.09, 0.11)
    static let hoverAlpha = 0.045
    static let ok: Pair = (0x23845A, 0x5CC491)
    static let bad: Pair = (0xC2332B, 0xF07B73)
    /// The wash behind a problem: the red, thin.
    static let badFillAlpha: (light: Double, dark: Double) = (0.08, 0.12)
    static let merged: Pair = (0x7A50C7, 0xB397EE)
    static let working: Pair = (0x1E7F8F, 0x5AC8D8)
    /// The system accent as macOS ships it, which rings a selected card.
    static let accent: Pair = (0x007AFF, 0x0A84FF)
    static let window: Pair = (0xFFFFFF, 0x171718)
    static let sidebar: Pair = (0xF3F3F4, 0x202022)
    /// Raised surfaces: an open ask, a board card, the palette.
    static let card: Pair = (0xFFFFFF, 0x29292C)

    /// How far apart two colours look: their distance in OKLab, times 100. About 2 is visible side by side; two
    /// 24 pt discs need about 10 to read as two colours at a glance.
    static func distance(_ a: UInt32, _ b: UInt32) -> Double {
        let (p, q) = (oklab(a), oklab(b))
        return 100 * ((p.0 - q.0) * (p.0 - q.0) + (p.1 - q.1) * (p.1 - q.1) + (p.2 - q.2) * (p.2 - q.2)).squareRoot()
    }

    private static func oklab(_ value: UInt32) -> (Double, Double, Double) {
        let (r, g, b) = (linear(value >> 16 & 255), linear(value >> 8 & 255), linear(value & 255))
        let l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
        let m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
        let s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
        return (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
                1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
                0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s)
    }

    /// An sRGB channel as linear light.
    static func linear(_ channel: UInt32) -> Double {
        let c = Double(channel) / 255
        return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
    }
}
