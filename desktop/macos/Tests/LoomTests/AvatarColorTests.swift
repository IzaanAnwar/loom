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

    @Test func aHeldNameSaysItsInitial() {
        #expect(AvatarColors.look(of: "kaze", in: ["kaze": 3]) == (3, "K"))
    }
}
