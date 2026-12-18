import Testing
@testable import Loom

/// The names present now never share a colour, a name that leaves gives its colour back, and a name drawn by its
/// spelling says letters that tell it from its siblings.
@Suite struct AvatarColorTests {
    @Test func presentNamesNeverShareAColour() {
        let names = ["Izaan", "Aki", "Asahi", "Kai", "Kaminari", "Kaze", "Umi", "Shiro"]
        let held = AvatarColors.assign([:], to: names)
        #expect(held.count == 8)
        #expect(Set(held.values).count == 8)
    }

    @Test func aNameKeepsItsColourAndOneThatLeavesFreesIt() {
        let first = AvatarColors.assign([:], to: ["Izaan", "Aki", "Kai"])
        let later = AvatarColors.assign(first, to: ["Izaan", "Kai", "Hikari"])
        #expect(later["izaan"] == first["izaan"] && later["kai"] == first["kai"])
        #expect(later["aki"] == nil)
        #expect(later["hikari"] == first["aki"])
    }

    @Test func aNinthNameIsDrawnByItsSpelling() {
        let names = (1...9).map { "Kaze/builder-\($0)" }
        let held = AvatarColors.assign([:], to: names)
        #expect(held.count == 8)
        let ninth = AvatarColors.look(of: "Kaze/builder-9", in: held)
        #expect(ninth.letters == "b9")
        #expect(ninth.hue == AvatarColors.spelling("Kaze/builder-9"))
    }

    @Test(arguments: [("Kaze/builder-59", "b59"), ("Kaze/builder-60", "b60"), ("Hikari", "Hi"), ("", "–")])
    func lettersTellSiblingsApart(_ name: String, _ letters: String) {
        #expect(AvatarColors.letters(name) == letters)
    }

    @Test func aHeldNameSaysItsInitial() {
        #expect(AvatarColors.look(of: "kaze", in: ["kaze": 3]) == (3, "K"))
    }
}
