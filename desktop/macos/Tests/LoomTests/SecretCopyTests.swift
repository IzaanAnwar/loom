import AppKit
import Testing
@testable import Loom

/// An opened secret leaves the pasteboard marked so clipboard history skips it, and goes after its minute unless
/// something else was copied since.
@MainActor @Suite final class SecretCopyTests {
    /// A pasteboard of the test's own: the owner's clipboard is never touched, and the pasteboard server lets it go
    /// once the test ends.
    let pasteboard = NSPasteboard(name: NSPasteboard.Name("loom-secret-test-\(UUID().uuidString)"))

    isolated deinit { pasteboard.releaseGlobally() }

    @Test func aSecretIsMarkedConcealedAndTransient() {
        SecretCopy.write("s3cret", to: pasteboard)
        #expect(pasteboard.string(forType: .string) == "s3cret")
        let types = pasteboard.types ?? []
        #expect(types.contains(SecretCopy.concealed) && types.contains(SecretCopy.transient))
    }

    @Test func itIsClearedWhenStillTheLastThingCopied() {
        let written = SecretCopy.write("s3cret", to: pasteboard)
        SecretCopy.clear(pasteboard, ifStill: written)
        #expect(pasteboard.string(forType: .string) == nil)
    }

    @Test func somethingCopiedSinceIsLeftAlone() {
        let written = SecretCopy.write("s3cret", to: pasteboard)
        pasteboard.clearContents()
        pasteboard.setString("a note", forType: .string)
        SecretCopy.clear(pasteboard, ifStill: written)
        #expect(pasteboard.string(forType: .string) == "a note")
    }
}
