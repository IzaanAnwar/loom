import Foundation
import Testing
@testable import Loom

/// The names present now never share a colour, a name keeps its colour through a refresh that lists nobody, a colour
/// goes back only when every one is held, and a name drawn by its spelling says letters that tell it from its siblings.
@Suite struct AvatarColorTests {
    @Test func presentNamesNeverShareAColour() {
        let names = ["Izaan", "Aki", "Asahi", "Kai", "Kaminari", "Kaze", "Umi", "Shiro"]
        let held = AvatarColors.assign([:], to: names)
        #expect(held.count == 8)
        #expect(Set(held.values).count == 8)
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
        let eight = ["Izaan", "Aki", "Asahi", "Kai", "Kaminari", "Kaze", "Umi", "Shiro"]
        let full = AvatarColors.assign([:], to: eight)
        let after = AvatarColors.assign(full, to: Array(eight.dropFirst(2)) + ["Hikari"])
        #expect(after["hikari"] == full["izaan"])
        #expect(after["izaan"] == nil && after["aki"] == full["aki"])
        #expect(Set(after.values).count == after.count)
    }

    @Test func aNinthNameIsDrawnByItsSpelling() {
        let names = (1...9).map { "Kaze/builder-\($0)" }
        let held = AvatarColors.assign([:], to: names)
        #expect(held.count == 8)
        let ninth = AvatarColors.look(of: "Kaze/builder-9", in: held)
        #expect(ninth.letters == "b9")
        #expect(ninth.hue == AvatarColors.spelling("Kaze/builder-9"))
    }

    @Test(arguments: [("Kaze/builder-59", "b59"), ("Kaze/builder-159", "159"), ("Kaze/builder-60", "b60"), ("Hikari", "Hi"), ("", "–")])
    func lettersTellSiblingsApart(_ name: String, _ letters: String) {
        #expect(AvatarColors.letters(name) == letters)
    }

    /// Hue in degrees and lightness in points, from an sRGB value.
    private static func hueAndLightness(_ value: UInt32) -> (hue: Double, lightness: Double) {
        let (r, g, b) = (Double(value >> 16 & 255) / 255, Double(value >> 8 & 255) / 255, Double(value & 255) / 255)
        let high = max(r, g, b), low = min(r, g, b), span = high - low
        let lightness = (high + low) * 50
        guard span > 0 else { return (0, lightness) }
        let sector = high == r ? (g - b) / span : high == g ? (b - r) / span + 2 : (r - g) / span + 4
        return ((sector * 60 + 360).truncatingRemainder(dividingBy: 360), lightness)
    }

    private static func contrast(_ a: UInt32, _ b: UInt32) -> Double {
        let (high, low) = (max(luminance(a), luminance(b)), min(luminance(a), luminance(b)))
        return (high + 0.05) / (low + 0.05)
    }

    private static func luminance(_ value: UInt32) -> Double {
        let linear = [value >> 16 & 255, value >> 8 & 255, value & 255].map { channel -> Double in
            let c = Double(channel) / 255
            return c <= 0.03928 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
    }

    private static func apart(_ a: Double, _ b: Double) -> Double { min(abs(a - b), 360 - abs(a - b)) }

    /// In each look, two present names never read as one colour nor as a state's dot, their initials stay legible and
    /// the disc stands off the window.
    @Test(arguments: [false, true])
    func everyColourStandsApartFromTheOthersAndFromEveryState(inDark: Bool) {
        let look = { (pair: Swatch.Pair) in inDark ? pair.dark : pair.light }
        let values = AvatarColors.values.map(look), window = look(Swatch.window)
        let avatars = values.map(Self.hueAndLightness)
        let states = (Swatch.states + [Swatch.accent]).map { Self.hueAndLightness(look($0)) }
        for (i, avatar) in avatars.enumerated() {
            for other in avatars[(i + 1)...] { #expect(Self.apart(avatar.hue, other.hue) >= 30, "\(Int(avatar.hue))° and \(Int(other.hue))°") }
            for state in states {
                let hues = Self.apart(avatar.hue, state.hue)
                #expect(hues >= 15, "\(Int(avatar.hue))° and a state at \(Int(state.hue))°")
                if hues < 20 { #expect(abs(avatar.lightness - state.lightness) >= 10, "\(Int(avatar.hue))° as light as a state") }
            }
            #expect(Self.contrast(values[i], 0xFFFFFF) >= 4.5, "white initials on \(Int(avatar.hue))°")
            #expect(Self.contrast(values[i], window) >= 3, "\(Int(avatar.hue))° on the window")
        }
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
