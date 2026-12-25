// Colour roles from the preview the owner approved. Text measures 4.5:1 or better on the surface it sits on; marks 3:1.
// TextContrastTests holds every pair the app draws to that, in light and dark, with and without Increase Contrast.
import AppKit
import SwiftUI

nonisolated extension Color {
    /// A palette colour in each look, solid or as a tint; `more` is its value under Increase Contrast.
    init(_ pair: Swatch.Pair, more: Swatch.Pair? = nil, lightAlpha: Double = 1, darkAlpha: Double = 1) {
        self.init(light: pair.light, dark: pair.dark, more: more, lightAlpha: lightAlpha, darkAlpha: darkAlpha)
    }

    /// A colour with one value for light mode and one for dark, and others under Increase Contrast, resolved by AppKit
    /// as the appearance changes.
    init(light: UInt32, dark: UInt32, more: Swatch.Pair? = nil, lightAlpha: Double = 1, darkAlpha: Double = 1) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let look = Swatch.Look(appearance)
            let hex = switch look {
            case .light: light
            case .dark: dark
            case .lightMore: more?.light ?? light
            case .darkMore: more?.dark ?? dark
            }
            return NSColor(
                srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
                green: CGFloat((hex >> 8) & 0xFF) / 255,
                blue: CGFloat(hex & 0xFF) / 255,
                alpha: look.isDark ? darkAlpha : lightAlpha
            )
        })
    }
}

nonisolated extension EnvironmentValues {
    /// Set by a row while it is picked, pressed or under the pointer: its quiet words step up to stay readable.
    @Entry var rowLifted = false
    /// Set on the item rows of a list or board that takes the arrow keys itself: the picked row's fill shows the
    /// keyboard's place, so no row draws a ring.
    @Entry var selectionIsFocus = false
    /// Set by that list or board: its other buttons share its focus unless Keyboard Navigation gives each its own.
    @Entry var holdsListFocus = false
    /// Draws every focus ring, for a picture of how they look; nothing in the app sets it.
    @Entry var showsEveryFocusRing = false
}

/// Quiet words: tertiary at rest; secondary on a lifted row and under Increase Contrast, where tertiary on the row's
/// fill would fall under 4.5:1.
nonisolated struct QuietInk: ShapeStyle {
    var lifted = false

    func resolve(in environment: EnvironmentValues) -> Color.Resolved {
        // The system setting too: SwiftUI doesn't pass it on to every view it renders, such as an off-screen picture.
        let stronger = lifted || environment.rowLifted || environment.colorSchemeContrast == .increased
            || Swatch.Look.increasesContrast
        return (stronger ? Ink.secondary : Ink.tertiary).resolve(in: environment)
    }
}

/// The primary button's fill: the user's accent, made to hold its label at 4.5:1 or better (`Swatch.primary`).
nonisolated struct PrimaryFill: ShapeStyle {
    var press: Swatch.Press = .rest

    func resolve(in environment: EnvironmentValues) -> Color.Resolved {
        Swatch.resolved(Swatch.primary(Swatch.accent(in: environment), press).fill)
    }
}

/// The words on the primary button: white, or black on a light accent.
nonisolated struct PrimaryLabel: ShapeStyle {
    func resolve(in environment: EnvironmentValues) -> Color.Resolved {
        Swatch.resolved(Swatch.primary(Swatch.accent(in: environment), .rest).label)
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
    static let lane = Color(Swatch.lane)
    /// Quiet fills: a secondary button, a code block, a segmented track.
    static let fill = Color(Swatch.selectedTint, lightAlpha: Swatch.fillAlpha.light, darkAlpha: Swatch.fillAlpha.dark)
    /// Under the pointer: half the picked fill, so a hovered row shows on the sidebar yet never reads as a second pick.
    static let hover = Color(Swatch.selectedTint, lightAlpha: Swatch.hoverAlpha, darkAlpha: Swatch.hoverAlpha)
    /// Picked, open or pressed.
    static let selected = Color(Swatch.selectedTint, lightAlpha: Swatch.selectedAlpha.light, darkAlpha: Swatch.selectedAlpha.dark)
    static let label = Color(Swatch.label, more: Swatch.More.label)
    static let secondary = Color(Swatch.secondary, more: Swatch.More.secondary)
    /// Quiet marks and words. Words use `quiet`, which steps up on a lifted row.
    static let tertiary = Color(Swatch.tertiary, more: Swatch.More.tertiary)

    /// Quiet words: tertiary, stepping up to secondary on a row that is picked, pressed or hovered.
    static let quiet = QuietInk()
    /// Quiet words on a row the caller knows is picked.
    static func quiet(selected: Bool) -> QuietInk { QuietInk(lifted: selected) }
    /// A link in text: a link blue, 4.5:1 or better on every surface, whatever the accent.
    static let link = Color(Swatch.link, more: Swatch.More.link)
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
    /// The one primary button's fill: the accent, deepened where white words on it would miss 4.5:1.
    static let primaryFill = PrimaryFill()
    static func primaryFill(hovered: Bool, pressed: Bool) -> PrimaryFill {
        PrimaryFill(press: pressed ? .pressed : hovered ? .hovered : .rest)
    }
    /// Words and glyphs on the primary fill.
    static let onPrimary = PrimaryLabel()

    static let ask = Color(Swatch.ask, more: Swatch.More.ask)
    static let askFill = Color(Swatch.askTint, lightAlpha: Swatch.askFillAlpha.light, darkAlpha: Swatch.askFillAlpha.dark)
    static let askLine = Color(Swatch.askTint, lightAlpha: 0.28, darkAlpha: 0.3)

    static let ok = Color(Swatch.ok, more: Swatch.More.ok)
    static let okFill = Color(Swatch.ok, lightAlpha: 0.1, darkAlpha: 0.12)
    /// Failed, and nothing else.
    static let bad = Color(Swatch.bad, more: Swatch.More.bad)
    static let badFill = Color(Swatch.bad, lightAlpha: 0.08, darkAlpha: 0.12)
    /// In review.
    static let merged = Color(Swatch.merged, more: Swatch.More.merged)
    static let mergedFill = Color(Swatch.merged, lightAlpha: 0.1, darkAlpha: 0.14)

    /// Being worked on: a blue-green at least 40° of hue from the ask's orange, the ready green and the review purple,
    /// and over 20° from the accent blue that rings a selected card, so no two read as one colour in either look.
    static let working = Color(Swatch.working, more: Swatch.More.working)
}

/// The values in each look that other colours are measured against, named once: Ink draws them, and the avatars keep
/// their distance from each state and their contrast on the window, the sidebar and a card.
nonisolated enum Swatch {
    typealias Pair = (light: UInt32, dark: UInt32)

    /// The four looks a colour resolves in: light, dark, and each under Increase Contrast.
    enum Look: CaseIterable, Sendable {
        case light, dark, lightMore, darkMore

        /// The look `appearance` draws in. Increase Contrast comes from the appearance AppKit vends while it is on, or
        /// from the setting itself, since SwiftUI resolves colours in an appearance of its own making.
        init(_ appearance: NSAppearance) {
            let match = appearance.bestMatch(from: [.aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua])
            let isDark = match == .darkAqua || match == .accessibilityHighContrastDarkAqua
            let isMore = match == .accessibilityHighContrastAqua || match == .accessibilityHighContrastDarkAqua || Look.increasesContrast
            self = isMore ? (isDark ? .darkMore : .lightMore) : (isDark ? .dark : .light)
        }

        /// Increase Contrast, as System Settings has it; a test or a picture may set it instead. Unguarded shared state:
        /// safe only because everything that sets it runs on the main actor or in a serialized suite.
        nonisolated(unsafe) static var contrastOverride: Bool?
        static var increasesContrast: Bool {
            contrastOverride ?? NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
        }

        var isDark: Bool { self == .dark || self == .darkMore }
        var isMore: Bool { self == .lightMore || self == .darkMore }

        /// `pair`'s value in this look; under Increase Contrast, `more`'s when it has one.
        func pick(_ pair: Pair, more: Pair? = nil) -> UInt32 {
            let chosen = isMore ? more ?? pair : pair
            return isDark ? chosen.dark : chosen.light
        }
    }

    /// The values under Increase Contrast: every word and mark a step further from its ground.
    enum More {
        static let label: Pair = (0x000000, 0xFFFFFF)
        static let secondary: Pair = (0x46464C, 0xC8C8CF)
        static let tertiary: Pair = (0x55555B, 0xB6B6BE)
        static let ask: Pair = (0x7F3A04, 0xF7B983)
        static let ok: Pair = (0x1A6B47, 0x79D9AA)
        static let bad: Pair = (0xA0221B, 0xFF9C95)
        static let merged: Pair = (0x6238AD, 0xC7B2F6)
        static let working: Pair = (0x166472, 0x7DDAE7)
        static let link: Pair = (0x0052B0, 0x7AB8FF)
    }

    static let label: Pair = (0x1B1B1D, 0xEDEDF0)
    /// Link blue in each look, a step deeper than AppKit's so it holds 4.5:1 on a picked row too.
    static let link: Pair = (0x005CC0, 0x6CB4FF)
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
    /// A quiet button's fill, in the same tint.
    static let fillAlpha: (light: Double, dark: Double) = (0.05, 0.065)
    /// A board column's lane.
    static let lane: Pair = (0xF5F5F7, 0x1D1D1F)
    static let ok: Pair = (0x23845A, 0x5CC491)
    static let bad: Pair = (0xBE1C0E, 0xF7928B)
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

    /// The primary button for `accent`. A light accent that black reads on at 7:1 keeps its colour under black words;
    /// any other takes white words and is deepened only as far as white needs for 4.5:1. Hover and press move the fill
    /// away from its words, so the label only gains contrast.
    static func primary(_ accent: UInt32, _ press: Press) -> (fill: UInt32, label: UInt32) {
        if contrast(0x000000, accent) >= 7 && contrast(0xFFFFFF, accent) < 4.5 {
            return (lightened(accent, by: 1 - press.scale), 0x000000)
        }
        return (darkened(deepened(accent), by: press.scale), 0xFFFFFF)
    }

    /// The accent the environment resolves to, as sRGB hex.
    static func accent(in environment: EnvironmentValues) -> UInt32 {
        let accent = Color.accentColor.resolve(in: environment)
        guard let rgb = NSColor(cgColor: accent.cgColor)?.usingColorSpace(.sRGB) else { return 0x007AFF }
        return [rgb.redComponent, rgb.greenComponent, rgb.blueComponent]
            .reduce(UInt32(0)) { $0 << 8 | UInt32((min(max($1, 0), 1) * 255).rounded()) }
    }

    static func resolved(_ hex: UInt32) -> Color.Resolved {
        Color.Resolved(colorSpace: .sRGB, red: Float(hex >> 16 & 255) / 255, green: Float(hex >> 8 & 255) / 255,
                       blue: Float(hex & 255) / 255)
    }

    /// How far a primary fill moves from its label under the pointer.
    enum Press: CaseIterable {
        case rest, hovered, pressed
        var scale: Double {
            switch self {
            case .rest: 1
            case .hovered: 0.9
            case .pressed: 0.8
            }
        }
    }

    /// Each channel of `hex` scaled by `factor`.
    static func darkened(_ hex: UInt32, by factor: Double) -> UInt32 {
        [16, 8, 0].reduce(UInt32(0)) { $0 | UInt32((Double(hex >> UInt32($1) & 255) * factor).rounded()) << UInt32($1) }
    }

    /// Each channel of `hex` moved `amount` of the way to white.
    static func lightened(_ hex: UInt32, by amount: Double) -> UInt32 {
        [16, 8, 0].reduce(UInt32(0)) { value, shift in
            let channel = Double(hex >> UInt32(shift) & 255)
            return value | UInt32((channel + (255 - channel) * amount).rounded()) << UInt32(shift)
        }
    }

    /// `hex` darkened in even steps until white on it reads 4.5:1: the same hue, deep enough for a white label.
    static func deepened(_ hex: UInt32) -> UInt32 {
        var scale = 1.0
        var value = hex
        while contrast(0xFFFFFF, value) < 4.5 && scale > 0 {
            scale -= 0.02
            value = darkened(hex, by: scale)
        }
        return value
    }

    /// The WCAG contrast ratio of two opaque colours.
    static func contrast(_ a: UInt32, _ b: UInt32) -> Double {
        let (x, y) = (luminance(a), luminance(b))
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }

    /// WCAG relative luminance.
    static func luminance(_ value: UInt32) -> Double {
        0.2126 * linear(value >> 16 & 255) + 0.7152 * linear(value >> 8 & 255) + 0.0722 * linear(value & 255)
    }

    /// An sRGB channel as linear light.
    static func linear(_ channel: UInt32) -> Double {
        let c = Double(channel) / 255
        return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
    }
}
