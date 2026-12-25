import AppKit
import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Every word the app draws reads at 4.5:1 or better (WCAG AA for body text), and every mark at 3:1, on each surface it
/// is drawn on: at rest, under the pointer, picked and pressed, in light and dark, with and without Increase Contrast.
@Suite(.serialized) struct TextContrastTests {
    typealias Look = Swatch.Look

    /// One word or mark on one surface, and the least ratio it must reach.
    struct Pair: CustomStringConvertible {
        let text: String
        let surface: String
        let ratio: Double
        let least: Double
        var description: String { "\(text) on \(surface): \(String(format: "%.2f", ratio)) (needs \(least))" }
    }

    /// A wash of `tint` at `alpha` laid over `base`, as the screen shows it.
    static func over(_ tint: UInt32, _ alpha: Double, _ base: UInt32) -> UInt32 {
        [16, 8, 0].reduce(UInt32(0)) { value, shift in
            let mixed = Double(tint >> UInt32(shift) & 255) * alpha + Double(base >> UInt32(shift) & 255) * (1 - alpha)
            return value | UInt32(mixed.rounded()) << UInt32(shift)
        }
    }

    /// The grounds words sit on with nothing over them.
    static func grounds(_ look: Look) -> [(String, UInt32)] {
        [("window", look.pick(Swatch.window)), ("sidebar", look.pick(Swatch.sidebar)), ("card", look.pick(Swatch.card)),
         ("board lane", look.pick(Swatch.lane))]
    }

    /// Each ground under a row's hover wash, and under its picked or pressed wash.
    static func lifted(_ look: Look) -> [(String, UInt32)] {
        let tint = look.pick(Swatch.selectedTint)
        let picked = look.isDark ? Swatch.selectedAlpha.dark : Swatch.selectedAlpha.light
        return grounds(look).flatMap { name, base in
            [("hovered row on \(name)", over(tint, Swatch.hoverAlpha, base)), ("picked or pressed row on \(name)", over(tint, picked, base))]
        }
    }

    /// A quiet button's fill on the window and on a card.
    static func filled(_ look: Look) -> [(String, UInt32)] {
        let alpha = look.isDark ? Swatch.fillAlpha.dark : Swatch.fillAlpha.light
        return [("button on window", over(look.pick(Swatch.selectedTint), alpha, look.pick(Swatch.window))),
                ("button on card", over(look.pick(Swatch.selectedTint), alpha, look.pick(Swatch.card)))]
    }

    /// The ask chip's wash on the grounds it is drawn on.
    static func askChips(_ look: Look) -> [(String, UInt32)] {
        let alpha = look.isDark ? Swatch.askFillAlpha.dark : Swatch.askFillAlpha.light
        return grounds(look).prefix(3).map { name, base in ("ask chip on \(name)", over(look.pick(Swatch.askTint), alpha, base)) }
    }

    /// The colours each word is drawn in, and where.
    static func words(_ look: Look) -> [(String, UInt32, [(String, UInt32)])] {
        let everywhere = grounds(look) + lifted(look) + filled(look)
        // Done words ("merged") sit on a card or a note, never on a row.
        let doneOn = grounds(look).filter { ["window", "card"].contains($0.0) }
        // Quiet words step up to secondary on a lifted row and under Increase Contrast (`QuietInk`).
        let quiet = look.isMore ? look.pick(Swatch.secondary, more: Swatch.More.secondary) : look.pick(Swatch.tertiary)
        return [
            ("label", look.pick(Swatch.label, more: Swatch.More.label), everywhere),
            ("secondary", look.pick(Swatch.secondary, more: Swatch.More.secondary), everywhere),
            // A quiet button's fill carries quiet words only while it is off, which WCAG exempts.
            ("quiet at rest", quiet, grounds(look)),
            ("ask", look.pick(Swatch.ask, more: Swatch.More.ask), everywhere + askChips(look)),
            ("failed", look.pick(Swatch.bad, more: Swatch.More.bad), everywhere),
            ("done", look.pick(Swatch.ok, more: Swatch.More.ok), doneOn),
            ("link", look.pick(Swatch.link, more: Swatch.More.link), everywhere),
        ]
    }

    /// Status marks, dots and icons: 3:1 on every ground and lifted row.
    static func marks(_ look: Look) -> [(String, UInt32)] {
        [("done", look.pick(Swatch.ok, more: Swatch.More.ok)), ("failed", look.pick(Swatch.bad, more: Swatch.More.bad)),
         ("in review", look.pick(Swatch.merged, more: Swatch.More.merged)),
         ("working", look.pick(Swatch.working, more: Swatch.More.working)),
         ("waits on you", look.pick(Swatch.ask, more: Swatch.More.ask)),
         ("quiet", look.pick(Swatch.tertiary, more: Swatch.More.tertiary))]
    }

    static func pairs(_ look: Look) -> [Pair] {
        let text = words(look).flatMap { name, ink, surfaces in
            surfaces.map { Pair(text: name, surface: $0.0, ratio: Swatch.contrast(ink, $0.1), least: 4.5) }
        }
        let shapes = marks(look).flatMap { name, ink in
            (grounds(look) + lifted(look)).map { Pair(text: "\(name) mark", surface: $0.0, ratio: Swatch.contrast(ink, $0.1), least: 3) }
        }
        return text + shapes
    }

    @Test(arguments: Look.allCases) func everyPairMeetsAA(look: Look) {
        let failing = Self.pairs(look).filter { $0.ratio < $0.least }
        #expect(failing.isEmpty, "\(look): \(failing)")
    }

    static let accents: [UInt32] = [0x007AFF, 0x0A84FF, 0x953D96, 0xA550A7, 0xF74F9E, 0xE0383E, 0xFF453A, 0xF7821B,
                                    0xFF9F0A, 0xFCB827, 0xFFD60A, 0x62BA46, 0x32D74B, 0x989898, 0x8C8C8C]

    /// The accents macOS offers, in light and dark: the primary button's label reads 4.5:1 on its fill at rest, under
    /// the pointer and pressed.
    @Test(arguments: Swatch.Press.allCases) func labelOnEveryAccent(press: Swatch.Press) {
        for accent in Self.accents {
            let (fill, label) = Swatch.primary(accent, press)
            let ratio = Swatch.contrast(label, fill)
            #expect(ratio >= 4.5, "\(press) label on \(String(accent, radix: 16)): \(ratio)")
            #expect(Swatch.contrast(label, fill) >= Swatch.contrast(label, Swatch.primary(accent, .rest).fill),
                    "\(press) brings \(String(accent, radix: 16)) closer to its label")
        }
        // An accent white already reads on stays as it is; a light one keeps its colour under black words.
        #expect(Swatch.primary(0x0068DA, .rest) == (0x0068DA, 0xFFFFFF))
        #expect(Swatch.primary(0xFFD60A, .rest) == (0xFFD60A, 0x000000))
    }

    /// A row's quiet words step up while it is picked, pressed or under the pointer, and nowhere else.
    @MainActor @Test func quietWordsLiftOnARow() {
        var rest = EnvironmentValues()
        var row = EnvironmentValues()
        row.rowLifted = true
        for scheme in [ColorScheme.light, .dark] {
            rest.colorScheme = scheme
            row.colorScheme = scheme
            #expect(QuietInk().resolve(in: rest) == Ink.tertiary.resolve(in: rest))
            #expect(QuietInk().resolve(in: row) == Ink.secondary.resolve(in: row))
            #expect(QuietInk(lifted: true).resolve(in: rest) == Ink.secondary.resolve(in: rest))
        }
    }

    /// Increase Contrast lifts quiet words wherever they are, whether or not SwiftUI passed the setting on.
    @MainActor @Test func quietWordsLiftUnderIncreaseContrast() {
        Swatch.Look.contrastOverride = true
        defer { Swatch.Look.contrastOverride = nil }
        var rest = EnvironmentValues()
        rest.colorScheme = .light
        #expect(QuietInk().resolve(in: rest) == Ink.secondary.resolve(in: rest))
    }

    /// Under Increase Contrast every Ink colour takes its stronger value, in light and dark.
    @MainActor @Test(arguments: Look.allCases) func inkFollowsIncreaseContrast(look: Look) throws {
        let appearance = try #require(NSAppearance(named: look.isDark ? .darkAqua : .aqua))
        Look.contrastOverride = look.isMore
        defer { Look.contrastOverride = nil }
        #expect(Swatch.Look(appearance) == look)
        let inks: [(Color, Swatch.Pair, Swatch.Pair)] = [
            (Ink.secondary, Swatch.secondary, Swatch.More.secondary), (Ink.tertiary, Swatch.tertiary, Swatch.More.tertiary),
            (Ink.ask, Swatch.ask, Swatch.More.ask), (Ink.link, Swatch.link, Swatch.More.link),
        ]
        for (ink, pair, more) in inks {
            var drawn: UInt32 = 0
            appearance.performAsCurrentDrawingAppearance {
                guard let rgb = NSColor(ink).usingColorSpace(.sRGB) else { return }
                drawn = [rgb.redComponent, rgb.greenComponent, rgb.blueComponent].reduce(0) { $0 << 8 | UInt32(($1 * 255).rounded()) }
            }
            #expect(drawn == look.pick(pair, more: more), "\(look): \(String(drawn, radix: 16))")
        }
    }

    /// Writes every pair as a table, for review. Runs only when `APP_CONTRAST_TABLE` names the file.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["APP_CONTRAST_TABLE"] != nil)) func writeTable() throws {
        var lines = ["| Look | Words | Surface | Ratio | Needs |", "|---|---|---|---|---|"]
        for look in Look.allCases {
            for pair in Self.pairs(look) {
                lines.append("| \(look) | \(pair.text) | \(pair.surface) | \(String(format: "%.2f", pair.ratio)) | \(pair.least) |")
            }
        }
        let path = try #require(ProcessInfo.processInfo.environment["APP_CONTRAST_TABLE"])
        try lines.joined(separator: "\n").write(toFile: path, atomically: true, encoding: .utf8)
    }
}
