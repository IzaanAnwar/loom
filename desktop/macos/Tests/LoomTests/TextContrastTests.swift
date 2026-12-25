import Foundation
import Testing
@testable import Loom

/// Every quiet text colour reads at 4.5:1 or better (WCAG AA for body text) on each surface it is drawn on, in both
/// looks: the window, the sidebar, a card, a hovered card, a picked row, and the ask chip's wash.
@Suite struct TextContrastTests {
    enum Look: CaseIterable, Sendable { case light, dark }

    private static func pick(_ pair: Swatch.Pair, _ look: Look) -> UInt32 { look == .light ? pair.light : pair.dark }

    /// A wash of `tint` at `alpha` laid over `base`, as the screen shows it.
    private static func over(_ tint: UInt32, _ alpha: Double, _ base: UInt32) -> UInt32 {
        [16, 8, 0].reduce(UInt32(0)) { value, shift in
            let mixed = Double(tint >> UInt32(shift) & 255) * alpha + Double(base >> UInt32(shift) & 255) * (1 - alpha)
            return value | UInt32(mixed.rounded()) << UInt32(shift)
        }
    }

    private static func contrast(_ a: UInt32, _ b: UInt32) -> Double {
        let (high, low) = (max(luminance(a), luminance(b)), min(luminance(a), luminance(b)))
        return (high + 0.05) / (low + 0.05)
    }

    private static func luminance(_ value: UInt32) -> Double {
        0.2126 * Swatch.linear(value >> 16 & 255) + 0.7152 * Swatch.linear(value >> 8 & 255) + 0.0722 * Swatch.linear(value & 255)
    }

    private static func selected(_ base: UInt32, _ look: Look) -> UInt32 {
        over(pick(Swatch.selectedTint, look), look == .light ? Swatch.selectedAlpha.light : Swatch.selectedAlpha.dark, base)
    }

    @Test(arguments: Look.allCases) func quietWordsAtRest(look: Look) {
        let card = Self.pick(Swatch.card, look)
        let surfaces = [
            ("window", Self.pick(Swatch.window, look)),
            ("sidebar", Self.pick(Swatch.sidebar, look)),
            ("card", card),
            ("hovered card", Self.over(Self.pick(Swatch.selectedTint, look), Swatch.hoverAlpha, card)),
        ]
        for (name, surface) in surfaces {
            let ratio = Self.contrast(Self.pick(Swatch.tertiary, look), surface)
            #expect(ratio >= 4.5, "tertiary on \(name) in \(look): \(ratio)")
        }
    }

    /// A picked row draws its quiet words in secondary (`Ink.quiet(selected:)`), and its ask age stays orange.
    @Test(arguments: Look.allCases) func wordsOnAPickedRow(look: Look) {
        for (name, base) in [("sidebar", Self.pick(Swatch.sidebar, look)), ("window", Self.pick(Swatch.window, look))] {
            let surface = Self.selected(base, look)
            let quiet = Self.contrast(Self.pick(Swatch.secondary, look), surface)
            let ask = Self.contrast(Self.pick(Swatch.ask, look), surface)
            #expect(quiet >= 4.5, "secondary on a picked \(name) row in \(look): \(quiet)")
            #expect(ask >= 4.5, "ask on a picked \(name) row in \(look): \(ask)")
        }
    }

    /// The health strip's words on each of its washes over the window (near: the ask's, over: the bad one's) and
    /// on a chip's card: quiet words, values and the level colours all read at 4.5:1. The washes are the ones
    /// `Ink.askFill` and `Ink.badFill` draw.
    @Test(arguments: Look.allCases) func healthStrip(look: Look) {
        let window = Self.pick(Swatch.window, look)
        let alpha = { (pair: (light: Double, dark: Double)) in look == .light ? pair.light : pair.dark }
        let washes = [
            ("near", Self.over(Self.pick(Swatch.askTint, look), alpha(Swatch.askFillAlpha), window)),
            ("over", Self.over(Self.pick(Swatch.bad, look), alpha(Swatch.badFillAlpha), window)),
            ("chip", Self.pick(Swatch.card, look)),
            ("window", window),
        ]
        let words = [("tertiary", Swatch.tertiary), ("secondary", Swatch.secondary), ("ask", Swatch.ask), ("bad", Swatch.bad)]
        for (wash, surface) in washes {
            for (name, ink) in words {
                let ratio = Self.contrast(Self.pick(ink, look), surface)
                #expect(ratio >= 4.5, "\(name) on the \(wash) strip in \(look): \(ratio)")
            }
        }
    }

    @Test(arguments: Look.allCases) func askChip(look: Look) {
        let alpha = look == .light ? Swatch.askFillAlpha.light : Swatch.askFillAlpha.dark
        for (name, base) in [("window", Self.pick(Swatch.window, look)), ("card", Self.pick(Swatch.card, look)), ("sidebar", Self.pick(Swatch.sidebar, look))] {
            let ratio = Self.contrast(Self.pick(Swatch.ask, look), Self.over(Self.pick(Swatch.askTint, look), alpha, base))
            #expect(ratio >= 4.5, "ask chip on \(name) in \(look): \(ratio)")
        }
    }

    /// The menu bar panel's words on its window ink: the "Show all" link at rest and hovered, a row's facts, the amber
    /// of security, prod and a low disk, and a button's label on its fill at rest and pressed.
    @Test(arguments: Look.allCases) func menuBarPanel(look: Look) {
        let window = Self.pick(Swatch.window, look)
        let label: UInt32 = look == .light ? 0x1B1B1D : 0xEDEDF0
        let fill = Self.over(look == .light ? 0x000000 : 0xFFFFFF, look == .light ? 0.05 : 0.065, window)
        let pairs: [(String, UInt32, UInt32)] = [
            ("link at rest", Self.pick(Swatch.secondary, look), window),
            ("link hovered", label, window),
            ("row facts", Self.pick(Swatch.tertiary, look), window),
            ("security, prod, low disk", Self.pick(Swatch.ask, look), window),
            ("button at rest", label, fill),
            ("button pressed", label, Self.selected(window, look)),
        ]
        for (name, ink, surface) in pairs {
            let ratio = Self.contrast(ink, surface)
            print("panel-contrast \(look) \(name): \(String(format: "%.2f", ratio))")
            #expect(ratio >= 4.5, "\(name) in \(look): \(ratio)")
        }
    }
}
