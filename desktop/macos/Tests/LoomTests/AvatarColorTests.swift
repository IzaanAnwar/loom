import Foundation
import Testing
@testable import Loom

/// The names present now never share a colour, a name keeps its colour through a refresh that lists nobody, a colour
/// goes back only when every one is held, and a name drawn by its spelling says letters that tell it from its siblings.
@Suite struct AvatarColorTests {
    @Test func presentNamesNeverShareAColour() {
        let names = ["Izaan", "Aki", "Asahi", "Kai", "Kaminari", "Kaze", "Umi"]
        let held = AvatarColors.assign([:], to: names)
        #expect(held.count == 7)
        #expect(Set(held.values).count == 7)
    }

    @Test func aNameKeepsItsColourWhileOthersComeAndGo() {
        let first = AvatarColors.assign([:], to: ["Izaan", "Aki", "Kai"])
        let later = AvatarColors.assign(first, to: ["Izaan", "Kai", "Hikari"])
        #expect(later["izaan"] == first["izaan"] && later["kai"] == first["kai"] && later["aki"] == first["aki"])
        #expect(later["hikari"] != nil && !first.values.contains(later["hikari"]!))
    }

    /// The error page, or any read that lists no agents, takes no colour away: every agent has it again after.
    @Test func aRefreshThatListsNobodyKeepsEveryColour() {
        let first = AvatarColors.assign([:], to: ["Izaan", "Aki", "Kai", "Kaminari"])
        let empty = AvatarColors.assign(first, to: [])
        #expect(empty == first)
        #expect(AvatarColors.assign(empty, to: ["Izaan", "Kaminari", "Aki", "Kai"]) == first)
    }

    @Test func aColourGoesBackOnlyWhenEveryOneIsHeld() {
        let seven = ["Izaan", "Aki", "Asahi", "Kai", "Kaminari", "Kaze", "Umi"]
        let full = AvatarColors.assign([:], to: seven)
        let after = AvatarColors.assign(full, to: Array(seven.dropFirst(2)) + ["Hikari"])
        #expect(after["hikari"] == full["izaan"])
        #expect(after["izaan"] == nil && after["aki"] == full["aki"])
        #expect(Set(after.values).count == after.count)
    }

    @Test func anEighthNameIsDrawnByItsSpelling() {
        let names = (1...8).map { "Kaze/builder-\($0)" }
        let held = AvatarColors.assign([:], to: names)
        #expect(held.count == 7)
        let eighth = AvatarColors.look(of: "Kaze/builder-8", in: held)
        #expect(eighth.letters == "b8")
        #expect(eighth.hue == AvatarColors.spelling("Kaze/builder-8"))
    }

    @Test(arguments: [("Kaze/builder-59", "b59"), ("Kaze/builder-159", "159"), ("Kaze/builder-60", "b60"), ("Hikari", "Hi"), ("", "–")])
    func lettersTellSiblingsApart(_ name: String, _ letters: String) {
        #expect(AvatarColors.letters(name) == letters)
    }

    private static func contrast(_ a: UInt32, _ b: UInt32) -> Double {
        let (high, low) = (max(luminance(a), luminance(b)), min(luminance(a), luminance(b)))
        return (high + 0.05) / (low + 0.05)
    }

    private static func luminance(_ value: UInt32) -> Double {
        0.2126 * Swatch.linear(value >> 16 & 255) + 0.7152 * Swatch.linear(value >> 8 & 255) + 0.0722 * Swatch.linear(value & 255)
    }

    /// In each look, two present names never read as one colour nor as a state's dot, their initials stay legible and
    /// the disc stands off the window, the sidebar and a card.
    @Test(arguments: [false, true])
    func everyColourStandsApartFromTheOthersAndFromEveryState(inDark: Bool) {
        let look = { (pair: Swatch.Pair) in inDark ? pair.dark : pair.light }
        let values = AvatarColors.values.map(look)
        let apart: [(Swatch.Pair, Double)] = [(Swatch.ask, 10), (Swatch.ok, 10), (Swatch.bad, 10), (Swatch.merged, 8),
                                              (Swatch.working, 8), (Swatch.accent, 8)]
        for (i, value) in values.enumerated() {
            let name = String(value, radix: 16)
            for other in values[(i + 1)...] { #expect(Swatch.distance(value, other) >= 10, "\(name) and \(String(other, radix: 16))") }
            for (state, least) in apart { #expect(Swatch.distance(value, look(state)) >= least, "\(name) by a state") }
            #expect(Self.contrast(value, 0xFFFFFF) >= 4.5, "white initials on \(name)")
            for surface in [Swatch.window, Swatch.sidebar, Swatch.card] {
                #expect(Self.contrast(value, look(surface)) >= 3, "\(name) on \(String(look(surface), radix: 16))")
            }
        }
    }

    /// Kai, Kaze and Kaminari all say K: each takes the free colour farthest from the other K's, not the next one.
    @Test func namesakesTakeColoursFarApart() {
        let held = AvatarColors.assign([:], to: ["Izaan", "Aki", "Kai", "Kaze", "Kaminari"])
        let ks = ["kai", "kaze", "kaminari"].compactMap { held[$0] }
        let nearest = ks.indices.flatMap { i in ks[(i + 1)...].map { AvatarColors.distance(ks[i], $0) } }.min() ?? 0
        let inOrder = [(2, 3), (2, 4), (3, 4)].map { AvatarColors.distance($0.0, $0.1) }.min() ?? 0
        #expect(ks.count == 3 && nearest > inOrder, "\(ks): \(nearest) against \(inOrder) for the next free colours")
    }

    /// A teammate present now holds a colour as a session does, so the two never share one.
    @Test func aTeammateHoldsAColourBesideTheSessions() {
        let held = AvatarColors.assign([:], to: ["Izaan", "Kai", "Rin"])
        #expect(held["rin"] != nil && Set(held.values).count == 3)
    }

    @Test func aHeldNameSaysItsInitial() {
        #expect(AvatarColors.look(of: "kaze", in: ["kaze": 3]) == (3, "K"))
    }
}
